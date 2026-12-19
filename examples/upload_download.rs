//! Advanced: upload a file through a file input and catch the download the
//! page produces, without any network.
//!
//! The page reads the uploaded file, uppercases it and offers the result
//! as a download; we intercept the file chooser, feed it a temp file, save
//! the download to `downloads/` and print it.
//!
//! ```bash
//! cargo run --example upload_download
//! ```

use std::time::Duration;

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_juggler::{DownloadBehavior, DownloadEvent};

type Error = Box<dyn std::error::Error + Send + Sync>;

const PAGE: &str = r#"<!doctype html>
<input type="file" id="file">
<a id="save" download="shout.txt">save</a>
<script>
  document.querySelector('#file').addEventListener('change', async e => {
    const text = await e.target.files[0].text();
    const link = document.querySelector('#save');
    link.href = URL.createObjectURL(new Blob([text.toUpperCase()], {type: 'text/plain'}));
    link.click();
  });
</script>"#;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let downloads_dir = std::env::current_dir()?.join("downloads");
    std::fs::create_dir_all(&downloads_dir)?;
    let input = std::env::temp_dir().join("camoufox-upload.txt");
    std::fs::write(&input, "hello from camoufox-rust\n")?;

    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    browser
        .set_download_options(Some(&DownloadBehavior::SaveToDisk(
            downloads_dir.display().to_string(),
        )))
        .await?;
    let mut downloads = browser.download_events();

    let page = browser.new_page().await?;
    page.goto(&data_url(PAGE)).await?;

    // Intercept the native file picker, then click the input to open it.
    page.set_intercept_file_chooser(true).await?;
    page.locator("#file").click().await?;
    let chooser = page.wait_for_file_chooser(Duration::from_secs(10)).await?;
    chooser.set_files(&[&input]).await?;
    println!("uploaded {}", input.display());

    let mut name = None;
    let finished = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(event) = downloads.next().await {
            match event {
                DownloadEvent::Created(created) => {
                    println!("download started: {}", created.suggested_file_name);
                    name = Some(created.suggested_file_name);
                }
                DownloadEvent::Finished(done) => return Ok(done),
            }
        }
        Err("download stream ended")
    })
    .await??;
    if finished.canceled || finished.error.is_some() {
        return Err(format!("download failed: {:?}", finished.error).into());
    }

    // Firefox names saved files by uuid or by the suggested name depending
    // on the version; take the newest file in the folder.
    let newest = std::fs::read_dir(&downloads_dir)?
        .filter_map(|entry| entry.ok())
        .max_by_key(|entry| entry.metadata().and_then(|m| m.modified()).ok())
        .ok_or("no file in downloads/")?;
    println!(
        "saved {} ({}): {}",
        newest.path().display(),
        name.unwrap_or_default(),
        std::fs::read_to_string(newest.path())?.trim()
    );

    browser.close().await?;
    Ok(())
}

fn data_url(html: &str) -> String {
    let mut url = String::from("data:text/html,");
    for byte in html.bytes() {
        if byte.is_ascii_alphanumeric() {
            url.push(byte as char);
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}

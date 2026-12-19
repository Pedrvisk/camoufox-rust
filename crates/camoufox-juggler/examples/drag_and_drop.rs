//! Drag a card between two columns with real HTML5 drag events.
//!
//! ```bash
//! cargo run -p camoufox-juggler --example drag_and_drop
//! ```

use camoufox::builder::{HeadlessMode, LaunchOptions};

type Error = Box<dyn std::error::Error + Send + Sync>;

const BOARD: &str = r#"<!doctype html>
<style>.col { display: inline-block; width: 160px; min-height: 120px; margin: 10px; border: 1px solid; vertical-align: top; }
.card { margin: 6px; padding: 6px; background: #eee; }</style>
<div class="col" id="todo"><b>To do</b><div class="card" id="task" draggable="true">Write docs</div></div>
<div class="col" id="done"><b>Done</b></div>
<script>
  document.querySelector('#task').addEventListener('dragstart', e => e.dataTransfer.setData('text/plain', e.target.id));
  const done = document.querySelector('#done');
  done.addEventListener('dragover', e => e.preventDefault());
  done.addEventListener('drop', e => {
    e.preventDefault();
    done.appendChild(document.getElementById(e.dataTransfer.getData('text/plain')));
  });
</script>"#;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    let page = browser.new_page().await?;
    page.goto(&data_url(BOARD)).await?;

    // Element to element, center to center…
    page.locator("#task")
        .drag_to(&page.locator("#done"))
        .await?;
    let column = page
        .evaluate("document.querySelector('#task').parentElement.id")
        .await?;
    println!("the card is now in {column}");

    // …or raw coordinates, with more intermediate moves.
    page.drag_and_drop_with((90.0, 60.0), (300.0, 60.0), 15, Default::default())
        .await?;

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

//! Starter scripts for `camoufox auto init <name> --template <kind>`.

/// Template names, in the order `init --help` lists them.
pub const NAMES: [&str; 4] = ["screenshot", "extract", "login", "api"];

/// The template `kind` for an automation called `id`.
pub fn render(kind: &str, id: &str) -> Option<String> {
    let body = match kind {
        "screenshot" => SCREENSHOT,
        "extract" => EXTRACT,
        "login" => LOGIN,
        "api" => API,
        _ => return None,
    };
    Some(body.replace("{{id}}", id))
}

const SCREENSHOT: &str = r#"// Opens a page every day at 09:00 and saves a screenshot.
config(#{
    id: "{{id}}",
    schedule: "0 0 9 * * *",          // sec min hour day month weekday
    timezone: "America/Sao_Paulo",
    timeout: "2m",
    vars: #{ url: "https://example.com" },
});

let page = browser.new_page();
page.navigate(vars.url);
page.screenshot("page");
log(`title: ${page.evaluate("document.title")}`);
"#;

const EXTRACT: &str = r#"// Reads values from a page and saves them as the run's outputs.
config(#{
    id: "{{id}}",
    schedule: "0 0 9,18 * * *",
    timezone: "America/Sao_Paulo",
    retries: 1,
    vars: #{ url: "https://example.com" },
});

let page = browser.new_page();
page.navigate(vars.url);

let title = page.locator("h1").inner_text();
emit("title", title);

// Only report changes since the last run.
if title != state_get("last_title") {
    log(`changed: ${title}`);
    state_set("last_title", title);
}
"#;

const LOGIN: &str = r#"// Logs in with a stored secret and checks something behind the login.
// Before the first run: camoufox auto secret set {{id}}_password
config(#{
    id: "{{id}}",
    every: "6h",
    timeout: "5m",
    screenshot_on_error: true,
    vars: #{ url: "https://example.com/login", email: "me@example.com" },
});

let page = browser.new_page();
page.navigate(vars.url);
page.locator("input[type=email]").fill(vars.email);
page.locator("input[type=password]").fill(secret("{{id}}_password"));
page.locator("button[type=submit]").click();
page.wait_for_selector(".dashboard", 15000);

let balance = page.locator(".balance").inner_text();
emit("balance", balance);
if balance == "" { fail("balance not found"); }
"#;

const API: &str = r#"// Scrapes a page, sends the data to an API and posts to a Telegram group.
// Before the first run:
//   camoufox auto secret set api_token
//   camoufox auto secret set telegram_token
config(#{
    id: "{{id}}",
    schedule: "0 */30 8-20 * * MON-FRI",
    timezone: "America/Sao_Paulo",
    vars: #{ url: "https://example.com", chat_id: "-1001234567890" },
    on_failure: #{ webhook: "https://example.com/hooks/automation-failed" },
});

let page = browser.new_page();
page.navigate(vars.url);
let items = [];
let n = page.locator("a").count();
for i in 0..n {
    items.push(page.locator("a").nth(i).get_attribute("href"));
}

let r = http_request(#{
    method: "POST",
    url: "https://api.example.com/items",
    headers: #{ Authorization: `Bearer ${secret("api_token")}` },
    json: #{ items: items },
    timeout: 15,
});
if !r.ok { fail(`API answered ${r.status}`); }
emit("sent", n);

if n != state_get("last_count") {
    http_request(#{
        method: "POST",
        url: `https://api.telegram.org/bot${secret("telegram_token")}/sendMessage`,
        json: #{ chat_id: vars.chat_id, text: `${n} links on the page` },
    });
    state_set("last_count", n);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_template_parses() {
        for name in NAMES {
            let script = render(name, "demo").unwrap();
            let config =
                crate::config::parse_config(&script).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(config.id.as_deref(), Some("demo"));
            rhai::Engine::new().compile(&script).unwrap();
        }
        assert!(render("nope", "x").is_none());
    }
}

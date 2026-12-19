// Logs in with a stored password and reads a value behind the login.
// The password never appears in the script, the logs or the run history.
//
// Before the first run:
//   camoufox auto secret set portal_password
config(#{
    id: "login_with_secret",
    every: "6h",
    timeout: "5m",
    persona: "portal",                   // same fingerprint and cookies every run
    headless: true,
    screenshot_on_error: true,           // a screenshot is saved if anything fails
    vars: #{
        login_url: "https://example.com/login",
        email: "me@example.com",
    },
});

let page = browser.new_page();
page.navigate(vars.login_url);

page.locator("input[type=email]").fill(vars.email);
human_sleep(300, 900);                   // pause like a person would
page.locator("input[type=password]").fill(secret("portal_password"));
page.locator("button[type=submit]").click();

page.wait_for_selector(".dashboard", 20000);
let balance = page.locator(".balance").inner_text();
if balance == "" { fail("balance not found after login"); }

emit("balance", balance);
page.screenshot("dashboard");

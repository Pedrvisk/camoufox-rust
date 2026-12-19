// Opens a page every weekday at 09:00 (São Paulo time) and saves a
// full screenshot plus the HTML. Files: camoufox auto artifacts <run-id>
config(#{
    id: "daily_screenshot",
    schedule: "0 0 9 * * MON-FRI",       // sec min hour day month weekday
    timezone: "America/Sao_Paulo",
    timeout: "2m",
    missed: "run_once",                  // machine was off at 09:00? run once when it is back
    keep_runs: 60,                       // keep the last 60 runs
    vars: #{ url: "https://example.com" },
});

let page = browser.new_page();
page.set_viewport_size(1366, 900);
page.navigate(vars.url);
page.wait_for_selector("h1");

page.screenshot("home");
page.save_html("home");
log(`title: ${page.evaluate("document.title")}`);

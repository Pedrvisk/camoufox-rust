// Scrapes a table, sends it to your API as JSON and uploads a screenshot
// with multipart. Calls a webhook when the automation fails.
//
// Before the first run:
//   camoufox auto secret set api_token
config(#{
    id: "scrape_to_api",
    schedule: "0 */15 8-20 * * MON-FRI", // every 15 min, 08:00-20:45, weekdays
    timezone: "America/Sao_Paulo",
    overlap: "skip",                     // never two runs at the same time
    timeout: "4m",
    vars: #{
        url: "https://example.com/report",
        api: "https://api.example.com",
    },
    on_failure: #{ webhook: "https://example.com/hooks/automation-failed" },
});

let page = browser.new_page();
page.navigate(vars.url);
page.wait_for_selector("table tr");

let rows = [];
let cells = page.locator("table tr td:first-child");
for i in 0..cells.count() {
    rows.push(#{
        name: cells.nth(i).inner_text(),
        value: page.locator("table tr td:nth-child(2)").nth(i).inner_text(),
    });
}
emit("rows", rows.len());

let auth = #{ Authorization: `Bearer ${secret("api_token")}` };

let r = http_request(#{
    method: "POST",
    url: `${vars.api}/reports`,
    headers: auth,
    json: #{ source: vars.url, run: run_id(), rows: rows },
    timeout: "20s",
});
if !r.ok { fail(`API answered ${r.status}: ${r.text}`); }

page.screenshot("report");
http_request(#{
    method: "POST",
    url: `${vars.api}/reports/${r.json.id}/screenshot`,
    headers: auth,
    multipart: #{ file: "@report", note: "taken by camoufox" },
});

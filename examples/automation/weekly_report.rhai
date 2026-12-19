// Every Monday at 08:00, opens a dashboard, reads its numbers, downloads the
// CSV export and sends a report to a webhook: a JSON summary compared with
// last week, then the chart picture and the CSV as files.
//
// Works with any endpoint that takes JSON and multipart (your own API, an
// n8n/Zapier/Make hook, a Discord webhook…).
config(#{
    id: "weekly_report",
    schedule: "0 0 8 * * MON",
    timezone: "America/Sao_Paulo",
    missed: "run_once",                  // computer was off on Monday? send it when it is back
    timeout: "10m",
    retries: 2,
    vars: #{
        dashboard: "https://example.com/dashboard",
        metrics: #{ visits: "#visits", orders: "#orders", revenue: "#revenue" },
        chart: "#weekly-chart",
        export_button: "button.export-csv",
        report_url: "https://example.com/hooks/weekly-report",
    },
    on_failure: #{ webhook: "https://example.com/hooks/report-failed" },
});

let page = browser.new_page();
page.set_viewport_size(1440, 900);
page.navigate(vars.dashboard);
page.wait_for_network_idle(30000);       // dashboards load their numbers with XHR

// "1.234" or "R$ 5.678,90" -> number
fn number(text) {
    let digits = "";
    let decimals = -1;
    for c in text.chars() {
        if c >= '0' && c <= '9' { digits += c; if decimals >= 0 { decimals += 1; } }
        if c == ',' { decimals = 0; }
    }
    if digits == "" { return 0.0; }
    let n = parse_int(digits).to_float();
    if decimals > 0 { n / (10 ** decimals).to_float() } else { n }
}

let now_values = #{};
for key in vars.metrics.keys() {
    now_values[key] = number(page.locator(vars.metrics[key]).inner_text());
}
let last = state_get("last_week") ?? #{};
let lines = [];
for key in now_values.keys() {
    let v = now_values[key];
    let before = last[key];
    if before == () || before == 0.0 {
        lines.push(`${key}: ${v}`);
    } else {
        let pct = ((v - before) / before * 100.0).round();
        lines.push(`${key}: ${v} (${if pct >= 0.0 { "+" } else { "" }}${pct}% vs last week)`);
    }
}
emit("metrics", now_values);

// Picture of the chart only, and the CSV the dashboard exports.
page.locator(vars.chart).screenshot("chart");
page.locator(vars.export_button).click();
let csv = browser.wait_for_download(60000); // #{ name, artifact, path, url, bytes }
log(`export: ${csv.name}, ${csv.bytes} bytes`);

let r = http_request(#{
    method: "POST",
    url: vars.report_url,
    json: #{
        title: "Weekly report",
        week_of: now(),
        summary: lines,
        metrics: now_values,
        previous: last,
    },
});
if !r.ok { fail(`report webhook answered ${r.status}: ${r.text}`); }

http_request(#{
    method: "POST",
    url: vars.report_url,
    multipart: #{ chart: "@chart", data: `@${csv.artifact}`, run: run_id() },
});

state_set("last_week", now_values);
lines

// Visits a site behind a Cloudflare challenge once an hour and records
// whether the page loads. Uses a proxy and solves the challenge if shown.
config(#{
    id: "cloudflare_check",
    schedule: "0 0 * * * *",
    solve_cloudflare: true,              // also turns on humanized input
    proxy: "http://user:pass@proxy.example.com:8080",
    os: "windows",
    timeout: "3m",
    vars: #{ url: "https://example.com" },
});

let page = browser.new_page();
page.navigate(vars.url, 60000);
let result = page.solve_cloudflare(30); // seconds to wait for a challenge
log(`cloudflare: ${result}`);

emit("status", result);
emit("title", page.evaluate("document.title"));

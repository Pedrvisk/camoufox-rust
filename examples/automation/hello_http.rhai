// The smallest automation: no browser, one HTTP call every 5 minutes.
// Try it:  camoufox auto run examples/automation/hello_http.rhai
config(#{
    id: "hello_http",
    description: "Calls a public JSON API and keeps part of the answer",
    every: "5m",
    timeout: "30s",
    vars: #{ url: "https://httpbin.org/get" },
});

let r = http_request(#{
    method: "GET",
    url: vars.url,
    query: #{ from: "camoufox" },
    timeout: 10,
});
if !r.ok { fail(`${vars.url} answered ${r.status}`); }

log(`answered ${r.status} with ${r.text.len()} bytes`);
emit("status", r.status);                // saved in the run's outputs
emit("answer", r.json);

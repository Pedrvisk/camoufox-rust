// Watches several pages at once, one tab each, and calls your webhook with
// the list of pages whose watched text changed since the last run. Each
// changed element is screenshotted on its own and the picture is sent too.
//
// Pages can be in an iframe: give the iframe's selector as `frame`.
config(#{
    id: "multi_page_monitor",
    every: "20m",
    jitter: "1m",
    timeout: "5m",
    retries: 1,
    vars: #{
        pages: [
            #{ name: "status",  url: "https://example.com/status",  selector: "#status" },
            #{ name: "pricing", url: "https://example.com/pricing", selector: ".plan.pro .price" },
            #{ name: "widget",  url: "https://example.com/embed",   selector: ".value", frame: "iframe#widget" },
        ],
        notify_url: "https://example.com/hooks/changes",
    },
});

// Open every page in its own tab first, so they all load in parallel.
let tabs = [];
for item in vars.pages {
    let tab = browser.new_page();
    tab.navigate(item.url);
    tabs.push(tab);
}

let last = state_get("last_values") ?? #{};
let values = #{};
let changes = [];

for i in 0..tabs.len() {
    let item = vars.pages[i];
    let tab = tabs[i];
    tab.bring_to_front();
    tab.wait_for_network_idle(15000);    // let late XHR/fetch calls finish

    // Read from the page itself or from an iframe inside it.
    let scope = if item.frame == () { tab } else { tab.frame(item.frame) };
    let element = scope.wait_for_selector(item.selector, 10000);
    let text = element.inner_text();
    text.trim();                         // trims in place
    values[item.name] = text;

    let before = last[item.name];
    if before != () && before != text {
        log(`${item.name}: '${before}' -> '${text}'`);
        element.screenshot(item.name); // only the element, not the page
        changes.push(#{ name: item.name, url: item.url, before: before, after: text });
    }
}

emit("pages", tabs.len());
emit("changes", changes.len());
state_set("last_values", values);

if changes.len() > 0 {
    let r = http_request(#{
        method: "POST",
        url: vars.notify_url,
        json: #{ checked_at: now(), changes: changes },
    });
    if !r.ok { fail(`webhook answered ${r.status}`); }
    for change in changes {
        // "@name" attaches the screenshot this run saved under that name.
        http_request(#{
            method: "POST",
            url: vars.notify_url,
            multipart: #{ page: change.name, image: `@${change.name}` },
        });
    }
}

for tab in tabs { tab.close(); }
changes

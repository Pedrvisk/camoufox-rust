// Checks a product price every 30 minutes and calls your webhook only
// when it drops. state_get/state_set remember the last price between runs.
config(#{
    id: "price_watch",
    every: "30m",
    jitter: "2m",                        // spread the visits a little
    retries: 2,                          // try again (1m, then 2m later) on failure
    timeout: "3m",
    vars: #{
        url: "https://example.com/product/123",
        price_selector: ".price",
        notify_url: "https://example.com/hooks/price",
    },
});

let page = browser.new_page();
page.navigate(vars.url);
let text = page.locator(vars.price_selector).first().inner_text();

// "R$ 1.299,90" -> 1299.90
let digits = "";
for c in text.chars() {
    if c >= '0' && c <= '9' { digits += c; }
}
if digits == "" { fail(`no price in '${text}'`); }
let price = parse_int(digits) / 100.0;
emit("price", price);

let last = state_get("last_price");
if last == () || price < last {
    log(`price dropped: ${last} -> ${price}`);
    http_request(#{
        method: "POST",
        url: vars.notify_url,
        json: #{ product: vars.url, price: price, previous: last },
    });
}
state_set("last_price", price);

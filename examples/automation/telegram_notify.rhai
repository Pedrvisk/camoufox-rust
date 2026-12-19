// Reads the headlines of a page and posts them to a Telegram group.
// There is nothing Telegram-specific here: it is a plain http_request.
//
// Before the first run:
//   camoufox auto secret set telegram_token     (the bot token from @BotFather)
config(#{
    id: "telegram_notify",
    schedule: "0 0 8,12,18 * * *",
    timezone: "America/Sao_Paulo",
    retries: 1,
    vars: #{
        url: "https://news.ycombinator.com",
        chat_id: "-1001234567890",
        how_many: 5,
    },
});

let page = browser.new_page();
page.navigate(vars.url);

let links = page.locator(".titleline > a");
let n = links.count();
if n == 0 { fail("no headlines found"); }

let lines = [];
for i in 0..min(n, vars.how_many) {
    let a = links.nth(i);
    lines.push(`• ${a.inner_text()}\n  ${a.get_attribute("href")}`);
}
let text = lines.reduce(|acc, l| if acc == () { l } else { acc + "\n" + l });

let r = http_request(#{
    method: "POST",
    url: `https://api.telegram.org/bot${secret("telegram_token")}/sendMessage`,
    json: #{ chat_id: vars.chat_id, text: text, disable_web_page_preview: true },
});
if !r.ok { fail(`Telegram answered ${r.status}: ${r.text}`); }
emit("sent", lines.len());

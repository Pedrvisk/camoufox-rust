// Logs in to a site protected by two-factor authentication and reads a
// value behind the login.
//
// The 2FA code comes from one of two places (vars.otp_mode):
//   "totp"    the code is computed from the key the site showed when you
//             turned on 2FA (the text under the QR code):
//               camoufox auto secret set portal_totp_key
//   "backup"  one-use backup codes, comma-separated, kept as a secret;
//             state remembers how many were used so each is used once:
//               camoufox auto secret set portal_backup_codes
//
// And always:
//   camoufox auto secret set portal_password
config(#{
    id: "login_2fa",
    schedule: "0 0 7 * * *",             // every day at 07:00
    timezone: "America/Sao_Paulo",
    timeout: "5m",
    persona: "portal",                   // same fingerprint and cookies every run
    vars: #{
        login_url: "https://example.com/login",
        email: "me@example.com",
        otp_mode: "totp",
    },
    on_failure: #{ webhook: "https://example.com/hooks/login-failed" },
});

let page = browser.new_page();
page.navigate(vars.login_url);
page.wait_for_network_idle();

// With a saved persona the session cookie may still be valid.
if page.locator(".dashboard").count() == 0 {
    page.locator("input[type=email]").fill(vars.email);
    human_sleep(300, 900);
    page.locator("input[type=password]").fill(secret("portal_password"));
    page.locator("button[type=submit]").click();

    // Second step: the one-time code.
    let otp_field = page.wait_for_selector("input[autocomplete=one-time-code], input[name=otp]", 20000);
    let code = if vars.otp_mode == "backup" {
        let codes = secret("portal_backup_codes").split(",");
        let used = state_get("backup_codes_used") ?? 0;
        if used >= codes.len() { fail("all backup codes were used: set new ones"); }
        state_set("backup_codes_used", used + 1);
        if codes.len() - used <= 2 { warn(`only ${codes.len() - used - 1} backup code(s) left`); }
        let code = codes[used];
        code.trim();
        code
    } else {
        totp(secret("portal_totp_key")) // 6 digits, 30 s; totp(key, 8, 60) for others
    };
    human_sleep(400, 1200);
    otp_field.type_text(code);
    otp_field.press("Enter");
}

page.wait_for_selector(".dashboard", 30000);
let balance = page.locator(".balance").inner_text();
if balance == "" { fail("balance not found after login"); }
emit("balance", balance);
page.locator(".balance").screenshot("balance");

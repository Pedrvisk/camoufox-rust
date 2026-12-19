//! Time-based one-time codes (RFC 6238), for logins with 2FA.

use hmac::{Hmac, Mac};

/// Decodes RFC 4648 base32 (case-insensitive; spaces, dashes and `=`
/// padding ignored), the format authenticator apps show as the "key".
pub fn decode_base32(text: &str) -> Result<Vec<u8>, String> {
    let mut bits: u64 = 0;
    let mut count = 0u32;
    let mut out = Vec::new();
    for c in text.chars() {
        let value = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u64 - 'A' as u64,
            c @ '2'..='7' => c as u64 - '2' as u64 + 26,
            ' ' | '-' | '=' => continue,
            other => return Err(format!("'{other}' is not a base32 character")),
        };
        bits = (bits << 5) | value;
        count += 5;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    if out.is_empty() {
        return Err("empty key".into());
    }
    Ok(out)
}

/// The HOTP code (RFC 4226) for `counter`.
pub fn hotp(key: &[u8], counter: u64, digits: u32) -> String {
    let mut mac = Hmac::<sha1::Sha1>::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(&counter.to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let offset = (hash[hash.len() - 1] & 0x0f) as usize;
    let number = u32::from_be_bytes([
        hash[offset] & 0x7f,
        hash[offset + 1],
        hash[offset + 2],
        hash[offset + 3],
    ]);
    let code = number as u64 % 10u64.pow(digits);
    format!("{code:0width$}", width = digits as usize)
}

/// The TOTP code for a base32 key at Unix time `unix_secs`.
pub fn totp_at(seed: &str, unix_secs: u64, digits: u32, period: u64) -> Result<String, String> {
    if !(6..=10).contains(&digits) {
        return Err(format!("digits must be 6 to 10, not {digits}"));
    }
    if period == 0 {
        return Err("period must be at least 1 second".into());
    }
    let key = decode_base32(seed).map_err(|e| format!("bad TOTP key: {e}"))?;
    Ok(hotp(&key, unix_secs / period, digits))
}

/// The TOTP code for a base32 key now.
pub fn totp(seed: &str, digits: u32, period: u64) -> Result<String, String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    totp_at(seed, now, digits, period)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238 appendix B, SHA-1 key "12345678901234567890".
    const RFC_KEY: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

    #[test]
    fn rfc6238_vectors() {
        for (time, code) in [
            (59, "94287082"),
            (1111111109, "07081804"),
            (1111111111, "14050471"),
            (1234567890, "89005924"),
            (2000000000, "69279037"),
            (20000000000, "65353130"),
        ] {
            assert_eq!(totp_at(RFC_KEY, time, 8, 30).unwrap(), code, "t={time}");
        }
        assert_eq!(totp_at(RFC_KEY, 59, 6, 30).unwrap(), "287082");
    }

    #[test]
    fn base32_is_forgiving() {
        assert_eq!(
            decode_base32("gezd gnbv-gy3t qojq====").unwrap(),
            b"1234567890"
        );
        assert!(decode_base32("abc1").is_err());
        assert!(totp_at(RFC_KEY, 0, 4, 30).is_err());
    }
}

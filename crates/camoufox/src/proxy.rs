//! Proxy configuration and the one parser every crate uses for it.
//!
//! Proxy servers come in many spellings: `host:port`, `http://host:port`,
//! `socks5://user:p%40ss@host:1080`, `[::1]:3128`… [`ProxyConfig::parse`]
//! and [`ProxyConfig::endpoint`] handle all of them through the `url` crate,
//! so the launcher, the proxy-auth extension, the Juggler driver and the CLI
//! agree on what a proxy string means.

use camoufox_core::error::{CamoufoxError, Result};
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use serde::{Deserialize, Serialize};
use url::Url;

/// Characters escaped in the userinfo part of a URL (RFC 3986).
const USERINFO: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b':')
    .add(b';')
    .add(b'<')
    .add(b'=')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// Proxy configuration (server URL with optional credentials).
///
/// # Note on authenticated proxies
///
/// Firefox ignores credentials embedded in `--proxy-server`
/// (`http://user:pass@host:port`). Two native paths make them work:
///
/// - [`crate::launch::launch`] provisions a proxy-auth WebExtension
///   ([`crate::proxyauth`]) that answers the auth challenge.
/// - The `camoufox-juggler` driver passes them to `Browser.setBrowserProxy`,
///   which the Juggler protocol handles natively.
///
/// Credentials may be set in the fields or embedded in `server`; the fields
/// win when both are present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProxyConfig {
    /// Proxy server URL (e.g. `http://host:port`).
    pub server: String,
    /// Optional username.
    pub username: Option<String>,
    /// Optional password.
    pub password: Option<String>,
    /// Optional bypass list (comma separated).
    pub bypass: Option<String>,
}

/// Proxy protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyScheme {
    /// `http://` (the default when no scheme is given).
    Http,
    /// `https://` (TLS to the proxy itself).
    Https,
    /// `socks5://` or `socks5h://`.
    Socks5,
    /// `socks4://` or `socks4a://`.
    Socks4,
}

impl ProxyScheme {
    /// Parses a URL scheme (case-insensitive).
    pub fn from_scheme(scheme: &str) -> Result<Self> {
        match scheme.to_ascii_lowercase().as_str() {
            "http" => Ok(Self::Http),
            "https" => Ok(Self::Https),
            "socks5" | "socks5h" | "socks" => Ok(Self::Socks5),
            "socks4" | "socks4a" => Ok(Self::Socks4),
            other => Err(CamoufoxError::InvalidProxy(format!(
                "unsupported proxy scheme '{other}'"
            ))),
        }
    }

    /// The proxy type name used by Firefox (`proxy.onRequest`) and Juggler:
    /// `http`, `https`, `socks` or `socks4`.
    pub fn firefox_type(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::Socks5 => "socks",
            Self::Socks4 => "socks4",
        }
    }

    /// Canonical URL scheme.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::Socks5 => "socks5",
            Self::Socks4 => "socks4",
        }
    }

    /// Port used when the URL has none (only HTTP(S) have one).
    fn default_port(self) -> Option<u16> {
        match self {
            Self::Http => Some(80),
            Self::Https => Some(443),
            Self::Socks5 | Self::Socks4 => None,
        }
    }
}

/// A fully parsed proxy: scheme, host, port and effective credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyEndpoint {
    /// Protocol.
    pub scheme: ProxyScheme,
    /// Host name or IP (IPv6 in brackets, as in URLs).
    pub host: String,
    /// Port.
    pub port: u16,
    /// Username (percent-decoded).
    pub username: Option<String>,
    /// Password (percent-decoded).
    pub password: Option<String>,
}

impl ProxyEndpoint {
    /// `scheme://host:port` without credentials.
    pub fn server(&self) -> String {
        format!("{}://{}:{}", self.scheme.as_str(), self.host, self.port)
    }

    /// Whether a username or password is set.
    pub fn has_credentials(&self) -> bool {
        self.username.is_some() || self.password.is_some()
    }
}

impl ProxyConfig {
    /// Parses a proxy string such as `host:port`, `http://host:port` or
    /// `socks5://user:pass@host:1080`. Embedded credentials are lifted into
    /// `username`/`password` (percent-decoded) and `server` keeps only
    /// `scheme://host:port`.
    pub fn parse(input: &str) -> Result<Self> {
        let endpoint = parse_endpoint(input)?;
        Ok(Self {
            server: endpoint.server(),
            username: endpoint.username,
            password: endpoint.password,
            bypass: None,
        })
    }

    /// Sets the bypass list (comma separated hosts).
    pub fn with_bypass(mut self, bypass: impl Into<String>) -> Self {
        self.bypass = Some(bypass.into());
        self
    }

    /// Sets the credentials, replacing any embedded in the server URL.
    pub fn with_credentials(
        mut self,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        self.username = Some(username.into());
        self.password = Some(password.into());
        self
    }

    /// Parses `server` and resolves the effective credentials (fields win
    /// over credentials embedded in the URL).
    pub fn endpoint(&self) -> Result<ProxyEndpoint> {
        let mut endpoint = parse_endpoint(&self.server)?;
        if self.username.is_some() || self.password.is_some() {
            endpoint.username = self.username.clone();
            endpoint.password = self.password.clone();
        }
        Ok(endpoint)
    }

    /// Whether credentials are set in the fields or embedded in `server`.
    pub fn has_credentials(&self) -> bool {
        self.username.is_some()
            || self.password.is_some()
            || parse_endpoint(&self.server).is_ok_and(|e| e.has_credentials())
    }

    /// The same proxy with embedded credentials lifted into the fields and
    /// `server` normalized to `scheme://host:port`. Returns `self` unchanged
    /// when `server` doesn't parse.
    pub fn normalized(&self) -> Self {
        match self.endpoint() {
            Ok(endpoint) => Self {
                server: endpoint.server(),
                username: endpoint.username,
                password: endpoint.password,
                bypass: self.bypass.clone(),
            },
            Err(_) => self.clone(),
        }
    }

    /// The proxy as a URL with credentials embedded (percent-encoded), for
    /// HTTP clients such as reqwest.
    pub fn to_url(&self) -> String {
        let Ok(endpoint) = self.endpoint() else {
            return if self.server.contains("://") {
                self.server.clone()
            } else {
                format!("http://{}", self.server.trim())
            };
        };
        let userinfo = match (&endpoint.username, &endpoint.password) {
            (Some(user), Some(pass)) => format!(
                "{}:{}@",
                utf8_percent_encode(user, USERINFO),
                utf8_percent_encode(pass, USERINFO)
            ),
            (Some(user), None) => format!("{}@", utf8_percent_encode(user, USERINFO)),
            (None, Some(pass)) => format!(":{}@", utf8_percent_encode(pass, USERINFO)),
            (None, None) => String::new(),
        };
        format!(
            "{}://{}{}:{}",
            endpoint.scheme.as_str(),
            userinfo,
            endpoint.host,
            endpoint.port
        )
    }

    /// The bypass list split on commas, trimmed, without empty entries.
    pub fn bypass_list(&self) -> Vec<String> {
        self.bypass
            .as_deref()
            .map(|bypass| {
                bypass
                    .split(',')
                    .map(str::trim)
                    .filter(|entry| !entry.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl std::str::FromStr for ProxyConfig {
    type Err = CamoufoxError;

    fn from_str(input: &str) -> Result<Self> {
        Self::parse(input)
    }
}

fn parse_endpoint(input: &str) -> Result<ProxyEndpoint> {
    let input = input.trim();
    if input.is_empty() {
        return Err(CamoufoxError::InvalidProxy("empty proxy server".into()));
    }
    let with_scheme = if input.contains("://") {
        input.to_string()
    } else {
        format!("http://{input}")
    };
    let url = Url::parse(&with_scheme)
        .map_err(|error| CamoufoxError::InvalidProxy(format!("'{input}': {error}")))?;
    let scheme = ProxyScheme::from_scheme(url.scheme())?;
    let host = url
        .host_str()
        .filter(|host| !host.is_empty())
        .ok_or_else(|| CamoufoxError::InvalidProxy(format!("proxy '{input}' has no host")))?
        .to_string();
    let port = url
        .port()
        .or_else(|| scheme.default_port())
        .ok_or_else(|| CamoufoxError::InvalidProxy(format!("proxy '{input}' has no port")))?;
    let decode = |raw: &str| percent_decode_str(raw).decode_utf8_lossy().into_owned();
    let username = Some(url.username())
        .filter(|user| !user.is_empty())
        .map(decode);
    let password = url.password().map(decode);
    Ok(ProxyEndpoint {
        scheme,
        host,
        port,
        username,
        password,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_spellings() {
        let proxy = ProxyConfig::parse("host:3128").unwrap();
        assert_eq!(proxy.server, "http://host:3128");
        assert!(proxy.username.is_none());

        let proxy = ProxyConfig::parse("http://user:pass@host:3128").unwrap();
        assert_eq!(proxy.server, "http://host:3128");
        assert_eq!(proxy.username.as_deref(), Some("user"));
        assert_eq!(proxy.password.as_deref(), Some("pass"));

        let proxy = ProxyConfig::parse("SOCKS5h://u%40x:p%3Aw@10.0.0.1:1080").unwrap();
        assert_eq!(proxy.server, "socks5://10.0.0.1:1080");
        assert_eq!(proxy.username.as_deref(), Some("u@x"));
        assert_eq!(proxy.password.as_deref(), Some("p:w"));

        let proxy = ProxyConfig::parse("http://[::1]:8080").unwrap();
        assert_eq!(proxy.server, "http://[::1]:8080");

        // HTTP(S) fall back to the scheme's default port.
        assert_eq!(
            ProxyConfig::parse("https://proxy.example").unwrap().server,
            "https://proxy.example:443"
        );
        // Explicit default port is kept.
        assert_eq!(
            ProxyConfig::parse("http://h:80").unwrap().server,
            "http://h:80"
        );
    }

    #[test]
    fn rejects_bad_input() {
        assert!(ProxyConfig::parse("").is_err());
        assert!(ProxyConfig::parse("ftp://h:21").is_err());
        assert!(ProxyConfig::parse("socks5://h").is_err());
        assert!(ProxyConfig::parse("http://h:99999").is_err());
        assert!("http://h:1".parse::<ProxyConfig>().is_ok());
    }

    #[test]
    fn fields_win_over_embedded_credentials() {
        let proxy = ProxyConfig {
            server: "http://a:b@h:1".into(),
            username: Some("c".into()),
            password: Some("d".into()),
            bypass: None,
        };
        let endpoint = proxy.endpoint().unwrap();
        assert_eq!(endpoint.username.as_deref(), Some("c"));
        assert_eq!(endpoint.password.as_deref(), Some("d"));
        assert!(proxy.has_credentials());

        let plain = ProxyConfig {
            server: "h:1".into(),
            ..Default::default()
        };
        assert!(!plain.has_credentials());
        assert!(ProxyConfig {
            server: "http://a:b@h:1".into(),
            ..Default::default()
        }
        .has_credentials());
    }

    #[test]
    fn renders_urls_and_bypass() {
        let proxy = ProxyConfig {
            server: "socks5://h:1080".into(),
            username: Some("u@x".into()),
            password: Some("p:w".into()),
            bypass: Some(" localhost, ,*.internal ".into()),
        };
        assert_eq!(proxy.to_url(), "socks5://u%40x:p%3Aw@h:1080");
        assert_eq!(proxy.bypass_list(), vec!["localhost", "*.internal"]);
        assert_eq!(
            ProxyConfig::parse(&proxy.to_url())
                .unwrap()
                .password
                .as_deref(),
            Some("p:w")
        );

        let normalized = ProxyConfig {
            server: "u:p@h:3128".into(),
            ..Default::default()
        }
        .normalized();
        assert_eq!(normalized.server, "http://h:3128");
        assert_eq!(normalized.username.as_deref(), Some("u"));

        let built = ProxyConfig::parse("h:1")
            .unwrap()
            .with_credentials("a", "b")
            .with_bypass("x");
        assert_eq!(built.to_url(), "http://a:b@h:1");
        assert_eq!(built.bypass.as_deref(), Some("x"));
    }
}

//! The pairing link that `jcode-pair` prints as a QR code:
//! `jcode://pair?host=<host>&port=<port>&code=<code>`.
//!
//! This module parses and validates the text only. It never contacts a server
//! and the one-time code is never logged. A scanned link always shows the
//! host and waits for the user to confirm before the pairing request.

/// Longest QR payload that the pairing screen accepts, in bytes.
pub const MAX_LINK_BYTES: usize = 512;
/// Longest one-time code the screen accepts, in bytes.
const MAX_CODE_BYTES: usize = 64;
/// Longest server host name, per DNS.
const MAX_HOST_BYTES: usize = 253;

/// A validated pairing link. The code works once and lasts five minutes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairLink {
    host: String,
    port: u16,
    code: String,
}

/// Why a scanned code cannot start a pairing request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairLinkError {
    /// The payload is longer than any pairing link.
    TooLong,
    /// Text that is not a `jcode://` link at all, for example a website.
    NotJcode,
    /// A `jcode://` link for another screen, for example a session.
    NotPair,
    /// A pairing link with a missing or malformed value.
    Incomplete(Host, Port, Code),
}

/// Which value of the link was missing or malformed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    Missing,
    Invalid,
    NotHttps,
}

/// Which value of the link was missing or malformed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Port {
    Missing,
    Invalid,
}

/// Which value of the link was missing or malformed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    Missing,
    Invalid,
}

/// `Incomplete(host, port, code)` reads badly, so the enum above only marks the
/// field that failed. See `PairLinkError::message` for the user text.
impl PairLinkError {
    /// Plain English text for the pairing banner. No em dashes.
    pub fn message(&self) -> &'static str {
        match self {
            Self::TooLong => {
                "This QR code is too large to be a pairing code. Show the QR code that jcode-pair prints."
            }
            Self::NotJcode => {
                "This QR code is not a Jcode pairing code. Show the QR code that jcode-pair prints on the server."
            }
            Self::NotPair => {
                "This QR code is for another Jcode screen. Show the QR code that jcode-pair prints on the server."
            }
            Self::Incomplete(Host::Missing, _, _) => {
                "This pairing QR code has no server address. Run jcode-pair on the server again."
            }
            Self::Incomplete(_, Port::Missing, _) => {
                "This pairing QR code has no port. Run jcode-pair on the server again."
            }
            Self::Incomplete(_, _, Code::Missing) => {
                "This pairing QR code has no pairing code. Run jcode-pair on the server again."
            }
            Self::Incomplete(Host::Invalid, _, _) => {
                "This pairing QR code has an invalid server address. Run jcode-pair on the server again."
            }
            Self::Incomplete(Host::NotHttps, _, _) => {
                "This pairing QR code does not use HTTPS. Run jcode-pair with an HTTPS gateway address."
            }
            Self::Incomplete(_, Port::Invalid, _) => {
                "This pairing QR code has an invalid port. Run jcode-pair on the server again."
            }
            Self::Incomplete(_, _, Code::Invalid) => {
                "This pairing QR code has an invalid pairing code. Run jcode-pair on the server again."
            }
        }
    }
}

impl std::fmt::Display for PairLinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl PairLink {
    /// Server host name without the port, for example `jcode.example.org`.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Server port. 443 when the link names no port.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The one-time code. Never write it to a log.
    pub fn code(&self) -> &str {
        &self.code
    }

    /// Host and port shown in the confirmation sheet.
    pub fn host_label(&self) -> String {
        if self.port == 443 {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// HTTPS server address for the pairing request, with a trailing slash.
    pub fn origin(&self) -> String {
        if self.port == 443 {
            format!("https://{}/", self.host)
        } else {
            format!("https://{}:{}/", self.host, self.port)
        }
    }
}

/// Parse the text of a QR code or a `jcode://pair` link. The text is untrusted
/// input: reject control characters, foreign schemes and oversized payloads.
pub fn parse(text: &str) -> Result<PairLink, PairLinkError> {
    let text = text.trim();
    if text.len() > MAX_LINK_BYTES {
        return Err(PairLinkError::TooLong);
    }
    if text.chars().any(|c| c.is_control()) {
        return Err(PairLinkError::NotJcode);
    }
    let Some(rest) = strip_scheme(text) else {
        return Err(PairLinkError::NotJcode);
    };
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, query),
        None => (rest, ""),
    };
    let path = path.trim_end_matches('/');
    if path != "pair" {
        // A jcode link for another screen is never a pairing code.
        return Err(PairLinkError::NotPair);
    }
    let mut host: Option<String> = None;
    let mut port: Option<String> = None;
    let mut code: Option<String> = None;
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let value = percent_decode(value);
        let slot = match key {
            "host" => &mut host,
            "port" => &mut port,
            "code" => &mut code,
            // Unknown values are ignored, so a newer server can add one.
            _ => continue,
        };
        if slot.is_some() {
            // A duplicated value is ambiguous. Never guess which one to use.
            let error = match key {
                "host" => PairLinkError::Incomplete(Host::Invalid, Port::Missing, Code::Missing),
                "port" => PairLinkError::Incomplete(Host::Missing, Port::Invalid, Code::Missing),
                _ => PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Invalid),
            };
            return Err(error);
        }
        *slot = Some(value);
    }
    let host = host.ok_or(PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Missing))?;
    let host = normalize_host(&host)?;
    let port = match port {
        Some(port) => parse_port(&port)?,
        None => 443,
    };
    let code = code.ok_or(PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Missing))?;
    let code = normalize_code(&code)?;
    Ok(PairLink { host, port, code })
}

/// Plain English text for a refusal from the server. The gateway answers
/// "Invalid or expired pairing code" for a wrong, used or expired code.
pub fn refusal_message(reason: &str) -> Option<&'static str> {
    let reason = reason.trim();
    let lower = reason.to_ascii_lowercase();
    if lower.contains("invalid or expired pairing code") {
        return Some("The pairing code is wrong, used or expired. Run jcode-pair on the server for a new code.");
    }
    None
}

fn strip_scheme(text: &str) -> Option<&str> {
    let (scheme, rest) = text.split_once("://")?;
    scheme.eq_ignore_ascii_case("jcode").then_some(rest)
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(
                std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or(""),
                16,
            )
        {
            out.push(byte);
            index += 3;
            continue;
        }
        out.push(if bytes[index] == b'+' { b' ' } else { bytes[index] });
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Lowercase DNS name or IPv4 address. A value with a scheme, a path, a port,
/// credentials, a query or a space is rejected.
fn normalize_host(raw: &str) -> Result<String, PairLinkError> {
    let invalid = PairLinkError::Incomplete(Host::Invalid, Port::Missing, Code::Missing);
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Missing));
    }
    if raw.len() > MAX_HOST_BYTES {
        return Err(invalid);
    }
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("http://") {
        return Err(PairLinkError::Incomplete(Host::NotHttps, Port::Missing, Code::Missing));
    }
    if lower.contains("://") {
        return Err(invalid);
    }
    // Drop one trailing dot of a fully qualified name.
    let raw = raw.strip_suffix('.').unwrap_or(raw);
    if raw.is_empty() {
        return Err(invalid);
    }
    let host = raw.to_ascii_lowercase();
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(invalid);
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(invalid);
        }
        if !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err(invalid);
        }
    }
    Ok(host)
}

fn parse_port(raw: &str) -> Result<u16, PairLinkError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Missing));
    }
    if raw.len() > 5 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(PairLinkError::Incomplete(Host::Missing, Port::Invalid, Code::Missing));
    }
    match raw.parse::<u32>() {
        Ok(port) if (1..=65535).contains(&port) => Ok(port as u16),
        _ => Err(PairLinkError::Incomplete(Host::Missing, Port::Invalid, Code::Missing)),
    }
}

fn normalize_code(raw: &str) -> Result<String, PairLinkError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Missing));
    }
    if raw.len() > MAX_CODE_BYTES {
        return Err(PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Invalid));
    }
    if !raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Invalid));
    }
    Ok(raw.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_link_that_jcode_pair_prints() {
        let link = parse("jcode://pair?host=jcode.example.org&port=443&code=482913").unwrap();
        assert_eq!(link.host(), "jcode.example.org");
        assert_eq!(link.port(), 443);
        assert_eq!(link.code(), "482913");
        assert_eq!(link.host_label(), "jcode.example.org");
        assert_eq!(link.origin(), "https://jcode.example.org/");
    }

    #[test]
    fn keeps_a_non_default_port_in_the_origin_and_the_label() {
        let link = parse("  jcode://pair?host=agent-7.example.org&port=8443&code=905114  ").unwrap();
        assert_eq!(link.host_label(), "agent-7.example.org:8443");
        assert_eq!(link.origin(), "https://agent-7.example.org:8443/");
        assert_eq!(link.code(), "905114");
    }

    #[test]
    fn normalizes_case_a_trailing_dot_and_percent_escapes() {
        let link = parse("JCODE://pair?host=My%2DBox.Example.Org.&port=443&code=12%2D34").unwrap();
        assert_eq!(link.host(), "my-box.example.org");
        assert_eq!(link.code(), "12-34");
        assert_eq!(link.origin(), "https://my-box.example.org/");
        // Parameter order and unknown values do not matter.
        let link = parse("jcode://pair?code=1&future=yes&host=10.0.0.5").unwrap();
        assert_eq!(link.host(), "10.0.0.5");
        assert_eq!(link.port(), 443);
        assert_eq!(link.origin(), "https://10.0.0.5/");
        // A trailing slash after pair and an IPv4 address are accepted.
        let link = parse("jcode://pair/?host=10.0.0.5&port=9443&code=99").unwrap();
        assert_eq!(link.origin(), "https://10.0.0.5:9443/");
    }

    #[test]
    fn rejects_a_foreign_code() {
        for text in [
            "https://example.org/",
            "http://jcode.example.org/pair?host=a&code=1",
            "WIFI:S:home;T:WPA;P:secret;;",
            " BEGIN:VCARD\nVERSION:3.0\nEND:VCARD",
            "tel:+15551234",
            "plain words",
            "jcode:/pair?host=a&code=1",
            "jcode:pair?host=a&code=1",
            "jcode//pair?host=a&code=1",
            "",
            "   ",
        ] {
            let error = parse(text).unwrap_err();
            assert!(
                matches!(error, PairLinkError::NotJcode),
                "{text:?} gave {error:?}"
            );
        }
    }

    #[test]
    fn rejects_a_jcode_link_for_another_screen() {
        for text in [
            "jcode://new?text=hello",
            "jcode://ask?text=hello",
            "jcode://draft?text=hello",
            "jcode://session/abc-1",
            "jcode://",
            "jcode://pairing?host=a&code=1",
            "jcode://pairs?host=a&code=1",
        ] {
            let error = parse(text).unwrap_err();
            assert!(
                matches!(error, PairLinkError::NotPair),
                "{text:?} gave {error:?}"
            );
        }
    }

    #[test]
    fn rejects_missing_values() {
        assert_eq!(
            parse("jcode://pair?port=443&code=1").unwrap_err(),
            PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Missing)
        );
        assert_eq!(
            parse("jcode://pair?host=&port=443&code=1").unwrap_err(),
            PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Missing)
        );
        assert_eq!(
            parse("jcode://pair?host=a.example.org&port=443").unwrap_err(),
            PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Missing)
        );
        assert_eq!(
            parse("jcode://pair?host=a.example.org&port=443&code=").unwrap_err(),
            PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Missing)
        );
        assert_eq!(
            parse("jcode://pair").unwrap_err(),
            PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Missing)
        );
        // A port is optional and defaults to HTTPS.
        let link = parse("jcode://pair?host=a.example.org&code=123456").unwrap();
        assert_eq!(link.port(), 443);
    }

    #[test]
    fn rejects_a_bad_host() {
        for host in [
            "a.example.org:8443",
            "https://a.example.org",
            "user@a.example.org",
            "a.example.org/path",
            "a.example.org%2Fpath",
            "-a.example.org",
            "a.example.org-",
            "a..example.org",
            ".a.example.org",
            "a%20b.example.org",
            "[::1]",
            "a\"b.example.org",
            "host#fragment",
            "host%3Fquery",
        ] {
            let text = format!("jcode://pair?host={host}&port=443&code=1");
            let error = parse(&text).unwrap_err();
            assert!(
                matches!(
                    error,
                    PairLinkError::Incomplete(Host::Invalid | Host::NotHttps, _, _)
                ),
                "{text} gave {error:?}"
            );
        }
        let long = "a".repeat(63);
        let too_long = format!("jcode://pair?host={long}.{long}.{long}.{long}&code=1");
        assert!(parse(&too_long).is_err(), "host over 253 bytes");
        let label = "a".repeat(64);
        let long_label = format!("jcode://pair?host={label}.example.org&code=1");
        assert_eq!(
            parse(&long_label).unwrap_err(),
            PairLinkError::Incomplete(Host::Invalid, Port::Missing, Code::Missing)
        );
    }

    #[test]
    fn rejects_a_bad_port() {
        for port in ["0", "65536", "99999", "-1", "+443", "443a", "4 43", "0x1bb"] {
            let text = format!("jcode://pair?host=a.example.org&port={port}&code=1");
            let error = parse(&text).unwrap_err();
            assert!(
                matches!(error, PairLinkError::Incomplete(_, Port::Invalid, _)),
                "{text} gave {error:?}"
            );
        }
    }

    #[test]
    fn rejects_a_bad_code() {
        for code in [
            "123%20456",
            "123%2F456",
            "123%0A456",
            "123%3B456",
            "code%20with%20space",
        ] {
            let text = format!("jcode://pair?host=a.example.org&port=443&code={code}");
            let error = parse(&text).unwrap_err();
            assert!(
                matches!(error, PairLinkError::Incomplete(_, _, Code::Invalid)),
                "{text} gave {error:?}"
            );
        }
        let long = format!(
            "jcode://pair?host=a.example.org&port=443&code={}",
            "9".repeat(65)
        );
        assert_eq!(
            parse(&long).unwrap_err(),
            PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Invalid)
        );
    }

    #[test]
    fn rejects_a_duplicated_value() {
        for text in [
            "jcode://pair?host=a.example.org&host=b.example.org&code=1",
            "jcode://pair?host=a.example.org&port=443&port=8443&code=1",
            "jcode://pair?host=a.example.org&code=1&code=2",
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn rejects_an_oversized_or_control_payload() {
        let big = format!(
            "jcode://pair?host=a.example.org&port=443&code=123456&pad={}",
            "x".repeat(MAX_LINK_BYTES)
        );
        assert_eq!(parse(&big).unwrap_err(), PairLinkError::TooLong);
        assert_eq!(parse(&"x".repeat(4096)).unwrap_err(), PairLinkError::TooLong);
        assert_eq!(parse(&"9".repeat(MAX_LINK_BYTES + 1)).unwrap_err(), PairLinkError::TooLong);
        assert_eq!(
            parse("jcode://pair?host=a.example.org&port=443&code=123%0A456").unwrap_err(),
            PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Invalid)
        );
        assert_eq!(
            parse("jcode://pair?host=a.example.org&port=443&code=1\n").unwrap().code(),
            "1",
            "a trailing newline is trimmed, not part of the code"
        );
        assert_eq!(
            parse("jcode://pair?host=a.exa\nmple.org&code=1").unwrap_err(),
            PairLinkError::NotJcode
        );
        // Longest accepted payload still parses.
        let code = "9".repeat(32);
        let text = format!("jcode://pair?host=a.example.org&port=443&code={code}");
        assert!(text.len() < MAX_LINK_BYTES);
        assert_eq!(parse(&text).unwrap().code(), code);
    }

    #[test]
    fn explains_a_used_or_expired_code() {
        assert_eq!(
            refusal_message("Invalid or expired pairing code"),
            Some("The pairing code is wrong, used or expired. Run jcode-pair on the server for a new code.")
        );
        assert_eq!(refusal_message("  invalid or expired pairing code "), refusal_message("Invalid or expired pairing code"));
        assert_eq!(refusal_message("device limit reached"), None);
        assert_eq!(refusal_message(""), None);
    }

    #[test]
    fn messages_are_plain_english() {
        let errors = [
            PairLinkError::TooLong,
            PairLinkError::NotJcode,
            PairLinkError::NotPair,
            PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Missing),
            PairLinkError::Incomplete(Host::Invalid, Port::Missing, Code::Missing),
            PairLinkError::Incomplete(Host::NotHttps, Port::Missing, Code::Missing),
            PairLinkError::Incomplete(Host::Missing, Port::Invalid, Code::Missing),
            PairLinkError::Incomplete(Host::Missing, Port::Missing, Code::Invalid),
        ];
        for error in &errors {
            let text = error.message();
            assert!(text.ends_with('.'), "{text}");
            assert!(!text.contains('\u{2014}'), "{text}");
            assert!(!text.contains('\n'), "{text}");
        }
    }
}

//! What every question to a service on the web is written with, and what
//! every busy one answers. The asking itself is `crate::platform::web`'s.

use std::time::Duration;

use chrono::{DateTime, Utc};

/// Writes `value` behind `query` as a value of a URL's query.
pub(super) fn encode(value: &str, query: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            query.push(char::from(byte));
        } else {
            query.push('%');
            query.push(char::from(HEX[usize::from(byte >> 4)]));
            query.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
}

/// How long a `Retry-After` says to wait: seconds, or until a date.
pub(crate) fn retry_after(said: &str, now: DateTime<Utc>) -> Option<Duration> {
    let said = said.trim();
    if let Ok(seconds) = said.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let until = DateTime::parse_from_rfc2822(said).ok()?;
    Some((until.to_utc() - now).to_std().unwrap_or_default())
}

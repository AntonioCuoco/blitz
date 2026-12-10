//! How the browser identifies itself, in one place for the network
//! (`User-Agent`) and for script (`navigator`).
//!
//! Sites sniff these values. An unknown or outdated identity gets "browser not
//! supported" pages (YouTube), bot challenges (Cloudflare, Akamai) or broken
//! feature detection, so Blitz reports a current Chromium-compatible identity,
//! as most browsers built on other engines do. The operating system part is the
//! real one.

/// The Chromium major version the identity claims compatibility with.
pub const CHROMIUM_VERSION: &str = "143";

/// The operating-system token of the user agent string.
pub const fn os_token() -> &'static str {
    if cfg!(target_os = "windows") {
        "Windows NT 10.0; Win64; x64"
    } else if cfg!(target_os = "macos") {
        "Macintosh; Intel Mac OS X 10_15_7"
    } else if cfg!(target_os = "android") {
        "Linux; Android 10; K"
    } else {
        "X11; Linux x86_64"
    }
}

/// `navigator.platform`.
pub const fn platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "Win32"
    } else if cfg!(target_os = "macos") {
        "MacIntel"
    } else {
        "Linux x86_64"
    }
}

/// `navigator.userAgentData.platform` (and the `Sec-CH-UA-Platform` header).
pub const fn client_hints_platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else if cfg!(target_os = "android") {
        "Android"
    } else {
        "Linux"
    }
}

/// The `User-Agent` header and `navigator.userAgent`.
pub fn user_agent() -> String {
    format!(
        "Mozilla/5.0 ({}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{CHROMIUM_VERSION}.0.0.0 Safari/537.36",
        os_token()
    )
}

/// The `Sec-CH-UA` header (low-entropy client hints, sent by default).
pub fn client_hints_brands() -> String {
    format!("\"Chromium\";v=\"{CHROMIUM_VERSION}\", \"Not_A Brand\";v=\"24\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_consistent() {
        let ua = user_agent();
        assert!(ua.starts_with("Mozilla/5.0 ("));
        assert!(ua.contains(os_token()));
        assert!(ua.contains(&format!("Chrome/{CHROMIUM_VERSION}")));
        assert!(client_hints_brands().contains(CHROMIUM_VERSION));
    }
}

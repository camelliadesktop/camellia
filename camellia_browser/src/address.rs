// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! BR1: what the address bar's text means. Pure; unit-tested off device.
//!
//! Text that is an address is loaded (`example.com` becomes
//! `https://example.com`); anything else is searched with the configured
//! search URL, whose `%s` is replaced by the escaped query
//! (documentation/br1_camellia_browser.md §1).

/// Schemes typed as they are. Anything else with a colon (`fuchsia os:
/// review`) is searched, not handed to the engine to refuse.
/// `fuchsia-dir:` reaches only the browser's own bundled pages (BR6 §1).
const SCHEMES: &[&str] = &["http:", "https:", "data:", "about:", "view-source:", "fuchsia-dir:"];

/// The URL to load for `input`, or `None` for an empty bar.
pub fn resolve(input: &str, search_url: &str) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if SCHEMES.iter().any(|s| lower.starts_with(s)) {
        return Some(text.to_string());
    }
    if text.chars().any(char::is_whitespace) {
        return Some(search(text, search_url));
    }
    if is_ipv6_literal(text) {
        return Some(format!("http://{text}"));
    }
    let host = host_of(text);
    if is_local(host) {
        return Some(format!("http://{text}"));
    }
    if looks_like_domain(host) {
        return Some(format!("https://{text}"));
    }
    Some(search(text, search_url))
}

/// The host part of scheme-less `text`: up to the first `/`, `?` or `#`,
/// without a `:port`.
fn host_of(text: &str) -> &str {
    let end = text.find(['/', '?', '#']).unwrap_or(text.len());
    let authority = &text[..end];
    match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => authority,
    }
}

/// Bracketed IPv6 literal with optional `:port` and path (`[::1]:8080/x`).
fn is_ipv6_literal(text: &str) -> bool {
    text.starts_with('[')
        && url::Url::parse(&format!("http://{text}"))
            .is_ok_and(|u| matches!(u.host(), Some(url::Host::Ipv6(_))))
}

/// `localhost` and dotted IPv4 addresses, which are usually plain HTTP.
fn is_local(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || is_ipv4(host)
}

fn is_ipv4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.parse::<u8>().is_ok())
}

/// At least two labels, letters/digits/hyphens, a last label of letters
/// (`example.com`, `bbc.co.uk`; not `v1.2`, not `.com`).
fn looks_like_domain(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let label_ok = |l: &&str| {
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_alphanumeric() || c == '-')
    };
    let tld = labels[labels.len() - 1];
    labels.iter().all(label_ok) && tld.len() >= 2 && tld.chars().all(char::is_alphabetic)
}

/// `search_url` with `%s` replaced by `query`, form-escaped. A template with
/// no `%s` gets the query appended.
pub fn search(query: &str, search_url: &str) -> String {
    let escaped = escape_query(query);
    if search_url.contains("%s") {
        search_url.replace("%s", &escaped)
    } else {
        format!("{search_url}{escaped}")
    }
}

/// `application/x-www-form-urlencoded`: unreserved bytes kept, space as `+`,
/// everything else `%XX` (UTF-8 bytes).
fn escape_query(query: &str) -> String {
    let mut out = String::with_capacity(query.len() * 3);
    for b in query.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// What the address bar shows for a loaded `url`: the URL itself, except
/// a `data:` URL, which is shortened (it can be the whole page), and an
/// `http(s)` URL's `user:password@`, which is dropped (BR6, #12:
/// `https://google.com@evil.example` is evil.example; BR8: parsed with the
/// WHATWG `url` crate so `\` path delimiters match Chromium's `GURL`).
pub fn display(url: &str) -> String {
    const MAX_DATA: usize = 64;
    if url.len() > MAX_DATA && url.to_ascii_lowercase().starts_with("data:") {
        let mut end = MAX_DATA;
        while !url.is_char_boundary(end) {
            end -= 1;
        }
        return format!("{}…", &url[..end]);
    }
    match parse_web_url(url) {
        Some(mut parsed) => {
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            parsed.to_string()
        }
        None => url.to_string(),
    }
}

/// What logs and Inspect may say about `url` (BR6, #6). A network page is
/// the user's -- its path and query can carry a search, a token, a name --
/// so only its scheme and host; a local page (`data:`, `about:`, the
/// bundled pages, this machine) in full, as the scenarios read it.
pub fn redacted(url: &str) -> String {
    if is_local_page(url) {
        return url.to_string();
    }
    match parse_web_url(url) {
        Some(parsed) => {
            let host = parsed.host_str().unwrap_or("");
            match parsed.port() {
                Some(port) => format!("{}://{host}:{port}/…", parsed.scheme()),
                None => format!("{}://{host}/…", parsed.scheme()),
            }
        }
        None => match url.split_once(':') {
            Some((scheme, _)) => format!("{scheme}:…"),
            None => "…".to_string(),
        },
    }
}

/// A page with no network origin, or one on this machine.
pub fn is_local_page(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if ["data:", "about:", "fuchsia-dir:"].iter().any(|s| lower.starts_with(s)) {
        return true;
    }
    parse_web_url(url).is_some_and(|p| is_loopback_url(&p))
}

/// Parse an `http(s)` URL with the WHATWG parser (same rules as Chromium's
/// `GURL`, including `\` path delimiters and IP normalization).
fn parse_web_url(raw: &str) -> Option<url::Url> {
    let parsed = url::Url::parse(raw).ok()?;
    if matches!(parsed.scheme(), "http" | "https") && parsed.has_host() {
        Some(parsed)
    } else {
        None
    }
}

fn is_loopback_url(parsed: &url::Url) -> bool {
    match parsed.host() {
        Some(url::Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// BR3: what the address bar says about the page's connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    /// HTTPS. WebEngine refuses a page whose certificate does not verify
    /// (no interstitial to click through), so a loaded HTTPS page was
    /// fetched over a verified, encrypted connection.
    Secure,
    /// Plain HTTP to another machine: anyone on the way can read or change
    /// it, so nothing should be typed into it.
    NotSecure,
    /// Nothing to say: this machine (`localhost`, `127.x`, `[::1]`), a page
    /// with no network origin (`data:`, `about:`), or an error page.
    Neutral,
}

/// BR8: format the window title from a sanitized page title and the app's own
/// name, wrapping the page's part in a Unicode First-Strong Isolate
/// (`U+2068..U+2069`) so RTL page titles render naturally without reordering
/// the `— <app_name>` suffix. The page's own isolate characters
/// (`U+2066..U+2069`) are dropped first: an initiator it left open would
/// swallow the closing `U+2069` and carry the suffix into the page's isolate.
pub fn format_window_title(clean_page_title: &str, app_name: &str) -> String {
    let page: String =
        clean_page_title.chars().filter(|c| !matches!(c, '\u{2066}'..='\u{2069}')).collect();
    let trimmed = page.trim();
    if trimmed.is_empty() {
        app_name.to_string()
    } else {
        format!("\u{2068}{trimmed}\u{2069} \u{2014} {app_name}")
    }
}

/// BR9: the site a page is from, as the address bar names it while it shows
/// the title: the host (and a port), from the URL the engine reports --
/// never from the page, which cannot change it. An `http(s)` host is the
/// WHATWG parser's ASCII form (an internationalized name in punycode), so a
/// look-alike in another script shows as what it is; a scheme with no host
/// (`data:`, `about:`) names the scheme.
pub fn site(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(parsed) => match parsed.host_str() {
            Some(host) if !host.is_empty() => match parsed.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            },
            _ => format!("{}:", parsed.scheme()),
        },
        Err(_) => String::new(),
    }
}

/// BR9: what the address bar shows while it is not focused: the site
/// first, then the page's (sanitized) title in a bidi isolate -- the site
/// is what the badge vouches for, and a page that titles itself as another
/// site still follows its own. The title alone is never shown.
pub fn bar_title(url: &str, clean_page_title: &str) -> String {
    let site = site(url);
    let title: String =
        clean_page_title.chars().filter(|c| !matches!(c, '\u{2066}'..='\u{2069}')).collect();
    let title = title.trim();
    if site.is_empty() {
        return String::new();
    }
    if title.is_empty() || title == site {
        site
    } else {
        format!("{site} \u{2014} \u{2068}{title}\u{2069}")
    }
}

/// BR3/BR8: the effective connection badge for the address bar. While a
/// navigation submitted from the bar has not yet committed (or failed before
/// committing), the badge stays `Neutral` so the previous page's padlock is
/// never paired with a new address.
pub fn effective_security(page_url: &str, error_page: bool, pending_navigation: bool) -> Security {
    if pending_navigation {
        return Security::Neutral;
    }
    security(page_url, error_page)
}

/// The connection badge for a loaded `url`; `error_page` when the engine
/// shows its own error page instead of the site.
pub fn security(url: &str, error_page: bool) -> Security {
    if error_page {
        return Security::Neutral;
    }
    let Some(parsed) = parse_web_url(url) else {
        return Security::Neutral;
    };
    if parsed.scheme() == "https" {
        return Security::Secure;
    }
    if is_loopback_url(&parsed) { Security::Neutral } else { Security::NotSecure }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOGLE: &str = "https://www.google.com/search?q=%s";

    #[test]
    fn the_bar_names_the_site_before_the_title() {
        assert_eq!(
            bar_title("https://www.google.com/search?q=x", "Google"),
            "www.google.com \u{2014} \u{2068}Google\u{2069}"
        );
        // A page posing as another site still follows its own.
        assert_eq!(
            bar_title("https://evil.example/login", "https://accounts.google.com"),
            "evil.example \u{2014} \u{2068}https://accounts.google.com\u{2069}"
        );
        // Its own isolates cannot carry the site into the title's.
        assert_eq!(
            bar_title("https://evil.example/", "\u{2067}x"),
            "evil.example \u{2014} \u{2068}x\u{2069}"
        );
        // No title, or the site again: the site alone.
        assert_eq!(bar_title("https://example.com/", "  "), "example.com");
        assert_eq!(bar_title("https://example.com/", "example.com"), "example.com");
        // A port, an internationalized name (punycode), no host.
        assert_eq!(site("http://localhost:8080/"), "localhost:8080");
        assert_eq!(site("https://\u{0430}pple.com/"), "xn--pple-43d.com");
        assert_eq!(site("data:text/html,hi"), "data:");
        assert_eq!(site("fuchsia-dir://camellia/index.html"), "camellia");
        assert_eq!(site(""), "");
        assert_eq!(bar_title("", "Anything"), "");
    }

    fn r(s: &str) -> String {
        resolve(s, GOOGLE).unwrap()
    }

    #[test]
    fn empty_is_nothing() {
        assert_eq!(resolve("", GOOGLE), None);
        assert_eq!(resolve("   \t", GOOGLE), None);
    }

    #[test]
    fn urls_with_a_scheme_are_loaded_as_typed() {
        assert_eq!(r("https://example.com/a?b=c"), "https://example.com/a?b=c");
        assert_eq!(r("  http://example.com  "), "http://example.com");
        assert_eq!(r("HTTPS://Example.com"), "HTTPS://Example.com");
        assert_eq!(r("about:blank"), "about:blank");
        assert_eq!(
            r("data:text/html,<title>t</title><p>hi there</p>"),
            "data:text/html,<title>t</title><p>hi there</p>"
        );
    }

    #[test]
    fn domains_get_https() {
        assert_eq!(r("example.com"), "https://example.com");
        assert_eq!(r("bbc.co.uk/news"), "https://bbc.co.uk/news");
        assert_eq!(r("www.example.com:8443/x?y"), "https://www.example.com:8443/x?y");
        assert_eq!(r("my-site.dev"), "https://my-site.dev");
    }

    #[test]
    fn local_hosts_get_http() {
        assert_eq!(r("localhost"), "http://localhost");
        assert_eq!(r("localhost:8080/app"), "http://localhost:8080/app");
        assert_eq!(r("192.168.1.10"), "http://192.168.1.10");
        assert_eq!(r("10.0.2.2:8083/x"), "http://10.0.2.2:8083/x");
    }

    #[test]
    fn everything_else_is_searched() {
        assert_eq!(r("fuchsia os"), "https://www.google.com/search?q=fuchsia+os");
        assert_eq!(r("fuchsia"), "https://www.google.com/search?q=fuchsia");
        assert_eq!(r("v1.2"), "https://www.google.com/search?q=v1.2");
        assert_eq!(r("c++ & rust"), "https://www.google.com/search?q=c%2B%2B+%26+rust");
        assert_eq!(r("café"), "https://www.google.com/search?q=caf%C3%A9");
        assert_eq!(r(".com"), "https://www.google.com/search?q=.com");
        assert_eq!(r("999.1.1.1"), "https://www.google.com/search?q=999.1.1.1");
        assert_eq!(r("mailto:x@y.z"), "https://www.google.com/search?q=mailto%3Ax%40y.z");
    }

    #[test]
    fn the_search_url_is_configurable() {
        assert_eq!(
            resolve("a b", "https://duckduckgo.com/?q=%s").unwrap(),
            "https://duckduckgo.com/?q=a+b"
        );
        assert_eq!(resolve("a b", "https://s.example/?q=").unwrap(), "https://s.example/?q=a+b");
    }

    #[test]
    fn long_data_urls_are_shortened_for_display() {
        assert_eq!(display("https://example.com/"), "https://example.com/");
        let long = format!("data:text/html,{}", "x".repeat(200));
        let shown = display(&long);
        assert!(shown.starts_with("data:text/html,xxx") && shown.ends_with('…'));
        assert!(shown.chars().count() <= 65);
    }

    #[test]
    fn user_info_is_never_shown() {
        assert_eq!(display("https://google.com@evil.example/login"), "https://evil.example/login");
        assert_eq!(display("http://u:p@example.com:8080/x?y#z"), "http://example.com:8080/x?y#z");
        assert_eq!(display("https://example.com/a@b"), "https://example.com/a@b");
        assert_eq!(display("about:blank"), "about:blank");
    }

    #[test]
    fn network_pages_are_redacted_to_their_origin() {
        assert_eq!(redacted("https://www.google.com/search?q=secret"), "https://www.google.com/…");
        assert_eq!(
            redacted("http://u:p@example.com:8080/reset?token=1"),
            "http://example.com:8080/…"
        );
        assert_eq!(redacted("view-source:https://example.com/x"), "view-source:…");
        // Local pages are the scenarios' fixtures, kept whole.
        for url in [
            "data:text/html,hi",
            "about:blank",
            "fuchsia-dir://camellia/index.html",
            "http://localhost:1/x?y",
            "http://127.0.0.1:8000/a",
        ] {
            assert_eq!(redacted(url), url);
        }
    }

    #[test]
    fn the_bundled_pages_load_as_typed() {
        assert_eq!(r("fuchsia-dir://camellia/index.html"), "fuchsia-dir://camellia/index.html");
        assert_eq!(security("fuchsia-dir://camellia/index.html", false), Security::Neutral);
    }

    #[test]
    fn https_is_secure() {
        assert_eq!(security("https://example.com/", false), Security::Secure);
        assert_eq!(security("HTTPS://Example.com", false), Security::Secure);
    }

    #[test]
    fn http_to_another_machine_is_not_secure() {
        assert_eq!(security("http://example.com/login", false), Security::NotSecure);
        assert_eq!(security("http://10.0.2.2:8000/", false), Security::NotSecure);
        assert_eq!(security("http://127.0.0.1@evil.example/", false), Security::NotSecure);
    }

    #[test]
    fn this_machine_and_pages_without_an_origin_are_neutral() {
        for url in [
            "http://localhost:8000/",
            "http://127.0.0.1/",
            "http://[::1]:80/",
            "http://app.localhost/",
            "data:text/html,hi",
            "about:blank",
        ] {
            assert_eq!(security(url, false), Security::Neutral, "{url}");
        }
    }

    #[test]
    fn an_error_page_says_nothing() {
        assert_eq!(security("https://expired.badssl.com/", true), Security::Neutral);
        assert_eq!(security("http://example.com/", true), Security::Neutral);
    }

    #[test]
    fn backslash_cannot_spoof_authority_or_loopback() {
        // BR8: WHATWG URL parsing treats `\` as a path delimiter for http(s),
        // matching Chromium's GURL.
        assert_eq!(
            display("https://evil.example\\@google.com/login"),
            "https://evil.example/@google.com/login"
        );
        assert_eq!(redacted("https://evil.example\\@google.com/login"), "https://evil.example/…");
        assert_eq!(security("http://evil.example\\@localhost/", false), Security::NotSecure);
        assert_eq!(security("https://", false), Security::Neutral);
    }

    #[test]
    fn ipv6_literals_get_http() {
        assert_eq!(r("[::1]:8080/app"), "http://[::1]:8080/app");
        assert_eq!(r("[::1]"), "http://[::1]");
    }

    #[test]
    fn window_title_isolates_page_title_from_app_name() {
        assert_eq!(
            format_window_title("Example", "Demo: Camellia Browser"),
            "\u{2068}Example\u{2069} \u{2014} Demo: Camellia Browser"
        );
        assert_eq!(format_window_title("   ", "Demo: Camellia Browser"), "Demo: Camellia Browser");
        // Unbalanced isolates from the page cannot leave the suffix inside one.
        assert_eq!(
            format_window_title("\u{2067}\u{2067}Settings\u{2069}", "App"),
            "\u{2068}Settings\u{2069} \u{2014} App"
        );
        assert_eq!(format_window_title("\u{2066}\u{2069}", "App"), "App");
    }

    #[test]
    fn pending_navigation_never_inherits_previous_padlock() {
        // On an HTTPS page, submitting a new URL (or failing to load it) must
        // keep the badge Neutral until the next URL commits.
        assert_eq!(effective_security("https://example.com/", false, false), Security::Secure);
        assert_eq!(effective_security("https://example.com/", false, true), Security::Neutral);
    }
}

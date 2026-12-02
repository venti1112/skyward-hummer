//! Pages for the browser: one fetched, with the stylesheets and images it
//! names fetched beside it, so the page can be laid out without reaching
//! the network again.

use crate::http::Servers;
use base64::Engine as _;
use std::collections::HashMap;
use ureq::ResponseExt as _;

/// How much of a page is kept: a page larger than this is cut short.
const PAGE_LIMIT: u64 = 4 << 20;

/// How much of one stylesheet or image is kept.
const PART_LIMIT: u64 = 2 << 20;

/// How many stylesheets and images are fetched beside a page.
const STYLESHEETS: usize = 6;
const IMAGES: usize = 24;

/// How much of everything fetched beside a page is kept.
const PARTS_LIMIT: usize = 16 << 20;

/// What the browser draws a page from.
pub struct Source {
    /// The address the page was fetched from, after redirects.
    pub url: String,
    /// The page's HTML.
    pub html: String,
    /// Its stylesheets, by absolute address.
    pub css: Vec<(String, String)>,
    /// Its images, by absolute address, as they came.
    pub images: Vec<(String, Vec<u8>)>,
}

/// Why a page could not be fetched, as the page tells the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The address is not one a request can go to.
    BadAddress,
    /// No server answered, or the answer did not come whole.
    Unreachable(String),
    /// The server answered with this status.
    Status(u16),
    /// The answer held nothing to show.
    Empty,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::BadAddress => f.write_str("the address is not one to go to"),
            Failure::Unreachable(why) => f.write_str(why),
            Failure::Status(code) => write!(f, "the server answered {code}"),
            Failure::Empty => f.write_str("the server sent nothing to show"),
        }
    }
}

impl std::error::Error for Failure {}

/// The browser's own name with the server, as a phone's browser gives it.
const AGENT: &str = "Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/121.0 Mobile Safari/537.36";

/// Fetch `url`, and what it names, over an agent that looks names up in
/// `servers`.
pub fn fetch(servers: Servers, url: &str) -> std::result::Result<Source, Failure> {
    let agent = crate::http::agent(servers);
    let (final_url, html) = get_text(&agent, url)?;
    let (base, css_urls, image_urls) = scan(&html, &final_url);
    let base = base.unwrap_or_else(|| final_url.clone());
    let mut source = Source { url: final_url, html, css: Vec::new(), images: Vec::new() };
    let mut spent = 0usize;
    for href in css_urls.iter().take(STYLESHEETS) {
        let href = resolve(&base, href);
        let Ok((at, bytes)) = get_bytes(&agent, &href) else { continue };
        if bytes.len() > PART_LIMIT as usize || spent + bytes.len() > PARTS_LIMIT {
            continue;
        }
        spent += bytes.len();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        // The pictures the stylesheet names, fetched with it.
        for image in urls_in_css(&text) {
            let absolute = resolve(&at, &image);
            if source.images.iter().any(|(u, _)| *u == absolute) || source.images.len() >= IMAGES {
                continue;
            }
            if let Some(bytes) = get_data(&absolute).or_else(|| get_bytes(&agent, &absolute).ok().map(|(_, b)| b))
                && bytes.len() <= PART_LIMIT as usize
                && spent + bytes.len() <= PARTS_LIMIT
            {
                spent += bytes.len();
                source.images.push((absolute, bytes));
            }
        }
        source.css.push((at, text));
    }
    for src in image_urls.iter().take(IMAGES) {
        let absolute = resolve(&base, src);
        if source.images.iter().any(|(u, _)| *u == absolute) || source.images.len() >= IMAGES {
            continue;
        }
        let got = match get_data(&absolute) {
            Some(bytes) => Some(bytes),
            None => get_bytes(&agent, &absolute).ok().map(|(_, b)| b),
        };
        if let Some(bytes) = got
            && bytes.len() <= PART_LIMIT as usize
            && spent + bytes.len() <= PARTS_LIMIT
        {
            spent += bytes.len();
            source.images.push((absolute, bytes));
        }
    }
    Ok(source)
}

/// What a `data:` URL carries, if it is one.
fn get_data(url: &str) -> Option<Vec<u8>> {
    url.starts_with("data:").then(|| data_bytes(url)).flatten()
}

/// `url` fetched as text, with the address it came from after redirects.
fn get_text(agent: &ureq::Agent, url: &str) -> std::result::Result<(String, String), Failure> {
    let (url, bytes) = get_bytes(agent, url)?;
    if bytes.is_empty() {
        return Err(Failure::Empty);
    }
    Ok((url, String::from_utf8_lossy(&bytes).into_owned()))
}

/// `url` fetched, with the address it came from after redirects.
fn get_bytes(agent: &ureq::Agent, url: &str) -> std::result::Result<(String, Vec<u8>), Failure> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(Failure::BadAddress);
    }
    let mut response = agent
        .get(url)
        .header("User-Agent", AGENT)
        .header("Accept", "text/html,application/xhtml+xml,image/*,*/*;q=0.8")
        .call()
        .map_err(|e| Failure::Unreachable(format!("{e:#}")))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(Failure::Status(status));
    }
    let final_url = response.get_uri().to_string();
    let bytes = response
        .body_mut()
        .with_config()
        .limit(PAGE_LIMIT)
        .read_to_vec()
        .map_err(|e| Failure::Unreachable(format!("{e:#}")))?;
    Ok((final_url, bytes))
}

/// What a page names: its base, its stylesheets and its images, as they
/// stand in the HTML.
fn scan(html: &str, page: &str) -> (Option<String>, Vec<String>, Vec<String>) {
    let mut base = None;
    let mut css = Vec::new();
    let mut images = Vec::new();
    let bytes = html.as_bytes();
    let mut at = 0usize;
    while let Some(open) = find(bytes, at, b'<') {
        at = open + 1;
        if bytes.get(at) == Some(&b'!') {
            // A comment or a declaration: its end is the next `>`.
            at = find(bytes, at, b'>').map_or(bytes.len(), |end| end + 1);
            continue;
        }
        if bytes.get(at) == Some(&b'/') {
            at += 1;
        }
        let start = at;
        while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'-') {
            at += 1;
        }
        let name = html[start..at].to_ascii_lowercase();
        let Some(close) = find(bytes, at, b'>') else { break };
        let inside = &html[at..close];
        at = close + 1;
        match name.as_str() {
            "base" => {
                let attrs = attributes(inside);
                if let Some(href) = attrs.get("href") {
                    base = Some(href.trim().to_string());
                }
            }
            "link" => {
                let attrs = attributes(inside);
                let rel = attrs.get("rel").map(|r| r.to_ascii_lowercase()).unwrap_or_default();
                if rel.split_whitespace().any(|r| r == "stylesheet")
                    && let Some(href) = attrs.get("href")
                {
                    css.push(href.trim().to_string());
                }
            }
            "img" => {
                let attrs = attributes(inside);
                if let Some(src) = attrs.get("src").filter(|s| !s.trim().is_empty()) {
                    images.push(src.trim().to_string());
                } else if let Some(set) = attrs.get("srcset")
                    && let Some(first) = set.split(',').next()
                    && let Some(url) = first.split_whitespace().next()
                {
                    images.push(url.to_string());
                }
            }
            "style" | "script" | "textarea" | "title" => {
                // Their text is not markup; skip to their end.
                let close_tag = format!("</{name}");
                if let Some(end) = html[at..].to_ascii_lowercase().find(&close_tag) {
                    at += end;
                }
            }
            _ => {}
        }
    }
    let base = base.map(|b| resolve(page, &b));
    (base, css, images)
}

fn find(bytes: &[u8], from: usize, byte: u8) -> Option<usize> {
    bytes.get(from..)?.iter().position(|&b| b == byte).map(|at| at + from)
}

/// A tag's attributes by their lowercase names.
fn attributes(tag: &str) -> HashMap<String, String> {
    let bytes = tag.as_bytes();
    let mut out = HashMap::new();
    let mut at = 0;
    while at < bytes.len() {
        while at < bytes.len() && (bytes[at].is_ascii_whitespace() || bytes[at] == b'/') {
            at += 1;
        }
        let start = at;
        while at < bytes.len() && !bytes[at].is_ascii_whitespace() && bytes[at] != b'=' && bytes[at] != b'>' {
            at += 1;
        }
        if start == at {
            break;
        }
        let name = tag[start..at].to_ascii_lowercase();
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        let mut value = String::new();
        if bytes.get(at) == Some(&b'=') {
            at += 1;
            while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            if let Some(&quote) = bytes.get(at).filter(|&&b| b == b'"' || b == b'\'') {
                at += 1;
                let start = at;
                while at < bytes.len() && bytes[at] != quote {
                    at += 1;
                }
                value = tag[start..at].to_string();
                at += 1;
            } else {
                let start = at;
                while at < bytes.len() && !bytes[at].is_ascii_whitespace() && bytes[at] != b'>' {
                    at += 1;
                }
                value = tag[start..at].to_string();
            }
        }
        out.entry(name).or_insert(value);
    }
    out
}

/// The addresses a stylesheet names in `url(...)`, as they stand.
fn urls_in_css(css: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = css.to_ascii_lowercase();
    let mut at = 0;
    while let Some(found) = lower[at..].find("url(") {
        let mut from = at + found + 4;
        while css.as_bytes().get(from).is_some_and(|b| b.is_ascii_whitespace()) {
            from += 1;
        }
        let quote = css.as_bytes().get(from).copied().filter(|b| *b == b'"' || *b == b'\'');
        if quote.is_some() {
            from += 1;
        }
        let mut to = from;
        while let Some(&b) = css.as_bytes().get(to) {
            if Some(b) == quote || (quote.is_none() && b == b')') {
                break;
            }
            to += 1;
        }
        let url = css[from..to].trim();
        if !url.is_empty() && !url.starts_with("data:") {
            out.push(url.to_string());
        }
        at = (to + 1).min(css.len());
        if at >= css.len() {
            break;
        }
    }
    out
}

/// The bytes of a `data:` URL, decoded.
pub fn data_bytes(url: &str) -> Option<Vec<u8>> {
    let rest = url.strip_prefix("data:")?;
    let (head, body) = rest.split_once(',')?;
    if head.split(';').any(|part| part.eq_ignore_ascii_case("base64")) {
        return base64::engine::general_purpose::STANDARD.decode(body.trim()).ok();
    }
    Some(percent_decode(body))
}

fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%'
            && let (Some(high), Some(low)) = (bytes.get(at + 1).and_then(|b| (*b as char).to_digit(16)), bytes.get(at + 2).and_then(|b| (*b as char).to_digit(16)))
        {
            out.push((high * 16 + low) as u8);
            at += 3;
            continue;
        }
        out.push(bytes[at]);
        at += 1;
    }
    out
}

/// The absolute address `href` names from a page at `base`.
pub fn resolve(base: &str, href: &str) -> String {
    let href = href.trim();
    if href.is_empty() {
        return base.to_string();
    }
    let lower = href.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("data:") {
        return encode_url(href);
    }
    let (scheme, rest) = match base.split_once("://") {
        Some((scheme, rest)) => (format!("{scheme}://"), rest),
        None => (String::new(), base),
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if let Some(without) = href.strip_prefix("//") {
        return encode_url(&format!("{scheme}{without}"));
    }
    if href.starts_with('/') {
        return encode_url(&format!("{scheme}{authority}{href}"));
    }
    if href.starts_with('#') {
        let path = base.split('#').next().unwrap_or(base);
        return encode_url(&format!("{path}{href}"));
    }
    if href.starts_with('?') {
        let path = base.split(['?', '#']).next().unwrap_or(base);
        return encode_url(&format!("{path}{href}"));
    }
    if let Some(colon) = href.find(':')
        && !href[..colon].contains('/')
    {
        return href.to_string();
    }
    let folder = match base.rfind('/') {
        Some(at) if at >= scheme.len() + authority.len() => base[..at + 1].to_string(),
        _ => format!("{scheme}{authority}/"),
    };
    encode_url(&normalize(&format!("{folder}{href}")))
}

fn normalize(url: &str) -> String {
    let (prefix, rest) = match url.split_once("://") {
        Some((scheme, rest)) => {
            let end = rest.find('/').unwrap_or(rest.len());
            (format!("{scheme}://{}", &rest[..end]), &rest[end..])
        }
        None => (String::new(), url),
    };
    let (path, tail) = match rest.find(['?', '#']) {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, ""),
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    let path = if joined.starts_with('/') { joined } else { format!("/{joined}") };
    format!("{prefix}{path}{tail}")
}

/// Whether `text` reads as a whole address the browser can go to.
pub fn is_address(text: &str) -> bool {
    let text = text.trim();
    (text.starts_with("http://") || text.starts_with("https://")) && text.len() > 8 && !text.contains(char::is_whitespace)
}

/// The address a typed line asks for: one of its own with the scheme made
/// whole, or a search for what it says.
pub fn wanted(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.starts_with("http://") || text.starts_with("https://") {
        return Some(encode_url(text));
    }
    if text.contains(char::is_whitespace) || !text.contains('.') {
        return Some(format!("https://www.bing.com/search?q={}", encode_url(text)));
    }
    Some(encode_url(&format!("https://{text}")))
}

fn encode_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for b in url.bytes() {
        match b {
            b' ' | b'"' | b'<' | b'>' | b'`' | b'{' | b'}' | b'|' | b'\\' | b'^' | 0x00..=0x1f | 0x7f..=0xff => {
                out.push('%');
                out.push(char::from_digit((b >> 4) as u32, 16).unwrap().to_ascii_uppercase());
                out.push(char::from_digit((b & 0xf) as u32, 16).unwrap().to_ascii_uppercase());
            }
            _ => out.push(b as char),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_names_its_stylesheets_and_its_images() {
        let html = r#"<html><head><base href="/root/"><link rel="stylesheet" href="a.css">
            <style>p { background: url(bg.png) }</style></head>
            <body><img src="/i.png"><img srcset="c.png 1x, d.png 2x"></body></html>"#;
        let (_, css, images) = scan(html, "https://a.b/c");
        assert_eq!(css, ["a.css"]);
        assert_eq!(images, ["/i.png", "c.png"]);
        assert_eq!(resolve("https://a.b/c/d", "e.png"), "https://a.b/c/e.png");
        assert_eq!(resolve("https://a.b/c/d", "../e.png"), "https://a.b/e.png");
    }

    #[test]
    fn a_stylesheet_names_the_pictures_it_wants() {
        assert_eq!(urls_in_css("a{background:url( 'x.png' )} b{background:url(data:image/png;base64,AA)}"), ["x.png"]);
    }

    #[test]
    fn a_typed_line_becomes_an_address_or_a_search() {
        assert_eq!(wanted("example.com"), Some("https://example.com".into()));
        assert_eq!(wanted("https://a.b/c d"), Some("https://a.b/c%20d".into()));
        assert_eq!(wanted("hello there"), Some("https://www.bing.com/search?q=hello%20there".into()));
        assert_eq!(wanted("   "), None);
    }

    #[test]
    fn the_addresses_the_browser_goes_to_read_as_one() {
        assert!(is_address("https://example.com/x"));
        assert!(!is_address("example.com"));
        assert!(!is_address("https://two words.com"));
    }

    #[test]
    fn a_data_url_is_decoded() {
        assert_eq!(data_bytes("data:text/plain,hello%20there"), Some(b"hello there".to_vec()));
        assert_eq!(data_bytes("data:text/plain;base64,aGVsbG8="), Some(b"hello".to_vec()));
    }
}

//! A picture for what plays in a browser without one of its own (a match on TOD, say): the
//! site's icon. The site comes from the address bar of the browser window titled like what
//! plays (none such, no icon: never another tab's); its icon from the site itself (its large
//! "apple-touch-icon", else the icon it names, else /favicon.ico), else Google's or
//! DuckDuckGo's icon service (for sites that turn away anything but a browser). A small one is set in the middle of a square of its own color rather than blown up.
//! Kept per site in %APPDATA%\Hilal\site-icons (and for the run).

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

/// The icon for what plays, titled `title` (PNG), if a browser window shows it.
pub fn for_playing(title: &str) -> Option<Vec<u8>> {
    let title = title.trim();
    if title.chars().count() < 3 {
        return None;
    }
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    let want = title.to_lowercase();
    let (h, _) = crate::mini::browser_windows(title).into_iter().find(|(_, t)| t.to_lowercase().contains(&want))?;
    let host = host(&crate::mini::address(h)?)?;
    for_site(&host)
}

/// The site in an address ("tod.tv/en/...", "https://www.tod.tv/..."), without "www.".
pub fn host(address: &str) -> Option<String> {
    let a = address.trim();
    let a = a.split_once("://").map_or(a, |(_, rest)| rest);
    let host = a.split(['/', '?', '#']).next()?.split(':').next()?.to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_owned();
    (host.contains('.') && !host.contains(' ') && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')).then_some(host)
}

static FOUND: Mutex<Option<HashMap<String, Option<Vec<u8>>>>> = Mutex::new(None);

/// A site's icon, made into a square picture (looked up once).
pub fn for_site(host: &str) -> Option<Vec<u8>> {
    if let Some(known) = FOUND.lock().unwrap().get_or_insert_with(HashMap::new).get(host) {
        return known.clone();
    }
    let file = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Hilal").join("site-icons").join(format!("{host}.png")));
    let icon = file.as_ref().and_then(|f| std::fs::read(f).ok()).or_else(|| {
        let made = fetch(host).and_then(|raw| square(&raw));
        if let (Some(f), Some(bytes)) = (&file, &made) {
            let _ = f.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(f, bytes);
        }
        made
    });
    FOUND.lock().unwrap().get_or_insert_with(HashMap::new).insert(host.to_owned(), icon.clone());
    icon
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(Duration::from_secs(8)).user_agent("Hilal (https://github.com/Mohamedemad27/hilal)").build()
}

fn get(a: &ureq::Agent, url: &str) -> Option<Vec<u8>> {
    let resp = a.get(url).call().ok()?;
    let mut bytes = Vec::new();
    resp.into_reader().take(2 << 20).read_to_end(&mut bytes).ok()?;
    (bytes.len() > 64).then_some(bytes)
}

/// The site's own icon (the largest it names), else DuckDuckGo's for it.
fn fetch(host: &str) -> Option<Vec<u8>> {
    let a = agent();
    let base = format!("https://{host}");
    let mut tries: Vec<String> = Vec::new();
    if let Some(page) = a.get(&format!("{base}/")).call().ok().and_then(|r| r.into_string().ok()) {
        tries.extend(icon_links(&page, &base));
    }
    tries.push(format!("{base}/favicon.ico"));
    // (A site that turns away anything but a browser: the icon services' copies.)
    tries.push(format!("https://www.google.com/s2/favicons?domain={host}&sz=128"));
    tries.push(format!("https://icons.duckduckgo.com/ip3/{host}.ico"));
    tries.iter().find_map(|u| get(&a, u).filter(|b| image::load_from_memory(b).is_ok()))
}

/// The icons a page names (`<link rel="...icon..." href=...>`), largest first: its
/// "apple-touch-icon" (a large square) ahead of the rest; not SVG.
fn icon_links(page: &str, base: &str) -> Vec<String> {
    let low = page.to_lowercase();
    let mut found: Vec<(u32, String)> = Vec::new();
    let mut at = 0;
    while let Some(i) = low[at..].find("<link") {
        let start = at + i;
        let end = low[start..].find('>').map_or(low.len(), |e| start + e);
        let tag = &page[start..end];
        let tag_low = &low[start..end];
        at = end;
        let Some(rel) = attr(tag, tag_low, "rel") else { continue };
        let rel = rel.to_lowercase();
        if !rel.contains("icon") || tag_low.contains(".svg") || tag_low.contains("image/svg") {
            continue;
        }
        let Some(href) = attr(tag, tag_low, "href") else { continue };
        let size = attr(tag, tag_low, "sizes").and_then(|s| s.split(['x', 'X']).next().and_then(|n| n.trim().parse().ok())).unwrap_or(if rel.contains("apple") { 180 } else { 32 });
        let url = if href.starts_with("http://") || href.starts_with("https://") {
            href.to_owned()
        } else if let Some(rest) = href.strip_prefix("//") {
            format!("https://{rest}")
        } else if href.starts_with('/') {
            format!("{base}{href}")
        } else {
            format!("{base}/{href}")
        };
        found.push((size, url.replace("&amp;", "&")));
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|f| f.1).collect()
}

/// An attribute's value in a tag (quoted either way, or bare).
fn attr<'a>(tag: &'a str, tag_low: &str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=");
    let mut from = 0;
    let i = loop {
        let i = from + tag_low[from..].find(&key)?;
        // (A whole word: "rel=", not "data-rel=".)
        if i == 0 || !tag_low.as_bytes()[i - 1].is_ascii_alphanumeric() && tag_low.as_bytes()[i - 1] != b'-' {
            break i;
        }
        from = i + key.len();
    };
    let rest = &tag[i + key.len()..];
    match rest.chars().next()? {
        q @ ('"' | '\'') => rest[1..].split(q).next(),
        _ => rest.split([' ', '>', '/']).next(),
    }
    .filter(|v| !v.is_empty())
}

/// The icon as a square picture (PNG): as it is when large (128 px or more), else set at the
/// middle of a 160 px square of its own color, darkened.
fn square(raw: &[u8]) -> Option<Vec<u8>> {
    use image::{imageops, GenericImageView, Rgba, RgbaImage};
    let img = image::load_from_memory(raw).ok()?;
    let (w, h) = img.dimensions();
    let out: RgbaImage = if w.min(h) >= 128 {
        img.to_rgba8()
    } else {
        let icon = img.resize(96, 96, imageops::FilterType::CatmullRom).to_rgba8();
        // Its color: the average of its solid pixels.
        let (mut sum, mut n) = ([0u64; 3], 0u64);
        for p in icon.pixels().filter(|p| p[3] > 200) {
            for k in 0..3 {
                sum[k] += p[k] as u64;
            }
            n += 1;
        }
        let avg = if n > 0 { sum.map(|s| (s / n) as u8) } else { [60, 60, 70] };
        let bg = Rgba([avg[0] / 4 + 10, avg[1] / 4 + 10, avg[2] / 4 + 12, 255]);
        let mut canvas = RgbaImage::from_pixel(160, 160, bg);
        let (x, y) = ((160 - icon.width()) / 2, (160 - icon.height()) / 2);
        imageops::overlay(&mut canvas, &icon, x as i64, y as i64);
        canvas
    };
    let mut bytes = std::io::Cursor::new(Vec::new());
    out.write_to(&mut bytes, image::ImageFormat::Png).ok()?;
    Some(bytes.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_and_links() {
        assert_eq!(host("tod.tv/en/sports/football/watch").as_deref(), Some("tod.tv"));
        assert_eq!(host("https://www.youtube.com/watch?v=x").as_deref(), Some("youtube.com"));
        assert_eq!(host("search words here"), None);
        let page = r#"<head><link rel="icon" href="/fav-32.png" sizes="32x32"><link data-rel="x" rel='apple-touch-icon' href="https://cdn.x.com/a180.png"><link rel="icon" href="/logo.svg"></head>"#;
        assert_eq!(icon_links(page, "https://x.com"), vec!["https://cdn.x.com/a180.png".to_owned(), "https://x.com/fav-32.png".to_owned()]);
    }

    /// Each try for TOD's icon, and what it got (network). Run with --ignored --nocapture.
    #[test]
    #[ignore]
    fn tod_tries() {
        let a = agent();
        for u in ["https://tod.tv/", "https://www.tod.tv/", "https://icons.duckduckgo.com/ip3/www.tod.tv.ico"] {
            match a.get(u).call() {
                Ok(r) => {
                    let head = format!("{} {}", r.status(), r.content_type());
                    let body = r.into_string().unwrap_or_default();
                    println!("{u}: {head} {} bytes: {}", body.len(), body.chars().take(300).collect::<String>().replace('\n', " "));
                }
                Err(e) => println!("{u}: {e}"),
            }
        }
    }

    /// TOD's icon for real (network), saved to look at. Run with --ignored --nocapture.
    #[test]
    #[ignore]
    fn tod_icon() {
        let raw = fetch("tod.tv").expect("an icon");
        let made = square(&raw).expect("a picture");
        std::fs::create_dir_all(r"K:\hilal\research\site-icon").unwrap();
        std::fs::write(r"K:\hilal\research\site-icon\tod.png", &made).unwrap();
        println!("tod.tv: {} bytes raw, {} made", raw.len(), made.len());
    }
}

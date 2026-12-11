//! Theme catalog: browse the colour themes published on Open VSX (the open registry of VS Code extensions) and
//! download one. The page cannot reach the internet itself, so the search, the logos and the package all come
//! through here. Only open-vsx.org is ever contacted.

use futures_util::future::join_all;
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

const REGISTRY: &str = "https://open-vsx.org";
/// Largest package we download: theme packages are small, a few MB at most.
const MAX_PACKAGE: usize = 30 * 1024 * 1024;
/// Largest logo we inline into the page.
const MAX_ICON: usize = 256 * 1024;

#[derive(Serialize, Debug, PartialEq)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub description: String,
    pub downloads: u64,
    pub version: String,
    pub download: String,
    /// The logo as a data: URL, or empty
    pub icon: String,
}

#[derive(Serialize, Debug)]
pub struct CatalogPage {
    pub total: u64,
    pub entries: Vec<CatalogEntry>,
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("harness-app")
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())
}

/// Only files served by Open VSX itself, over https.
pub fn allowed_url(url: &str) -> bool {
    url.strip_prefix(REGISTRY).is_some_and(|rest| rest.starts_with('/'))
}

/// File icon themes and product icon themes share the "Themes" category but change no colours: leave them out.
fn icon_only(name: &str, display: &str) -> bool {
    let s = format!("{name} {display}").to_lowercase();
    s.contains("icon")
}

/// Trim one search result to what the catalog shows. None when it is not a colour theme or has no package.
pub fn entry_of(v: &Value) -> Option<CatalogEntry> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let (ns, name) = (s("namespace"), s("name"));
    let display = s("displayName");
    let download = v.pointer("/files/download").and_then(Value::as_str).unwrap_or("").to_string();
    if ns.is_empty() || name.is_empty() || !allowed_url(&download) || icon_only(&name, &display) {
        return None;
    }
    Some(CatalogEntry {
        id: format!("{ns}.{name}"),
        name: if display.is_empty() { name } else { display },
        publisher: ns,
        description: s("description"),
        downloads: v.get("downloadCount").and_then(Value::as_u64).unwrap_or(0),
        version: s("version"),
        download,
        icon: v.pointer("/files/icon").and_then(Value::as_str).unwrap_or("").to_string(),
    })
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The logo as a data: URL, or empty when it is missing, too large or not an image.
async fn icon_data(client: &reqwest::Client, url: &str) -> String {
    if !allowed_url(url) {
        return String::new();
    }
    let Ok(r) = client.get(url).timeout(Duration::from_secs(10)).send().await else { return String::new() };
    if !r.status().is_success() {
        return String::new();
    }
    let lower = url.to_lowercase();
    let mime = match r.headers().get("content-type").and_then(|h| h.to_str().ok()) {
        Some(t) if t.starts_with("image/") && !t.contains("svg") => t.split(';').next().unwrap_or(t).to_string(),
        _ if lower.ends_with(".png") => "image/png".into(),
        _ if lower.ends_with(".jpg") || lower.ends_with(".jpeg") => "image/jpeg".into(),
        _ => return String::new(),
    };
    match r.bytes().await {
        Ok(b) if b.len() <= MAX_ICON => format!("data:{mime};base64,{}", base64(&b)),
        _ => String::new(),
    }
}

/// One page of colour themes, most downloaded first. `query` filters by name or description.
#[tauri::command]
pub async fn theme_catalog(query: String, offset: u32) -> Result<CatalogPage, String> {
    let client = client()?;
    let r = client
        .get(format!("{REGISTRY}/api/-/search"))
        .query(&[
            ("category", "Themes"),
            ("size", "24"),
            ("sortBy", "downloadCount"),
            ("sortOrder", "desc"),
            ("query", query.trim()),
            ("offset", &offset.to_string()),
        ])
        .send()
        .await
        .map_err(|e| format!("Could not reach Open VSX: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("Open VSX answered {}", r.status()));
    }
    let v: Value = r.json().await.map_err(|e| e.to_string())?;
    let mut entries: Vec<CatalogEntry> = v.get("extensions").and_then(Value::as_array).map(|a| a.iter().filter_map(entry_of).collect()).unwrap_or_default();
    let icons = join_all(entries.iter().map(|e| icon_data(&client, &e.icon))).await;
    for (e, icon) in entries.iter_mut().zip(icons) {
        e.icon = icon;
    }
    Ok(CatalogPage { total: v.get("totalSize").and_then(Value::as_u64).unwrap_or(0), entries })
}

/// Download a theme package (.vsix) from Open VSX. The page reads the themes out of it.
#[tauri::command]
pub async fn theme_download(url: String) -> Result<tauri::ipc::Response, String> {
    if !allowed_url(&url) {
        return Err("Themes can only be downloaded from open-vsx.org.".into());
    }
    let r = client()?.get(&url).send().await.map_err(|e| format!("Download failed: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("Download failed: {}", r.status()));
    }
    if r.content_length().is_some_and(|n| n as usize > MAX_PACKAGE) {
        return Err("This package is too large to be a theme.".into());
    }
    let b = r.bytes().await.map_err(|e| format!("Download failed: {e}"))?;
    if b.len() > MAX_PACKAGE {
        return Err("This package is too large to be a theme.".into());
    }
    Ok(tauri::ipc::Response::new(b.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_open_vsx_urls_are_fetched() {
        assert!(allowed_url("https://open-vsx.org/api/a/b/1.0.0/file/a.b-1.0.0.vsix"));
        assert!(!allowed_url("https://open-vsx.org.evil.com/x.vsix"));
        assert!(!allowed_url("http://open-vsx.org/x.vsix"));
        assert!(!allowed_url("https://example.com/https://open-vsx.org/x"));
        assert!(!allowed_url(""));
    }

    #[test]
    fn trims_search_results_and_skips_icon_themes() {
        let dl = "https://open-vsx.org/api/dracula-theme/theme-dracula/2.0.0/file/x.vsix";
        let v = json!({ "namespace": "dracula-theme", "name": "theme-dracula", "displayName": "Dracula Theme",
            "description": "A dark theme", "downloadCount": 1234, "version": "2.0.0",
            "files": { "download": dl, "icon": "https://open-vsx.org/api/x/logo.png" } });
        let e = entry_of(&v).unwrap();
        assert_eq!((e.id.as_str(), e.name.as_str(), e.downloads), ("dracula-theme.theme-dracula", "Dracula Theme", 1234));
        assert_eq!(e.download, dl);
        let icons = json!({ "namespace": "PKief", "name": "material-icon-theme", "displayName": "Material Icon Theme", "files": { "download": dl } });
        assert_eq!(entry_of(&icons), None);
        let elsewhere = json!({ "namespace": "a", "name": "b", "files": { "download": "https://example.com/b.vsix" } });
        assert_eq!(entry_of(&elsewhere), None);
    }

    #[test]
    fn encodes_logos_as_base64() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }
}

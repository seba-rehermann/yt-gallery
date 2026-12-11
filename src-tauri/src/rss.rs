use std::io::ErrorKind;
use std::process::Command;
use std::sync::OnceLock;

use tokio::sync::Semaphore;

use quick_xml::events::Event;
use quick_xml::reader::Reader;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Video {
    pub id: String,
    pub title: String,
    pub thumbnail: String,
    pub published: String,
    /// Fecha de publicación en segundos desde 1970 (0 si no se pudo leer).
    #[serde(default)]
    pub published_ts: i64,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ChannelData {
    pub id: String,
    pub name: String,
    pub channel_url: String,
    pub favorite: bool,
    pub videos: Vec<Video>,
    /// Shorts recientes (van en su propia pestaña). Las cachés viejas no los traen.
    #[serde(default)]
    pub shorts: Vec<Video>,
}

fn rss_url(channel_id: &str) -> String {
    format!(
        "https://www.youtube.com/feeds/videos.xml?channel_id={}",
        channel_id
    )
}

fn thumbnail_url(video_id: &str) -> String {
    format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", video_id)
}

fn youtube_channel_page(channel_id: &str) -> String {
    format!("https://www.youtube.com/channel/{channel_id}")
}

fn extract_video_id(url: &str) -> Option<String> {
    if let Some(pos) = url.find("v=") {
        let id = &url[pos + 2..];
        let id = id.split('&').next().unwrap_or(id);
        return Some(id.to_string());
    }
    if let Some(pos) = url.find("/shorts/") {
        let id = &url[pos + 8..];
        let id = id.split('?').next().unwrap_or(id);
        return Some(id.to_string());
    }
    None
}

fn is_short(url: &str, title: &str) -> bool {
    url.contains("/shorts/")
        || title.to_lowercase().contains("#shorts")
        || title.to_lowercase().contains("short:")
}

fn parse_timestamp(iso: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(iso.trim())
        .map(|d| d.timestamp())
        .unwrap_or(0)
}

fn format_date(iso: &str) -> String {
    if iso.len() >= 10 {
        let parts: Vec<&str> = iso[..10].split('-').collect();
        if parts.len() == 3 {
            let months = [
                "Ene", "Feb", "Mar", "Abr", "May", "Jun", "Jul", "Ago", "Sep", "Oct", "Nov", "Dic",
            ];
            if let Ok(m) = parts[1].parse::<usize>() {
                if m >= 1 && m <= 12 {
                    return format!("{} {} {}", parts[2], months[m - 1], parts[0]);
                }
            }
        }
    }
    iso.to_string()
}

/// Máximo de shorts que se guardan por canal.
pub const SHORTS_PER_CHANNEL: usize = 5;

/// Devuelve (nombre del canal, videos, shorts). Videos y shorts salen del mismo RSS.
fn parse_rss(xml: &str, limit: usize) -> (String, Vec<Video>, Vec<Video>) {
    let (name, entries) = parse_feed(xml);
    let mut videos: Vec<Video> = Vec::new();
    let mut shorts: Vec<Video> = Vec::new();
    for (video, short) in entries {
        if short {
            if shorts.len() < SHORTS_PER_CHANNEL {
                shorts.push(video);
            }
        } else if videos.len() < limit {
            videos.push(video);
        }
    }
    (name, videos, shorts)
}

/// Título del feed y todas sus entradas, en el orden en que vienen (`true` = es un short).
fn parse_feed(xml: &str) -> (String, Vec<(Video, bool)>) {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut entries: Vec<(Video, bool)> = Vec::new();
    let mut channel_name = String::new();
    let mut in_entry = false;
    let mut current_title = String::new();
    let mut current_link = String::new();
    let mut current_published = String::new();
    let mut current_tag = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                match name.as_str() {
                    "entry" => {
                        in_entry = true;
                        current_title.clear();
                        current_link.clear();
                        current_published.clear();
                    }
                    _ => current_tag = name.clone(),
                }
                if name == "link" && in_entry {
                    if let Some(href) = alternate_href(e.attributes()) {
                        current_link = href;
                    }
                }
            }
            Ok(Event::Empty(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if name == "link" && in_entry {
                    if let Some(href) = alternate_href(e.attributes()) {
                        current_link = href;
                    }
                }
            }
            Ok(Event::Text(ref e)) => {
                let text = e.unescape().unwrap_or_default().to_string();
                if in_entry {
                    match current_tag.as_str() {
                        "title" => current_title = text,
                        "published" => current_published = text,
                        _ => {}
                    }
                } else if current_tag == "title" && channel_name.is_empty() {
                    channel_name = text;
                }
            }
            Ok(Event::End(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if name == "entry" && in_entry {
                    let short = is_short(&current_link, &current_title);
                    if let Some(video_id) = extract_video_id(&current_link) {
                        let video = Video {
                            id: video_id.clone(),
                            title: current_title.clone(),
                            thumbnail: thumbnail_url(&video_id),
                            published: format_date(&current_published),
                            published_ts: parse_timestamp(&current_published),
                        };
                        entries.push((video, short));
                    }
                    in_entry = false;
                    current_title.clear();
                    current_link.clear();
                    current_published.clear();
                    current_tag.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                eprintln!("XML parse error: {e}");
                break;
            }
            _ => {}
        }
    }

    (channel_name, entries)
}

fn alternate_href(attrs: quick_xml::events::attributes::Attributes<'_>) -> Option<String> {
    let mut href = String::new();
    let mut is_alternate = false;
    for attr in attrs.flatten() {
        let key = String::from_utf8_lossy(attr.key.as_ref()).to_string();
        let val = String::from_utf8_lossy(&attr.value).to_string();
        if key == "href" {
            href = val.clone();
        }
        if key == "rel" && val == "alternate" {
            is_alternate = true;
        }
    }
    if is_alternate && !href.is_empty() {
        Some(href)
    } else {
        None
    }
}

pub fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0")
        .timeout(std::time::Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::limited(8))
        .build()
        .map_err(|e| format!("No se pudo crear el cliente HTTP: {e}"))
}

/// Carpeta extra con programas empaquetados con la app (mpv en Windows).
static EXTRA_PATH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

pub fn set_extra_path(dir: std::path::PathBuf) {
    let _ = EXTRA_PATH.set(dir);
}

/// mpv: el que viene con la app si existe (Windows); si no, el del sistema.
pub fn mpv_program() -> std::path::PathBuf {
    let name = if cfg!(windows) { "mpv.exe" } else { "mpv" };
    if let Some(dir) = EXTRA_PATH.get() {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    std::path::PathBuf::from("mpv")
}

/// PATH del proceso hijo: nuestra carpeta de yt-dlp primero (`~/.local/bin` en Linux),
/// después la de mpv empaquetado, y por último el PATH normal.
pub fn child_path() -> std::ffi::OsString {
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(dir) = crate::ytdlp::user_bin_dir() {
        dirs.push(dir);
    }
    if let Some(dir) = EXTRA_PATH.get() {
        dirs.push(dir.clone());
    }
    let current = std::env::var_os("PATH").unwrap_or_default();
    for entry in std::env::split_paths(&current) {
        if !entry.as_os_str().is_empty() && !dirs.contains(&entry) {
            dirs.push(entry);
        }
    }
    std::env::join_paths(dirs).unwrap_or(current)
}

fn ytdlp_program() -> std::path::PathBuf {
    match crate::ytdlp::user_bin_path() {
        Some(path) if path.is_file() => path,
        _ => std::path::PathBuf::from("yt-dlp"),
    }
}

pub fn is_channel_id(id: &str) -> bool {
    id.starts_with("UC")
        && (22..=64).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn take_channel_id(s: &str) -> Option<String> {
    if !s.starts_with("UC") {
        return None;
    }
    let id: String = s
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if is_channel_id(&id) {
        Some(id)
    } else {
        None
    }
}

fn channel_id_from_channel_url(input: &str) -> Option<String> {
    let marker = "/channel/";
    let pos = input.find(marker)?;
    let rest = &input[pos + marker.len()..];
    let token = rest.split(['/', '?', '&', '#']).next().unwrap_or(rest);
    if is_channel_id(token) {
        Some(token.to_string())
    } else {
        None
    }
}

fn youtube_url_for(input: &str) -> String {
    if input.starts_with("http://") || input.starts_with("https://") {
        return input.to_string();
    }
    if input.starts_with("www.youtube.com")
        || input.starts_with("youtube.com")
        || input.starts_with("m.youtube.com")
        || input.starts_with("youtu.be")
    {
        return format!("https://{input}");
    }
    let handle = input.trim_start_matches('@');
    let handle = handle.split(['/', '?', '#']).next().unwrap_or(handle);
    format!("https://www.youtube.com/@{handle}")
}

fn attr_value(window: &str, attr: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let key = format!("{attr}={quote}");
        if let Some(pos) = window.find(&key) {
            let rest = &window[pos + key.len()..];
            if let Some(end) = rest.find(quote) {
                return Some(rest[..end].to_string());
            }
        }
    }
    None
}

fn canonical_channel_id(html: &str) -> Option<String> {
    let mut search_from = 0;
    let bytes = html.as_bytes();
    while search_from < html.len() {
        let rel = html[search_from..]
            .find("rel=\"canonical\"")
            .or_else(|| html[search_from..].find("rel='canonical'"))?;
        let abs = search_from + rel;
        let start = abs.saturating_sub(400);
        let end = (abs + 400).min(html.len());
        // Stay on char boundaries.
        let start = floor_char_boundary(bytes, start);
        let end = floor_char_boundary(bytes, end);
        if let Some(href) = attr_value(&html[start..end], "href") {
            if let Some(id) = channel_id_from_channel_url(&href) {
                return Some(id);
            }
        }
        search_from = abs + 12;
    }
    None
}

fn floor_char_boundary(bytes: &[u8], mut index: usize) -> usize {
    if index >= bytes.len() {
        return bytes.len();
    }
    while index > 0 && (bytes[index] & 0b1100_0000) == 0b1000_0000 {
        index -= 1;
    }
    index
}

fn json_channel_id(html: &str) -> Option<String> {
    for marker in [
        "\"externalId\":\"",
        "\\\"externalId\\\":\\\"",
        "\"channelId\":\"",
        "\\\"channelId\\\":\\\"",
    ] {
        let mut from = 0;
        while let Some(pos) = html[from..].find(marker) {
            let abs = from + pos + marker.len();
            if let Some(id) = take_channel_id(&html[abs..]) {
                return Some(id);
            }
            from = abs;
        }
    }
    None
}

fn decode_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        if let Some(end) = rest.find(';') {
            let entity = &rest[1..end];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                "nbsp" => Some(' '),
                _ if entity.starts_with('#') => {
                    let num = if let Some(hex) = entity
                        .strip_prefix("#x")
                        .or_else(|| entity.strip_prefix("#X"))
                    {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        entity[1..].parse::<u32>().ok()
                    };
                    num.and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &rest[end + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

fn clean_channel_name(raw: &str) -> String {
    let decoded = decode_entities(raw);
    let trimmed = decoded.trim();
    trimmed
        .strip_suffix(" - YouTube")
        .unwrap_or(trimmed)
        .trim()
        .to_string()
}

fn meta_content(html: &str, property: &str) -> Option<String> {
    let markers = [
        format!("property=\"{property}\""),
        format!("property='{property}'"),
        format!("name=\"{property}\""),
    ];
    for marker in &markers {
        if let Some(pos) = html.find(marker) {
            let start = pos.saturating_sub(200);
            let end = (pos + marker.len() + 400).min(html.len());
            let start = floor_char_boundary(html.as_bytes(), start);
            let end = floor_char_boundary(html.as_bytes(), end);
            if let Some(content) = attr_value(&html[start..end], "content") {
                let name = clean_channel_name(&content);
                if !name.is_empty() {
                    return Some(name);
                }
            }
        }
    }
    None
}

fn title_tag(html: &str) -> Option<String> {
    let start = html.find("<title>")?;
    let rest = &html[start + 7..];
    let end = rest.find("</title>")?;
    let name = clean_channel_name(&rest[..end]);
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

pub fn channel_id_from_html(html: &str) -> Option<String> {
    canonical_channel_id(html).or_else(|| json_channel_id(html))
}

pub fn channel_name_from_html(html: &str) -> String {
    meta_content(html, "og:title")
        .or_else(|| title_tag(html))
        .unwrap_or_default()
}

async fn channel_title_from_rss(channel_id: &str) -> String {
    let client = match http_client() {
        Ok(client) => client,
        Err(_) => return String::new(),
    };
    let Ok(resp) = client.get(rss_url(channel_id)).send().await else {
        return String::new();
    };
    if !resp.status().is_success() {
        return String::new();
    }
    let Ok(xml) = resp.text().await else {
        return String::new();
    };
    parse_rss(&xml, 1).0
}

async fn resolve_via_page(url: &str) -> Result<(String, String), String> {
    let client = http_client()?;
    let resp = client
        .get(url)
        .header("Accept-Language", "en")
        .send()
        .await
        .map_err(|e| format!("No se pudo abrir la página del canal: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "YouTube respondió {} al pedir el canal",
            resp.status()
        ));
    }
    let html = resp
        .text()
        .await
        .map_err(|e| format!("No se pudo leer la página del canal: {e}"))?;
    let id = channel_id_from_html(&html)
        .ok_or_else(|| "La página no trae link rel=canonical ni channelId".to_string())?;
    Ok((id, channel_name_from_html(&html)))
}

fn resolve_via_ytdlp_blocking(url: &str) -> Result<(String, String), String> {
    let program = ytdlp_program();
    let mut command = Command::new(&program);
    command
        .args([
            "--no-warnings",
            "--skip-download",
            "--print",
            "channel_id",
            "--print",
            "channel",
            "--playlist-items",
            "1",
            url,
        ])
        .env("PATH", child_path());
    crate::no_window(&mut command);
    let output = command
        .output()
        .map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                "No se encontró yt-dlp. Abrí ⚙ y tocá Actualizar yt-dlp.".to_string()
            } else {
                format!("No se pudo ejecutar yt-dlp: {e}")
            }
        })?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let err = err.trim();
        if err.is_empty() {
            return Err("yt-dlp no pudo resolver el canal".into());
        }
        return Err(format!("yt-dlp no pudo resolver el canal: {err}"));
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let id = lines.next().unwrap_or("").to_string();
    let name = lines.next().unwrap_or("").trim().to_string();
    let name = if name.eq_ignore_ascii_case("NA") {
        String::new()
    } else {
        name
    };
    if !is_channel_id(&id) {
        return Err(format!("yt-dlp no devolvió un channel ID válido ({id})"));
    }
    Ok((id, name))
}

async fn resolve_via_ytdlp(url: &str) -> Result<(String, String), String> {
    let url = url.to_string();
    tokio::task::spawn_blocking(move || resolve_via_ytdlp_blocking(&url))
        .await
        .map_err(|e| format!("yt-dlp interrumpido: {e}"))?
}

const HANDLE_PAGE_CONCURRENCY: usize = 5;

fn handle_page_limit() -> &'static Semaphore {
    static LIMIT: OnceLock<Semaphore> = OnceLock::new();
    LIMIT.get_or_init(|| Semaphore::new(HANDLE_PAGE_CONCURRENCY))
}

/// Handle de importación: sin @, sin espacios ni caracteres que cambien la URL.
pub fn normalize_handle(input: &str) -> Result<String, String> {
    let handle = input.trim().trim_start_matches('@').trim();
    if handle.is_empty() {
        return Err("El handle está vacío.".into());
    }
    if handle.len() > 80 {
        return Err("El handle es demasiado largo.".into());
    }
    if handle == "." || handle == ".." {
        return Err(format!("Handle inválido: {handle}"));
    }
    if handle.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(
                c,
                '/' | '\\' | '?' | '#' | '@' | '&' | '%' | '"' | '\'' | '<' | '>' | ','
            )
    }) {
        return Err(format!("Handle inválido: {handle}"));
    }
    Ok(handle.to_string())
}

/// Resuelve un handle bajando `https://www.youtube.com/@handle` y leyendo
/// el canonical o el channelId. Como máximo hay 5 de estas páginas a la vez.
pub async fn resolve_handle_id(handle: &str) -> Result<String, String> {
    let handle = normalize_handle(handle)?;
    let permit = handle_page_limit()
        .acquire()
        .await
        .map_err(|_| "No se pudo limitar la concurrencia.".to_string())?;
    let url = youtube_url_for(&handle);
    let resolved = resolve_via_page(&url).await;
    drop(permit);
    let (id, _) = resolved?;
    if !is_channel_id(&id) {
        return Err(format!(
            "La página de @{handle} no devolvió un channel ID válido."
        ));
    }
    Ok(id)
}

/// Resuelve un canal desde una URL `/channel/UC…`, un ID `UC…` o un handle `@canal`.
/// El handle se lee de la página (canonical o channelId) y, si eso falla, de yt-dlp.
pub async fn resolve_channel_id(input: &str) -> Result<(String, String), String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Ingresá un handle, una URL o un ID de canal.".into());
    }

    if let Some(id) = channel_id_from_channel_url(input).or_else(|| {
        if is_channel_id(input) {
            Some(input.to_string())
        } else {
            None
        }
    }) {
        let name = channel_title_from_rss(&id).await;
        return Ok((id, name));
    }

    let url = youtube_url_for(input);
    match resolve_via_page(&url).await {
        Ok((id, name)) => {
            let name = if name.is_empty() {
                channel_title_from_rss(&id).await
            } else {
                name
            };
            Ok((id, name))
        }
        Err(page_err) => match resolve_via_ytdlp(&url).await {
            Ok((id, name)) => {
                let name = if name.is_empty() {
                    channel_title_from_rss(&id).await
                } else {
                    name
                };
                Ok((id, name))
            }
            Err(yt_err) => Err(format!("{page_err}. {yt_err}")),
        },
    }
}

pub async fn fetch_channel(
    channel_id: &str,
    channel_name_hint: &str,
    favorite: bool,
    limit: usize,
) -> Result<ChannelData, String> {
    let client = http_client()?;
    let resp = client
        .get(rss_url(channel_id))
        .send()
        .await
        .map_err(|e| format!("HTTP error for {channel_id}: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!(
            "YouTube respondió {} para el canal {channel_id}",
            resp.status()
        ));
    }

    let xml = resp
        .text()
        .await
        .map_err(|e| format!("Read error for {channel_id}: {e}"))?;

    let (parsed_name, videos, shorts) = parse_rss(&xml, limit);
    let name = if parsed_name.is_empty() {
        channel_name_hint.to_string()
    } else {
        parsed_name
    };

    Ok(ChannelData {
        id: channel_id.to_string(),
        name,
        channel_url: youtube_channel_page(channel_id),
        favorite,
        videos,
        shorts,
    })
}

/// Lista de reproducción: sus primeros videos, en el orden de la lista (el feed trae hasta 15).
/// Los shorts se quedan en su lugar, no van aparte como en los canales.
pub async fn fetch_playlist(
    playlist_id: &str,
    name_hint: &str,
    limit: usize,
) -> Result<ChannelData, String> {
    let client = http_client()?;
    let url = format!("https://www.youtube.com/feeds/videos.xml?playlist_id={playlist_id}");
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("No se pudo consultar la lista {playlist_id}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "YouTube respondió {} para la lista {playlist_id}. ¿Es pública?",
            resp.status()
        ));
    }
    let xml = resp
        .text()
        .await
        .map_err(|e| format!("Read error for {playlist_id}: {e}"))?;

    let (parsed_name, entries) = parse_feed(&xml);
    let all: Vec<Video> = entries.into_iter().map(|(v, _)| v).take(limit).collect();

    Ok(ChannelData {
        id: playlist_id.to_string(),
        name: if parsed_name.is_empty() {
            name_hint.to_string()
        } else {
            parsed_name
        },
        channel_url: format!("https://www.youtube.com/playlist?list={playlist_id}"),
        favorite: false,
        videos: all,
        shorts: vec![],
    })
}

/// Título de un video, pedido a YouTube por oEmbed (no hace falta cuenta ni API key).
pub async fn video_title(video_id: &str) -> Result<String, String> {
    let client = http_client()?;
    let url = format!(
        "https://www.youtube.com/oembed?url=https://www.youtube.com/watch?v={video_id}&format=json"
    );
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("No se pudo consultar el video {video_id}: {e}"))?;
    // 401: el video existe pero no permite embeberse. Se guarda igual, sin título.
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Ok(format!("Video {video_id}"));
    }
    if !resp.status().is_success() {
        return Err(format!(
            "No se pudo leer el video {video_id} ({}). ¿Existe y es público?",
            resp.status()
        ));
    }
    let text = resp
        .text()
        .await
        .map_err(|e| format!("Read error for {video_id}: {e}"))?;
    let json: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("Respuesta inesperada: {e}"))?;
    Ok(json["title"].as_str().unwrap_or(video_id).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feed_keeps_order_and_every_short() {
        let entry = |id: &str, path: &str| {
            format!(
                "<entry><title>{id}</title><link rel=\"alternate\" href=\"https://www.youtube.com/{path}{id}\"/></entry>"
            )
        };
        let mut xml = String::from("<feed><title>Lista</title>");
        for i in 0..7 {
            xml += &entry(&format!("short{i:06}"), "shorts/");
        }
        xml += &entry("video000000", "watch?v=");
        xml += "</feed>";
        let (name, entries) = parse_feed(&xml);
        assert_eq!(name, "Lista");
        assert_eq!(entries.len(), 8);
        assert_eq!(entries[0].0.id, "short000000");
        assert_eq!(entries[7].0.id, "video000000");
    }

    #[test]
    fn splits_shorts_from_videos_and_caps_them() {
        let mut xml = String::from(
            r#"<feed><title>Canal</title>"#,
        );
        let entry = |id: &str, kind: &str, title: &str| {
            format!(
                r#"<entry><title>{title}</title><link rel="alternate" href="https://www.youtube.com/{kind}{id}"/><published>2024-05-01T12:00:00+00:00</published></entry>"#
            )
        };
        xml.push_str(&entry("aaaaaaaaaaa", "watch?v=", "Video uno"));
        for i in 0..7 {
            xml.push_str(&entry(&format!("sssssssss{i:02}"), "shorts/", &format!("Short {i}")));
        }
        xml.push_str(&entry("bbbbbbbbbbb", "watch?v=", "Video dos"));
        xml.push_str(&entry("ccccccccccc", "watch?v=", "Otro con #shorts"));
        xml.push_str("</feed>");

        let (name, videos, shorts) = parse_rss(&xml, 10);
        assert_eq!(name, "Canal");
        assert_eq!(videos.len(), 2, "{videos:?}");
        assert_eq!(videos[1].id, "bbbbbbbbbbb");
        assert_eq!(shorts.len(), SHORTS_PER_CHANNEL);
        assert_eq!(shorts[0].id, "sssssssss00");
        assert_eq!(shorts[SHORTS_PER_CHANNEL - 1].id, format!("sssssssss{:02}", SHORTS_PER_CHANNEL - 1));
        assert!(shorts.iter().all(|v| v.published_ts == 1714564800));

        let (_, limited, _) = parse_rss(&xml, 1);
        assert_eq!(limited.len(), 1);
    }

    #[test]
    fn parses_publication_timestamp() {
        assert_eq!(parse_timestamp("1970-01-01T00:01:00+00:00"), 60);
        assert_eq!(parse_timestamp("2024-05-01T12:00:00+00:00"), 1714564800);
        assert_eq!(parse_timestamp("basura"), 0);
    }

    #[test]
    fn reads_canonical_and_channel_id() {
        let html = r#"
            <html><head>
            <title>Ejemplo - YouTube</title>
            <link rel="canonical" href="https://www.youtube.com/channel/UCBR8-60-B28hp2BmDPdntcQ">
            <meta property="og:title" content="Ejemplo &amp; Co">
            </head></html>
        "#;
        assert_eq!(
            channel_id_from_html(html).as_deref(),
            Some("UCBR8-60-B28hp2BmDPdntcQ")
        );
        assert_eq!(channel_name_from_html(html), "Ejemplo & Co");
    }

    #[test]
    fn reads_json_channel_id_when_there_is_no_canonical() {
        let html = r#"{"channelId":"UCabcdefghijklmnopqrstuv"}"#;
        assert_eq!(
            channel_id_from_html(html).as_deref(),
            Some("UCabcdefghijklmnopqrstuv")
        );
    }

    #[tokio::test]
    async fn resolves_handle_page_or_ytdlp() {
        let (id, name) = resolve_channel_id("@YouTube").await.expect("handle");
        assert_eq!(id, "UCBR8-60-B28hp2BmDPdntcQ");
        assert!(
            !name.is_empty(),
            "el canal oficial debería traer nombre, llegó {name:?}"
        );

        let (id_from_url, _) =
            resolve_channel_id("https://www.youtube.com/channel/UCBR8-60-B28hp2BmDPdntcQ")
                .await
                .expect("url /channel/");
        assert_eq!(id_from_url, "UCBR8-60-B28hp2BmDPdntcQ");

        let (id_bare, _) = resolve_channel_id("UCBR8-60-B28hp2BmDPdntcQ")
            .await
            .expect("id pelado");
        assert_eq!(id_bare, "UCBR8-60-B28hp2BmDPdntcQ");
    }

    #[test]
    fn normalizes_import_handles() {
        assert_eq!(normalize_handle("  @Noticiero  ").unwrap(), "Noticiero");
        assert_eq!(
            normalize_handle("noticieropijoprogre").unwrap(),
            "noticieropijoprogre"
        );
        assert!(normalize_handle("").is_err());
        assert!(normalize_handle("@").is_err());
        assert!(normalize_handle("foo/bar").is_err());
        assert!(normalize_handle("foo bar").is_err());
    }

    #[test]
    fn accepts_channel_url_and_bare_id() {
        assert_eq!(
            channel_id_from_channel_url(
                "https://www.youtube.com/channel/UCBR8-60-B28hp2BmDPdntcQ/videos"
            )
            .as_deref(),
            Some("UCBR8-60-B28hp2BmDPdntcQ")
        );
        assert!(is_channel_id("UCBR8-60-B28hp2BmDPdntcQ"));
        assert!(!is_channel_id("dQw4w9WgXcQ"));
    }
}

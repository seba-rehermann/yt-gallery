//! Duración y estado "en vivo" de cada video, leídos de la página de reproducción.
//! El RSS de YouTube no trae esos datos. Se guardan en `meta.json` para no repetir pedidos.
//! Los videos en vivo o programados no se guardan: su estado cambia.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use crate::rss::http_client;

const FETCH_CONCURRENCY: usize = 4;
const MAX_CACHE_ENTRIES: usize = 5000;

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct VideoMeta {
    pub duration: u32,
    pub live: bool,
    pub upcoming: bool,
}

fn number_after(haystack: &str, key: &str) -> Option<u32> {
    let start = haystack.find(key)? + key.len();
    let digits: String = haystack[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

/// Lee duración y estado de la página `watch?v=…`.
/// Devuelve `None` si no parece una página de video (por ejemplo, una de consentimiento).
pub fn parse_watch_page(html: &str) -> Option<VideoMeta> {
    let start = html.find("\"videoDetails\"")?;
    // Solo el bloque de videoDetails: evita confundirse con videos relacionados.
    let segment: String = html[start..].chars().take(8000).collect();
    Some(VideoMeta {
        duration: number_after(&segment, "\"lengthSeconds\":\"").unwrap_or(0),
        live: segment.contains("\"isLive\":true"),
        upcoming: segment.contains("\"isUpcoming\":true"),
    })
}

/// Un directo (o estreno programado) encontrado en la página `/live` de un canal.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiveFound {
    pub channel_id: String,
    pub video_id: String,
    pub title: String,
    pub live: bool,
    pub upcoming: bool,
}

/// Texto JSON (con escapes) que sigue a `key`, ya decodificado.
fn json_string_after(haystack: &str, key: &str) -> Option<String> {
    let start = haystack.find(key)? + key.len();
    let mut raw = String::new();
    let mut escaped = false;
    for c in haystack[start..].chars() {
        if escaped {
            raw.push('\\');
            raw.push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            return serde_json::from_str::<String>(&format!("\"{raw}\"")).ok();
        } else {
            raw.push(c);
        }
    }
    None
}

/// Lee la página `/channel/ID/live`: si el canal transmite (o tiene un estreno), devuelve el video.
pub fn parse_live_page(html: &str) -> Option<(String, String, VideoMeta)> {
    let meta = parse_watch_page(html)?;
    if !meta.live && !meta.upcoming {
        return None;
    }
    let start = html.find("\"videoDetails\"")?;
    let segment: String = html[start..].chars().take(8000).collect();
    let video_id = json_string_after(&segment, "\"videoId\":\"")?;
    if !crate::is_valid_video_id(&video_id) {
        return None;
    }
    let title = json_string_after(&segment, "\"title\":\"").unwrap_or_default();
    Some((video_id, title, meta))
}

/// Pregunta a cada canal si está transmitiendo ahora. Solo devuelve los que sí.
pub async fn scan_live(channel_ids: Vec<String>) -> Vec<LiveFound> {
    let Ok(client) = http_client() else {
        return vec![];
    };
    let semaphore = Arc::new(Semaphore::new(FETCH_CONCURRENCY));
    let mut tasks = Vec::new();
    for channel_id in channel_ids {
        if !crate::rss::is_channel_id(&channel_id) {
            continue;
        }
        let Ok(permit) = semaphore.clone().acquire_owned().await else {
            break;
        };
        let client = client.clone();
        tasks.push(tokio::spawn(async move {
            let _permit = permit;
            let resp = client
                .get(format!("https://www.youtube.com/channel/{channel_id}/live"))
                .header("Cookie", "CONSENT=YES+1; SOCS=CAI")
                .header("Accept-Language", "es")
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let html = resp.text().await.ok()?;
            let (video_id, title, meta) = parse_live_page(&html)?;
            Some(LiveFound {
                channel_id,
                video_id,
                title,
                live: meta.live,
                upcoming: meta.upcoming,
            })
        }));
    }
    let mut found = Vec::new();
    for task in tasks {
        if let Ok(Some(item)) = task.await {
            found.push(item);
        }
    }
    found
}

async fn fetch_one(client: &reqwest::Client, id: &str) -> Option<VideoMeta> {
    let resp = client
        .get(format!("https://www.youtube.com/watch?v={id}"))
        .header("Cookie", "CONSENT=YES+1; SOCS=CAI")
        .header("Accept-Language", "es")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let html = resp.text().await.ok()?;
    parse_watch_page(&html)
}

fn read_cache(path: &PathBuf) -> HashMap<String, VideoMeta> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_cache(path: &PathBuf, cache: &HashMap<String, VideoMeta>) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(cache) {
        let _ = std::fs::write(path, text);
    }
}

/// Metadatos de los ids pedidos. Los que no están en disco se piden a YouTube.
/// Los que fallan simplemente no aparecen en el resultado.
pub async fn get_meta(data_dir: PathBuf, ids: Vec<String>) -> HashMap<String, VideoMeta> {
    let path = data_dir.join("meta.json");
    let mut cache = read_cache(&path);

    let mut result: HashMap<String, VideoMeta> = HashMap::new();
    let mut missing: Vec<String> = Vec::new();
    for id in ids {
        if !crate::is_valid_video_id(&id) {
            continue;
        }
        if let Some(meta) = cache.get(&id) {
            result.insert(id, meta.clone());
        } else if !missing.contains(&id) {
            missing.push(id);
        }
    }

    if !missing.is_empty() {
        if let Ok(client) = http_client() {
            let semaphore = Arc::new(Semaphore::new(FETCH_CONCURRENCY));
            let mut tasks = Vec::with_capacity(missing.len());
            for id in missing {
                let Ok(permit) = semaphore.clone().acquire_owned().await else {
                    break;
                };
                let client = client.clone();
                tasks.push(tokio::spawn(async move {
                    let _permit = permit;
                    let meta = fetch_one(&client, &id).await;
                    (id, meta)
                }));
            }

            let mut changed = false;
            for task in tasks {
                if let Ok((id, Some(meta))) = task.await {
                    if !meta.live && !meta.upcoming {
                        if cache.len() >= MAX_CACHE_ENTRIES {
                            cache.clear();
                        }
                        cache.insert(id.clone(), meta.clone());
                        changed = true;
                    }
                    result.insert(id, meta);
                }
            }
            if changed {
                write_cache(&path, &cache);
            }
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_duration_from_watch_page() {
        let html = r#"<script>var x={"videoDetails":{"videoId":"abc","title":"T","lengthSeconds":"754","isLiveContent":false}}</script>"#;
        let meta = parse_watch_page(html).unwrap();
        assert_eq!(meta.duration, 754);
        assert!(!meta.live);
        assert!(!meta.upcoming);
    }

    #[test]
    fn detects_live_and_upcoming() {
        let live = r#"{"videoDetails":{"lengthSeconds":"0","isLive":true,"isLiveContent":true}}"#;
        let meta = parse_watch_page(live).unwrap();
        assert!(meta.live);
        assert_eq!(meta.duration, 0);

        let soon = r#"{"videoDetails":{"lengthSeconds":"0","isUpcoming":true}}"#;
        assert!(parse_watch_page(soon).unwrap().upcoming);
    }

    #[test]
    fn ignores_flags_outside_video_details_block() {
        let filler = "x".repeat(9000);
        let html = format!(
            r#"{{"videoDetails":{{"lengthSeconds":"60"}}}}{filler}{{"isLive":true}}"#
        );
        let meta = parse_watch_page(&html).unwrap();
        assert!(!meta.live);
        assert_eq!(meta.duration, 60);
    }

    #[test]
    fn reads_live_video_from_live_page() {
        let html = r#"<html>{"videoDetails":{"videoId":"abcDEF12345","title":"Noticiero \"en vivo\" hoy","lengthSeconds":"0","isLive":true}}</html>"#;
        let (id, title, meta) = parse_live_page(html).unwrap();
        assert_eq!(id, "abcDEF12345");
        assert_eq!(title, "Noticiero \"en vivo\" hoy");
        assert!(meta.live);
    }

    #[test]
    fn live_page_of_a_normal_video_is_not_a_live() {
        let html = r#"{"videoDetails":{"videoId":"abcDEF12345","title":"Un video viejo","lengthSeconds":"600","isLiveContent":true}}"#;
        assert!(parse_live_page(html).is_none());
        assert!(parse_live_page("<html>canal sin directo</html>").is_none());
    }

    #[test]
    fn live_page_rejects_bad_video_id() {
        let html = r#"{"videoDetails":{"videoId":"mal id!","title":"x","isLive":true}}"#;
        assert!(parse_live_page(html).is_none());
    }

    #[test]
    fn rejects_pages_that_are_not_videos() {
        assert!(parse_watch_page("<html>consent.youtube.com</html>").is_none());
    }
}

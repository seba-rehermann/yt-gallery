//! Búsqueda de canales con yt-dlp: sin cuenta ni clave de API.

use std::path::PathBuf;
use std::process::Command;

use serde::Serialize;
use serde_json::Value;

const MAX_RESULTS: &str = "15";
/// Filtro de YouTube "solo canales".
const ONLY_CHANNELS: &str = "EgIQAg==";

#[derive(Debug, Clone, Serialize)]
pub struct ChannelHit {
    pub id: String,
    pub name: String,
    pub handle: String,
    pub followers: Option<u64>,
    pub thumbnail: String,
    pub description: String,
}

fn parse_results(json: &[u8]) -> Result<Vec<ChannelHit>, String> {
    let root: Value = serde_json::from_slice(json)
        .map_err(|e| format!("No se entendió la respuesta de yt-dlp: {e}"))?;
    let entries = root["entries"].as_array().cloned().unwrap_or_default();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    Ok(entries
        .iter()
        .filter_map(|e| {
            let id = text(&e["channel_id"]);
            let name = text(&e["channel"]);
            if !id.starts_with("UC") || name.is_empty() {
                return None;
            }
            // La última miniatura es la más grande; a veces viene sin "https:".
            let mut thumbnail = e["thumbnails"]
                .as_array()
                .and_then(|t| t.last())
                .map(|t| text(&t["url"]))
                .unwrap_or_default();
            if thumbnail.starts_with("//") {
                thumbnail.insert_str(0, "https:");
            }
            Some(ChannelHit {
                id,
                name,
                handle: text(&e["uploader_id"]),
                followers: e["channel_follower_count"].as_u64(),
                thumbnail,
                description: text(&e["description"]),
            })
        })
        .collect())
}

fn run(query: &str) -> Result<Vec<ChannelHit>, String> {
    let url = reqwest::Url::parse_with_params(
        "https://www.youtube.com/results",
        &[("search_query", query), ("sp", ONLY_CHANNELS)],
    )
    .map_err(|e| e.to_string())?;
    let program = crate::ytdlp::user_bin_path()
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("yt-dlp"));
    let mut command = Command::new(program);
    command
        .args(["--flat-playlist", "-J", "--socket-timeout", "20"])
        .args(["--playlist-end", MAX_RESULTS, "--", url.as_str()])
        .env("PATH", crate::rss::child_path());
    crate::no_window(&mut command);
    let out = command
        .output()
        .map_err(|e| format!("No se pudo ejecutar yt-dlp: {e}"))?;
    if !out.status.success() {
        return Err("La búsqueda falló. Probá actualizar yt-dlp en ⚙.".into());
    }
    parse_results(&out.stdout)
}

/// Canales que coinciden con el texto buscado.
pub async fn channels(query: String) -> Result<Vec<ChannelHit>, String> {
    let query = query.trim().to_string();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    tokio::task::spawn_blocking(move || run(&query))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lee_los_canales_y_descarta_lo_demas() {
        let json = br#"{"entries":[
            {"channel_id":"UCabc","channel":"Canal","uploader_id":"@canal",
             "channel_follower_count":1200,"description":null,
             "thumbnails":[{"url":"//a/chica"},{"url":"//a/grande"}]},
            {"id":"video-suelto","title":"No es un canal"}
        ]}"#;
        let hits = parse_results(json).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].thumbnail, "https://a/grande");
        assert_eq!(hits[0].followers, Some(1200));
        assert_eq!(hits[0].description, "");
        assert!(parse_results(b"no es json").is_err());
    }
}

mod meta;
mod rss;
mod search;
mod ytdlp;

use std::collections::HashMap;
use std::io::ErrorKind;
use std::process::{Command, Stdio};
use std::sync::Arc;

use tokio::sync::Semaphore;

use rss::{fetch_channel, resolve_channel_id, ChannelData};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};
use tauri_plugin_opener::OpenerExt;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ChannelConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub favorite: bool,
    /// Tema para agrupar canales ("" = sin tema).
    #[serde(default)]
    pub group: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub channels: Vec<ChannelConfig>,
    pub videos_per_channel: usize,
    /// Altura máxima al reproducir ("" = la mejor disponible).
    pub quality: String,
    /// Idioma de subtítulos ("" = sin subtítulos).
    pub subtitles: String,
    /// Cada cuántos minutos actualizar solo (0 = nunca).
    pub auto_refresh_minutes: u32,
    /// Avisar con una notificación cuando un favorito sube un video.
    pub notifications: bool,
    /// Última vez que se abrió la app (segundos desde 1970). Sirve para marcar lo nuevo.
    pub last_visit: i64,
    /// Favoritos sueltos: videos y listas de reproducción pegados a mano.
    #[serde(default)]
    pub favorites: Vec<FavoriteItem>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            channels: vec![],
            videos_per_channel: 5,
            quality: String::new(),
            subtitles: String::new(),
            auto_refresh_minutes: 0,
            notifications: false,
            last_visit: 0,
            favorites: vec![],
        }
    }
}

/// Un video o una lista de reproducción guardados en la pestaña Favoritos.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct FavoriteItem {
    /// "video" o "playlist".
    pub kind: String,
    pub id: String,
    /// Título del video, o nombre de la lista.
    pub name: String,
    /// El video es un short (se abre en ventana vertical).
    #[serde(default)]
    pub short: bool,
}

/// En Windows, evita que aparezca una ventana de consola al lanzar un programa.
pub fn no_window(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

/// Un video id de YouTube: exactamente 11 caracteres de `[A-Za-z0-9_-]`.
pub fn is_valid_video_id(id: &str) -> bool {
    id.len() == 11
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Un id de lista de reproducción (PL…, UU…, OL…, etc.): entre 13 y 64 caracteres.
pub fn is_playlist_id(id: &str) -> bool {
    (13..=64).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Los caracteres de un id que empieza en `s`.
fn take_id(s: &str) -> String {
    s.chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

/// Valor de un parámetro de URL (`?key=` o `&key=`).
fn query_value(input: &str, key: &str) -> Option<String> {
    ['?', '&'].into_iter().find_map(|sep| {
        let needle = format!("{sep}{key}=");
        input
            .find(&needle)
            .map(|pos| take_id(&input[pos + needle.len()..]))
    })
}

/// Id que sigue a un segmento de ruta, como `youtu.be/` o `/shorts/`.
fn after_segment(input: &str, segment: &str) -> Option<String> {
    input
        .find(segment)
        .map(|pos| take_id(&input[pos + segment.len()..]))
}

/// Decide si lo pegado es un video o una lista de reproducción, y devuelve su id.
/// Acepta URLs de watch, youtu.be, shorts, live, embed y listas (`?list=`), o el ID solo.
/// Si la URL trae video y lista a la vez (`watch?v=…&list=…`), gana el video.
pub fn parse_favorite_input(input: &str) -> Result<(&'static str, String), String> {
    let input = input.trim();
    let video = query_value(input, "v")
        .or_else(|| after_segment(input, "youtu.be/"))
        .or_else(|| after_segment(input, "/shorts/"))
        .or_else(|| after_segment(input, "/live/"))
        .or_else(|| after_segment(input, "/embed/"))
        .or_else(|| Some(input.to_string()));
    if let Some(id) = video.filter(|id| is_valid_video_id(id)) {
        return Ok(("video", id));
    }
    if let Some(id) = query_value(input, "list").filter(|id| is_playlist_id(id)) {
        return Ok(("playlist", id));
    }
    if is_playlist_id(input) {
        return Ok(("playlist", input.to_string()));
    }
    Err("No reconocí un video ni una lista. Pegá la URL del video o de la lista (…?list=…), o su ID.".into())
}

const QUALITIES: [&str; 6] = ["360", "480", "720", "1080", "1440", "2160"];
const SUBTITLE_LANGS: [&str; 6] = ["es", "en", "pt", "fr", "de", "it"];

/// Argumentos de mpv. Calidad e idioma pasan por listas fijas: nada del frontend llega crudo a mpv.
pub fn build_mpv_args(url: &str, quality: &str, subtitles: &str, short: bool) -> Vec<String> {
    let mut args = vec![
        "--no-terminal".to_string(),
        // Recuerda dónde dejaste cada video y retoma ahí.
        "--save-position-on-quit".to_string(),
        // Siempre en ventana (con barra de tiempo a la vista), centrada.
        // La pantalla completa la elige quien mira: tecla f o doble clic.
        "--fs=no".to_string(),
        // Videos: ~60% de la pantalla. Shorts (verticales): alta y angosta, ~85% del alto.
        if short {
            "--autofit=100%x85%".to_string()
        } else {
            "--autofit=60%x60%".to_string()
        },
        "--geometry=50%:50%".to_string(),
    ];
    if QUALITIES.contains(&quality) {
        args.push(format!(
            "--ytdl-format=bestvideo[height<=?{quality}]+bestaudio/best[height<=?{quality}]/best"
        ));
    }
    if SUBTITLE_LANGS.contains(&subtitles) {
        args.push(format!(
            "--ytdl-raw-options=write-subs=,write-auto-subs=,sub-langs={subtitles}.*"
        ));
        args.push(format!("--slang={subtitles}"));
    }
    args.push("--".to_string());
    args.push(url.to_string());
    args
}

/// Lanza mpv sin shell. El proceso hijo hereda un PATH con `$HOME/.local/bin` al frente.
#[tauri::command]
fn play_video(video_id: String) -> Result<(), String> {
    launch_mpv(&video_id, "", "", false, None)
}

/// En Android e iOS no hay mpv ni yt-dlp: el video se abre en la app de YouTube (o en el navegador).
/// Ahí la reproducción la hace la propia app de YouTube.
fn open_in_youtube_app(app: &tauri::AppHandle, video_id: &str) -> Result<(), String> {
    if !is_valid_video_id(video_id) {
        return Err("ID de video inválido.".into());
    }
    let url = format!("https://www.youtube.com/watch?v={video_id}");
    app.opener()
        .open_url(url, None::<String>)
        .map_err(|e| format!("No se pudo abrir YouTube: {e}"))
}

/// Igual que `play_video`, con calidad máxima y subtítulos elegidos en la configuración.
/// Si mpv se cierra con error, avisa a la ventana con el evento `mpv-error`.
#[tauri::command]
fn play_video_opts(
    app: tauri::AppHandle,
    video_id: String,
    quality: String,
    subtitles: String,
    short: bool,
) -> Result<(), String> {
    if cfg!(mobile) {
        return open_in_youtube_app(&app, &video_id);
    }
    launch_mpv(&video_id, &quality, &subtitles, short, Some(app))
}

fn last_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let from = lines.len().saturating_sub(count);
    lines[from..].join("\n")
}

fn launch_mpv(
    video_id: &str,
    quality: &str,
    subtitles: &str,
    short: bool,
    app: Option<tauri::AppHandle>,
) -> Result<(), String> {
    if !is_valid_video_id(video_id) {
        return Err(
            "ID de video inválido. Tienen que ser exactamente 11 caracteres: letras, números, _ o -.".into(),
        );
    }

    let url = format!("https://www.youtube.com/watch?v={video_id}");
    let mut args = build_mpv_args(&url, quality, subtitles, short);

    // Con la app abierta, mpv deja un log para poder mostrar por qué falló.
    let log_path = app
        .as_ref()
        .and_then(|a| a.path().app_data_dir().ok())
        .map(|dir| {
            let _ = std::fs::create_dir_all(&dir);
            dir.join("mpv.log")
        });
    if let Some(path) = &log_path {
        let _ = std::fs::remove_file(path);
        args.insert(1, format!("--log-file={}", path.display()));
    }

    let mut child = Command::new(rss::mpv_program());
    child
        .args(&args)
        .env("PATH", rss::child_path())
        .stdin(Stdio::null());
    no_window(&mut child);

    match child.spawn() {
        Ok(mut spawned) => {
            std::thread::spawn(move || {
                let status = spawned.wait();
                let failed = status.map(|s| !s.success()).unwrap_or(false);
                if let (true, Some(app), Some(path)) = (failed, app, log_path) {
                    let log = std::fs::read_to_string(&path).unwrap_or_default();
                    let detail = last_lines(&log, 6);
                    let _ = app.emit("mpv-error", detail);
                }
            });
            Ok(())
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            Err(if cfg!(windows) {
                "No se encontró mpv. Reinstalá YT Gallery.".to_string()
            } else {
                "No se encontró mpv. Instalá mpv y volvé a intentar.".to_string()
            })
        }
        Err(err) => Err(format!("No se pudo abrir mpv: {err}")),
    }
}

/// Notificación de escritorio con `notify-send` (paquete libnotify-bin). Solo Linux por ahora.
#[tauri::command]
fn notify(title: String, body: String) -> Result<(), String> {
    if cfg!(mobile) {
        let _ = (title, body);
        return Err("Las notificaciones de escritorio no están disponibles en el teléfono.".into());
    }
    #[cfg(windows)]
    {
        let _ = (title, body);
        Err("Las notificaciones de escritorio todavía no están disponibles en Windows.".into())
    }
    #[cfg(not(windows))]
    {
        let title: String = title.chars().take(100).collect();
        let body: String = body.chars().take(300).collect();
        match Command::new("notify-send")
            .args(["--app-name=YT Gallery", "--", &title, &body])
            .stdin(Stdio::null())
            .spawn()
        {
            Ok(mut spawned) => {
                std::thread::spawn(move || {
                    let _ = spawned.wait();
                });
                Ok(())
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                Err("Falta notify-send. Instalá el paquete libnotify-bin.".into())
            }
            Err(err) => Err(format!("No se pudo mostrar la notificación: {err}")),
        }
    }
}

/// Pregunta a los canales indicados si están transmitiendo ahora.
#[tauri::command]
async fn find_live(channel_ids: Vec<String>) -> Vec<meta::LiveFound> {
    meta::scan_live(channel_ids).await
}

/// Duración y "en vivo" de los videos pedidos (se guardan en disco).
#[tauri::command]
async fn fetch_video_meta(
    app: tauri::AppHandle,
    ids: Vec<String>,
) -> Result<HashMap<String, meta::VideoMeta>, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    Ok(meta::get_meta(dir, ids).await)
}

/// Estado de yt-dlp (si hay copia propia en ~/.local/bin y qué versión).
#[tauri::command]
async fn ytdlp_status() -> Result<ytdlp::YtDlpStatus, String> {
    tokio::task::spawn_blocking(ytdlp::status)
        .await
        .map_err(|e| e.to_string())
}

/// Descarga la última versión de yt-dlp a ~/.local/bin (instalar o actualizar).
#[tauri::command]
async fn ytdlp_install() -> Result<ytdlp::YtDlpStatus, String> {
    ytdlp::install().await
}

/// Carga la config desde el archivo JSON en el directorio de datos de la app.
#[tauri::command]
async fn load_config(app: tauri::AppHandle) -> Result<AppConfig, String> {
    let path = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("config.json");

    if path.exists() {
        let content = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        serde_json::from_str(&content).map_err(|e| e.to_string())
    } else {
        Ok(AppConfig::default())
    }
}

/// Guarda la config en disco.
#[tauri::command]
async fn save_config(app: tauri::AppHandle, config: AppConfig) -> Result<(), String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("config.json");
    let content = serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?;
    std::fs::write(path, content).map_err(|e| e.to_string())
}

/// Importa canales desde un CSV exportado por Google Takeout.
/// Formato: Channel Id,Channel Url,Channel Title
/// También acepta el formato simple del script de consola: ID,Nombre
#[tauri::command]
async fn import_csv(csv_content: String) -> Result<Vec<ChannelConfig>, String> {
    let mut channels = Vec::new();
    for line in csv_content.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // Saltar cabecera
        if line.starts_with("Channel Id") || line.starts_with("channel_id") {
            continue;
        }

        let parts: Vec<&str> = line.splitn(3, ',').collect();
        if parts.len() >= 2 {
            let id = parts[0].trim().to_string();
            // Formato Takeout tiene 3 columnas: id, url, nombre
            let name = if parts.len() == 3 {
                parts[2].trim().trim_matches('"').to_string()
            } else {
                parts[1].trim().trim_matches('"').to_string()
            };
            if !id.is_empty() && id.starts_with("UC") && !name.is_empty() {
                channels.push(ChannelConfig {
                    id,
                    name,
                    favorite: false,
                    group: String::new(),
                });
            }
        }
    }
    Ok(channels)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandleImportRow {
    pub handle: String,
    pub name: String,
    pub favorite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandleParseIssue {
    pub line: usize,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedHandleFile {
    pub rows: Vec<HandleImportRow>,
    pub issues: Vec<HandleParseIssue>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ImportedChannel {
    pub id: String,
    pub name: String,
    pub favorite: bool,
}

fn is_handles_header(line: &str) -> bool {
    let cols: Vec<&str> = line.split(',').map(str::trim).collect();
    cols.len() == 3
        && cols[0].eq_ignore_ascii_case("handle")
        && cols[1].eq_ignore_ascii_case("nombre")
        && cols[2].eq_ignore_ascii_case("favorito")
}

fn unquote_field(value: &str) -> &str {
    let value = value.trim();
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return value;
    };
    let Some(last) = chars.next_back() else {
        return value;
    };
    if (first == '"' && last == '"') || (first == '\'' && last == '\'') {
        let inner = &value[first.len_utf8()..value.len() - last.len_utf8()];
        return inner.trim();
    }
    value
}

fn parse_handle_line(line: &str) -> Result<HandleImportRow, String> {
    let Some(first) = line.find(',') else {
        return Err("Faltan columnas.".into());
    };
    let Some(last) = line.rfind(',') else {
        return Err("Faltan columnas.".into());
    };
    if first == last {
        return Err("La línea tiene que tener handle, nombre y favorito.".into());
    }
    let handle = rss::normalize_handle(&line[..first])?;
    let name = unquote_field(&line[first + 1..last]).to_string();
    if name.is_empty() {
        return Err("Falta el nombre.".into());
    }
    let favorite = match line[last + 1..].trim() {
        "1" => true,
        "0" => false,
        _ => return Err("El favorito tiene que ser 1 o 0.".into()),
    };
    Ok(HandleImportRow {
        handle,
        name,
        favorite,
    })
}

fn parse_handles_content(content: &str) -> Result<ParsedHandleFile, String> {
    let mut lines = content.lines().enumerate();
    let header = loop {
        match lines.next() {
            Some((_, raw)) => {
                let line = raw.trim().trim_start_matches('\u{feff}').trim();
                if line.is_empty() {
                    continue;
                }
                break line.to_string();
            }
            None => return Err("El archivo está vacío.".into()),
        }
    };
    if !is_handles_header(&header) {
        return Err("La cabecera tiene que ser handle,nombre,favorito.".into());
    }

    let mut rows = Vec::new();
    let mut issues = Vec::new();
    for (idx, raw) in lines {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        match parse_handle_line(line) {
            Ok(row) => rows.push(row),
            Err(message) => issues.push(HandleParseIssue {
                line: idx + 1,
                message,
            }),
        }
    }
    Ok(ParsedHandleFile { rows, issues })
}

/// Lee un archivo `handle,nombre,favorito`. No toca los canales ya cargados.
#[tauri::command]
fn parse_handles_file(content: String) -> Result<ParsedHandleFile, String> {
    parse_handles_content(&content)
}

/// Channel ID de un handle, leyendo la página `https://www.youtube.com/@handle`.
#[tauri::command]
async fn resolve_handle(handle: String) -> Result<String, String> {
    rss::resolve_handle_id(&handle).await
}

fn apply_imported_channels(channels: &mut Vec<ChannelConfig>, imported: &[ImportedChannel]) {
    for item in imported {
        let id = item.id.trim();
        if !rss::is_channel_id(id) {
            continue;
        }
        if let Some(existing) = channels.iter_mut().find(|channel| channel.id == id) {
            existing.favorite = item.favorite;
            continue;
        }
        let name = item.name.trim();
        let name = if name.is_empty() {
            id.to_string()
        } else {
            name.to_string()
        };
        channels.push(ChannelConfig {
            id: id.to_string(),
            name,
            favorite: item.favorite,
            group: String::new(),
        });
    }
}

/// Si el channel ID ya está, solo actualiza `favorite`. Si no, lo agrega.
#[tauri::command]
fn merge_imported_channels(
    mut channels: Vec<ChannelConfig>,
    imported: Vec<ImportedChannel>,
) -> Vec<ChannelConfig> {
    apply_imported_channels(&mut channels, &imported);
    channels
}

/// Resuelve un canal a partir de una URL de YouTube, un handle (@canal) o un ID UC….
#[tauri::command]
async fn resolve_channel(input: String) -> Result<ChannelConfig, String> {
    let (id, name) = resolve_channel_id(&input).await?;
    let name = if name.is_empty() { id.clone() } else { name };
    Ok(ChannelConfig {
        id,
        name,
        favorite: false,
        group: String::new(),
    })
}

/// Busca canales por nombre o tema.
#[tauri::command]
async fn search_channels(query: String) -> Result<Vec<search::ChannelHit>, String> {
    search::channels(query).await
}

/// Convierte lo pegado en Favoritos (video o lista) y consulta su nombre en YouTube.
#[tauri::command]
async fn resolve_favorite(input: String) -> Result<FavoriteItem, String> {
    let (kind, id) = parse_favorite_input(&input)?;
    let name = if kind == "video" {
        rss::video_title(&id).await?
    } else {
        rss::fetch_playlist(&id, "", 1).await?.name
    };
    let name = if name.trim().is_empty() { id.clone() } else { name };
    Ok(FavoriteItem {
        kind: kind.to_string(),
        id,
        name,
        short: kind == "video" && input.contains("/shorts/"),
    })
}

/// Videos recientes de cada lista de Favoritos. Una lista que falla no tumba las demás.
#[tauri::command]
async fn fetch_favorites(favorites: Vec<FavoriteItem>, limit: usize) -> Vec<ChannelData> {
    let semaphore = Arc::new(Semaphore::new(CHANNEL_FETCH_CONCURRENCY));
    let mut handles = Vec::new();
    for fav in favorites.into_iter().filter(|f| f.kind == "playlist") {
        let semaphore = semaphore.clone();
        handles.push(tokio::spawn(async move {
            let _permit = semaphore.acquire_owned().await;
            rss::fetch_playlist(&fav.id, &fav.name, limit).await
        }));
    }

    let mut lists = Vec::new();
    for handle in handles {
        match handle.await {
            Ok(Ok(data)) => lists.push(data),
            Ok(Err(e)) => eprintln!("Error fetching playlist: {e}"),
            Err(e) => eprintln!("Task error: {e}"),
        }
    }
    lists
}

const CHANNEL_FETCH_CONCURRENCY: usize = 8;

fn cache_path(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join("cache.json"))
        .map_err(|e| e.to_string())
}

fn read_cache(app: &tauri::AppHandle) -> Option<Vec<ChannelData>> {
    let text = std::fs::read_to_string(cache_path(app).ok()?).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_cache(app: &tauri::AppHandle, data: &[ChannelData]) {
    let Ok(path) = cache_path(app) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(data) {
        let _ = std::fs::write(path, text);
    }
}

/// Última galería guardada en disco, para abrir al instante mientras se actualiza.
#[tauri::command]
fn load_cache(app: tauri::AppHandle) -> Option<Vec<ChannelData>> {
    read_cache(&app)
}

/// Fetch de todos los canales, favoritos primero.
/// Como máximo 8 requests a la vez. Si un canal falla, se conserva su copia guardada.
#[tauri::command]
async fn fetch_all_channels(
    app: tauri::AppHandle,
    config: AppConfig,
) -> Result<Vec<ChannelData>, String> {
    let limit = config.videos_per_channel;

    // Separar favoritos y el resto, mantener orden dentro de cada grupo
    let mut ordered = config.channels.clone();
    ordered.sort_by_key(|c| if c.favorite { 0u8 } else { 1u8 });

    let previous = read_cache(&app).unwrap_or_default();
    let semaphore = Arc::new(Semaphore::new(CHANNEL_FETCH_CONCURRENCY));
    let mut handles = Vec::with_capacity(ordered.len());
    for ch in &ordered {
        let permit = semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| "No se pudo limitar la concurrencia.".to_string())?;
        let ch = ch.clone();
        handles.push(tokio::spawn(async move {
            let _permit = permit;
            fetch_channel(&ch.id, &ch.name, ch.favorite, limit).await
        }));
    }

    let mut results = Vec::new();
    for (ch, handle) in ordered.iter().zip(handles) {
        match handle.await {
            Ok(Ok(data)) => results.push(data),
            other => {
                match other {
                    Ok(Err(e)) => eprintln!("Error fetching channel: {e}"),
                    Err(e) => eprintln!("Task error: {e}"),
                    Ok(Ok(_)) => {}
                }
                if let Some(old) = previous.iter().find(|c| c.id == ch.id) {
                    let mut old = old.clone();
                    old.favorite = ch.favorite;
                    results.push(old);
                }
            }
        }
    }

    if !results.is_empty() {
        write_cache(&app, &results);
    }
    Ok(results)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            // Windows: mpv viaja dentro del instalador, en la carpeta de recursos de la app.
            if let Ok(resources) = app.path().resource_dir() {
                for candidate in [resources.join("resources").join("mpv"), resources.join("mpv")] {
                    if candidate.join("mpv.exe").is_file() {
                        rss::set_extra_path(candidate);
                        break;
                    }
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            load_config,
            save_config,
            import_csv,
            parse_handles_file,
            resolve_handle,
            merge_imported_channels,
            resolve_channel,
            search_channels,
            resolve_favorite,
            fetch_favorites,
            fetch_all_channels,
            play_video,
            play_video_opts,
            notify,
            fetch_video_meta,
            find_live,
            load_cache,
            ytdlp_status,
            ytdlp_install,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_handles_parses_example_and_reports_bad_lines() {
        let text = "\u{feff}handle,nombre,favorito
ejemplocanal,Canal de ejemplo,1

otro,Nombre, con coma,0
@otrocanal,Otro canal,1
quoted,\"Canal, Ejemplo\",1
malo,Sin favorito,2
,Nombre,1
";
        let parsed = parse_handles_content(text).unwrap();
        assert_eq!(parsed.rows.len(), 4);
        assert_eq!(parsed.rows[0].handle, "ejemplocanal");
        assert_eq!(parsed.rows[0].name, "Canal de ejemplo");
        assert!(parsed.rows[0].favorite);
        assert_eq!(parsed.rows[1].name, "Nombre, con coma");
        assert!(!parsed.rows[1].favorite);
        assert_eq!(parsed.rows[2].handle, "otrocanal");
        assert!(parsed.rows[2].favorite);
        assert_eq!(parsed.rows[3].name, "Canal, Ejemplo");
        assert_eq!(parsed.issues.len(), 2);
        assert!(parsed.issues.iter().any(|issue| issue.line == 7));
        assert!(parsed.issues.iter().any(|issue| issue.line == 8));
    }

    #[test]
    fn import_handles_parses_mis_canales_export() {
        let sample = "\
handle,nombre,favorito
uniaodovegetal.oficial,Canal Oficial da UDV,0
don.filosofo,Don Filósofo,0
BuddhasLounge,Buddha's Lounge,0
holaquetal12,HOLA QUE TAL?,0
RigobertoHidalgo-,Rigoberto Hidalgo,0
LavozquetecuentaAudiolibros,La voz que te cuenta Audiolibros y literatura.,0
levantalapala2023,¡LEVANTÁ LA PALA!,0
";
        let parsed = parse_handles_content(sample).unwrap();
        assert_eq!(parsed.rows.len(), 7, "{:?}", parsed.issues);
        assert!(parsed.issues.is_empty());
        assert_eq!(parsed.rows[0].handle, "uniaodovegetal.oficial");
        assert_eq!(parsed.rows[2].name, "Buddha's Lounge");
        assert_eq!(parsed.rows[3].name, "HOLA QUE TAL?");
        assert_eq!(parsed.rows[4].handle, "RigobertoHidalgo-");
        assert!(parsed.rows[5].name.ends_with("literatura."));
        assert_eq!(parsed.rows[6].name, "¡LEVANTÁ LA PALA!");
        assert!(parsed.rows.iter().all(|row| !row.favorite));

        let Ok(path) = std::env::var("YT_HANDLES_CSV") else {
            return;
        };
        let text = std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{path}: {err}"));
        let parsed = parse_handles_content(&text).unwrap();
        assert!(
            parsed.issues.is_empty(),
            "el CSV de ejemplo tiene líneas inválidas: {:?}",
            parsed.issues
        );
        assert_eq!(parsed.rows.len(), 78);
        assert_eq!(parsed.rows[0].handle, "5Nivel-JavierWolcoff");
        assert_eq!(parsed.rows[0].name, "5to Nivel - Javier Wolcoff");
        assert!(!parsed.rows[0].favorite);
        assert_eq!(parsed.rows.last().unwrap().handle, "levantalapala2023");
        assert!(parsed.rows.iter().all(|row| !row.favorite));
    }

    #[test]
    fn import_handles_accepts_header_spaces_and_empty_body() {
        let parsed = parse_handles_content("handle, nombre, favorito\ncanal,Nombre,0\n").unwrap();
        assert_eq!(parsed.rows.len(), 1);
        assert_eq!(parsed.rows[0].handle, "canal");
        assert!(!parsed.rows[0].favorite);
        assert!(parsed.issues.is_empty());

        let only_header = parse_handles_content("handle,nombre,favorito\n").unwrap();
        assert!(only_header.rows.is_empty());
        assert!(parse_handles_content("   \n").is_err());
    }

    #[test]
    fn import_handles_rejects_takeout_header() {
        let err = parse_handles_content(
            "Channel Id,Channel Url,Channel Title\nUCBR8-60-B28hp2BmDPdntcQ,http://x,YouTube\n",
        )
        .unwrap_err();
        assert!(err.contains("handle,nombre,favorito"), "{err}");
    }

    #[test]
    fn import_handles_merge_updates_favorite_only() {
        let mut channels = vec![ChannelConfig {
            id: "UCBR8-60-B28hp2BmDPdntcQ".into(),
            name: "Nombre viejo".into(),
            favorite: false,
            group: String::new(),
        }];
        apply_imported_channels(
            &mut channels,
            &[
                ImportedChannel {
                    id: "no-es-un-id".into(),
                    name: "Ignorado".into(),
                    favorite: true,
                },
                ImportedChannel {
                    id: "UCBR8-60-B28hp2BmDPdntcQ".into(),
                    name: "Otro nombre".into(),
                    favorite: true,
                },
                ImportedChannel {
                    id: "UCabcdefghijklmnopqrstuv".into(),
                    name: "Nuevo".into(),
                    favorite: false,
                },
                ImportedChannel {
                    id: "UCabcdefghijklmnopqrstuv".into(),
                    name: "No pisa".into(),
                    favorite: true,
                },
            ],
        );
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[0].name, "Nombre viejo");
        assert!(channels[0].favorite);
        assert_eq!(channels[1].name, "Nuevo");
        assert!(channels[1].favorite);
    }

    #[tokio::test]
    async fn import_csv_still_reads_uc_ids() {
        let simple = "UCabcdefghijklmnopqrstuv,Canal Simple\n";
        let channels = import_csv(simple.to_string()).await.unwrap();
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0].name, "Canal Simple");
        assert!(!channels[0].favorite);

        let takeout = "Channel Id,Channel Url,Channel Title\nUCBR8-60-B28hp2BmDPdntcQ,https://www.youtube.com/channel/UCBR8-60-B28hp2BmDPdntcQ,YouTube\n";
        let channels = import_csv(takeout.to_string()).await.unwrap();
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0].id, "UCBR8-60-B28hp2BmDPdntcQ");
        assert_eq!(channels[0].name, "YouTube");
        assert!(!channels[0].favorite);

        let handles = "handle,nombre,favorito\nejemplocanal,Canal de ejemplo,1\n";
        let channels = import_csv(handles.to_string()).await.unwrap();
        assert!(channels.is_empty());
    }

    #[test]
    fn favorites_accept_video_urls_and_ids() {
        let vid = "dQw4w9WgXcQ";
        for input in [
            format!("https://www.youtube.com/watch?v={vid}"),
            format!("https://www.youtube.com/watch?feature=share&v={vid}&t=42"),
            format!("https://youtu.be/{vid}?si=abc"),
            format!("https://www.youtube.com/shorts/{vid}"),
            format!("https://m.youtube.com/live/{vid}"),
            format!("  {vid}  "),
        ] {
            assert_eq!(parse_favorite_input(&input), Ok(("video", vid.to_string())), "{input}");
        }
    }

    #[test]
    fn favorites_accept_playlist_urls_and_ids() {
        let list = "PLrAXtmErZgOeiKm4sgNOknGvNjby9efdf";
        for input in [
            format!("https://www.youtube.com/playlist?list={list}"),
            format!("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list={list}&index=2"),
        ] {
            let parsed = parse_favorite_input(&input);
            let expected = if input.contains("watch?v=") {
                ("video", "dQw4w9WgXcQ".to_string())
            } else {
                ("playlist", list.to_string())
            };
            assert_eq!(parsed, Ok(expected), "{input}");
        }
        assert_eq!(parse_favorite_input(list), Ok(("playlist", list.to_string())));
    }

    #[test]
    fn favorites_reject_other_text() {
        assert!(parse_favorite_input("").is_err());
        assert!(parse_favorite_input("hola mundo").is_err());
        assert!(parse_favorite_input("https://www.youtube.com/@canal").is_err());
    }

    #[test]
    fn last_lines_keeps_the_tail() {
        assert_eq!(last_lines("a\n\nb\nc\nd\n", 2), "c\nd");
        assert_eq!(last_lines("", 3), "");
        assert_eq!(last_lines("solo", 3), "solo");
    }

    const BASE_ARGS_PLUS_URL: [&str; 7] = [
        "--no-terminal",
        "--save-position-on-quit",
        "--fs=no",
        "--autofit=60%x60%",
        "--geometry=50%:50%",
        "--",
        "U",
    ];

    #[test]
    fn mpv_args_use_a_tall_window_for_shorts() {
        let video = build_mpv_args("U", "", "", false);
        let short = build_mpv_args("U", "", "", true);
        assert!(video.contains(&"--autofit=60%x60%".to_string()));
        assert!(short.contains(&"--autofit=100%x85%".to_string()));
        assert!(!short.contains(&"--autofit=60%x60%".to_string()));
        assert!(short.contains(&"--fs=no".to_string()));
    }

    #[test]
    fn mpv_args_window_options_are_always_present() {
        let args = build_mpv_args("U", "", "", false);
        assert!(args.contains(&"--fs=no".to_string()));
        assert!(args.contains(&"--autofit=60%x60%".to_string()));
    }

    #[test]
    fn mpv_args_default_has_no_quality_or_subtitles() {
        let args = build_mpv_args("U", "", "", false);
        assert_eq!(args, BASE_ARGS_PLUS_URL);
    }

    #[test]
    fn mpv_args_apply_quality_and_subtitles() {
        let args = build_mpv_args("U", "720", "es", false);
        assert!(args.contains(
            &"--ytdl-format=bestvideo[height<=?720]+bestaudio/best[height<=?720]/best".to_string()
        ));
        assert!(args.contains(
            &"--ytdl-raw-options=write-subs=,write-auto-subs=,sub-langs=es.*".to_string()
        ));
        assert!(args.contains(&"--slang=es".to_string()));
        assert_eq!(args[args.len() - 2], "--");
        assert_eq!(args[args.len() - 1], "U");
    }

    #[test]
    fn mpv_args_ignore_values_outside_the_lists() {
        let args = build_mpv_args("U", "720;rm -rf", "es,--script=x", false);
        assert_eq!(args, BASE_ARGS_PLUS_URL);
    }

    #[test]
    fn old_config_without_new_fields_still_loads() {
        let cfg: AppConfig =
            serde_json::from_str(r#"{"channels":[{"id":"UCx","name":"N","favorite":true}],"videos_per_channel":7}"#)
                .unwrap();
        assert_eq!(cfg.videos_per_channel, 7);
        assert_eq!(cfg.channels.len(), 1);
        assert_eq!(cfg.quality, "");
        assert_eq!(cfg.auto_refresh_minutes, 0);
        assert!(!cfg.notifications);
        assert_eq!(cfg.last_visit, 0);
    }

    #[test]
    fn rejects_invalid_video_ids() {
        for id in [
            "",
            "short",
            "aaaaaaaaaa",
            "aaaaaaaaaaaa",
            "abc defghij",
            "dQw4w9WgXcQ!",
            "abc;defghij",
            "$(abcdefghi)",
            "aaaaaaaaaa\n",
        ] {
            let err = play_video(id.to_string()).unwrap_err();
            assert!(
                err.contains("inválido"),
                "id {id:?} debería fallar la validación, devolvió {err}"
            );
        }
    }

    #[test]
    fn valid_id_spawns_mpv_without_a_shell() {
        let video_id = "dQw4w9WgXcQ";
        let before = mpv_pids();
        play_video(video_id.to_string()).expect("mpv debería arrancar");

        let spawned = wait_for_new_mpv(&before, video_id);
        assert!(
            spawned.is_some(),
            "no apareció un mpv nuevo con el id {video_id}"
        );
        let pid = spawned.unwrap();
        let _kill = KillMpv(pid);
        let cmd = cmdline(pid);
        assert!(
            cmd.contains("mpv") && cmd.contains("--no-terminal") && cmd.contains(video_id),
            "cmdline inesperado: {cmd}"
        );
        assert!(
            !cmd.contains("sh -c") && !cmd.contains("bash"),
            "mpv no debería pasar por un shell: {cmd}"
        );
        let path = environ_var(pid, "PATH");
        let home = std::env::var("HOME").unwrap_or_default();
        let local_bin = format!("{home}/.local/bin");
        assert!(
            path.split(':').next() == Some(local_bin.as_str()),
            "PATH del hijo debería empezar con {local_bin}, es {path}"
        );
    }

    struct KillMpv(i32);
    impl Drop for KillMpv {
        fn drop(&mut self) {
            let pid = self.0.to_string();
            let _ = Command::new("pkill").args(["-P", &pid]).status();
            let _ = Command::new("kill").arg(&pid).status();
        }
    }

    fn mpv_pids() -> Vec<i32> {
        let mut pids = Vec::new();
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return pids;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Ok(pid) = name.parse::<i32>() else {
                continue;
            };
            let cmd = cmdline(pid);
            if cmd
                .split_whitespace()
                .next()
                .is_some_and(|bin| bin.ends_with("mpv"))
            {
                pids.push(pid);
            }
        }
        pids
    }

    fn wait_for_new_mpv(before: &[i32], video_id: &str) -> Option<i32> {
        for _ in 0..20 {
            for pid in mpv_pids() {
                if !before.contains(&pid) && cmdline(pid).contains(video_id) {
                    return Some(pid);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        None
    }

    fn cmdline(pid: i32) -> String {
        let bytes = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        String::from_utf8_lossy(&bytes).replace('\0', " ")
    }

    fn environ_var(pid: i32, key: &str) -> String {
        let bytes = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
        let prefix = format!("{key}=");
        for var in bytes.split(|byte| *byte == 0) {
            if let Ok(text) = std::str::from_utf8(var) {
                if let Some(value) = text.strip_prefix(&prefix) {
                    return value.to_string();
                }
            }
        }
        String::new()
    }
}

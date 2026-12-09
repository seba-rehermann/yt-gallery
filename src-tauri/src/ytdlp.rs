//! Manejo de yt-dlp.
//!
//! La app mantiene su propia copia de yt-dlp, para no depender del paquete del sistema
//! (que suele estar desactualizado y hace fallar los videos):
//! - Linux: `~/.local/bin/yt-dlp`
//! - Windows: `%LOCALAPPDATA%\YT Gallery\bin\yt-dlp.exe`
//! `play_video` pone esa carpeta al frente del PATH de mpv, así que esa copia es la que se usa.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::Serialize;

#[cfg(windows)]
const DOWNLOAD_URL: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe";
#[cfg(not(windows))]
const DOWNLOAD_URL: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp";

#[cfg(windows)]
const EXE_NAME: &str = "yt-dlp.exe";
#[cfg(not(windows))]
const EXE_NAME: &str = "yt-dlp";
/// Menos que esto no puede ser el programa real (será una página de error).
const MIN_SIZE: usize = 100_000;

#[derive(Debug, Clone, Serialize)]
pub struct YtDlpStatus {
    /// Hay una copia propia de la app en ~/.local/bin y funciona.
    pub managed: bool,
    /// Hay algún yt-dlp que funciona (la copia propia o la del sistema).
    pub installed: bool,
    pub version: Option<String>,
}

/// Carpeta donde la app guarda su yt-dlp.
#[cfg(not(windows))]
pub fn user_bin_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join(".local/bin"))
}

#[cfg(windows)]
pub fn user_bin_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").filter(|h| !h.is_empty())?;
    Some(PathBuf::from(base).join("YT Gallery").join("bin"))
}

/// Ruta completa del yt-dlp propio de la app.
pub fn user_bin_path() -> Option<PathBuf> {
    Some(user_bin_dir()?.join(EXE_NAME))
}

/// Ejecuta `<programa> --version` y devuelve la versión si anduvo.
fn version_of(program: &Path) -> Option<String> {
    let mut command = Command::new(program);
    command
        .arg("--version")
        .env("PATH", crate::rss::child_path());
    crate::no_window(&mut command);
    let out = command.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if version.is_empty() {
        None
    } else {
        Some(version)
    }
}

/// Estado actual. Bloquea un instante (arranca yt-dlp): llamarlo con `spawn_blocking`.
pub fn status() -> YtDlpStatus {
    if let Some(path) = user_bin_path() {
        if path.is_file() {
            if let Some(version) = version_of(&path) {
                return YtDlpStatus {
                    managed: true,
                    installed: true,
                    version: Some(version),
                };
            }
        }
    }
    match version_of(Path::new("yt-dlp")) {
        Some(version) => YtDlpStatus {
            managed: false,
            installed: true,
            version: Some(version),
        },
        None => YtDlpStatus {
            managed: false,
            installed: false,
            version: None,
        },
    }
}

/// ¿Lo descargado parece el programa y no una página de error?
fn valid_download(bytes: &[u8]) -> bool {
    bytes.len() >= MIN_SIZE && !bytes.starts_with(b"<")
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("No se pudo dar permiso de ejecución: {e}"))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<(), String> {
    Ok(())
}

// <install>
/// Descarga la última versión a `~/.local/bin/yt-dlp` (sirve para instalar y para actualizar).
pub async fn install() -> Result<YtDlpStatus, String> {
    let dest = user_bin_path()
        .ok_or_else(|| "No se encontró tu carpeta personal.".to_string())?;
    let dir = dest
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "Ruta de instalación inválida.".to_string())?;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("No se pudo crear {}: {e}", dir.display()))?;

    let client = reqwest::Client::builder()
        .user_agent("yt-gallery")
        .timeout(Duration::from_secs(180))
        .redirect(reqwest::redirect::Policy::limited(8))
        .build()
        .map_err(|e| format!("No se pudo crear el cliente HTTP: {e}"))?;

    let resp = client
        .get(DOWNLOAD_URL)
        .send()
        .await
        .map_err(|e| format!("No se pudo descargar yt-dlp: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("GitHub respondió {} al bajar yt-dlp.", resp.status()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Se cortó la descarga de yt-dlp: {e}"))?;
    if !valid_download(&bytes) {
        return Err("La descarga de yt-dlp llegó incompleta o dañada.".into());
    }

    // Se escribe a un archivo temporal y se renombra: nunca queda un yt-dlp a medias.
    let tmp = dir.join(format!("{EXE_NAME}.descarga"));
    tokio::fs::write(&tmp, &bytes)
        .await
        .map_err(|e| format!("No se pudo guardar yt-dlp: {e}"))?;
    make_executable(&tmp)?;
    tokio::fs::rename(&tmp, &dest)
        .await
        .map_err(|e| format!("No se pudo instalar yt-dlp: {e}"))?;

    let current = tokio::task::spawn_blocking(status)
        .await
        .map_err(|e| e.to_string())?;
    if current.managed {
        Ok(current)
    } else {
        Err(if cfg!(windows) {
            "Se descargó yt-dlp pero no arranca. Puede que un antivirus lo haya bloqueado.".into()
        } else {
            "Se descargó yt-dlp pero no arranca. ¿Está instalado python3?".to_string()
        })
    }
}
// </install>

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rechaza_descargas_invalidas() {
        assert!(!valid_download(b""));
        assert!(!valid_download(b"#!/usr/bin/env python3\n"), "muy chico");
        assert!(!valid_download(&vec![b'<'; 200_000]), "una página HTML");
        let mut bueno = b"#!/usr/bin/env python3\n".to_vec();
        bueno.resize(200_000, 0);
        assert!(valid_download(&bueno));
    }

    #[cfg(unix)]
    #[test]
    fn lee_la_version_de_un_ejecutable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ytg-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let write_exec = |name: &str, body: &str| {
            let path = dir.join(name);
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let bueno = write_exec("bueno", "#!/bin/sh\necho 2099.01.01\n");
        let roto = write_exec("roto", "#!/bin/sh\nexit 1\n");
        let vacio = write_exec("vacio", "#!/bin/sh\nexit 0\n");

        // Reintenta: un fork en otro hilo puede dar "Text file busy" un instante.
        let mut leida = None;
        for _ in 0..5 {
            leida = version_of(&bueno);
            if leida.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(leida.as_deref(), Some("2099.01.01"));
        assert_eq!(version_of(&roto), None, "salida con error");
        assert_eq!(version_of(&vacio), None, "no imprime versión");
        assert_eq!(version_of(&dir.join("no-existe")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

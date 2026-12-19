//! Registro de horas jugadas por instancia.
//!
//! Guarda segundos acumulados en `obsidia/playtime.json` con escrituras
//! atómicas (reutiliza `fsx::write_atomic`). Cada sesión escribe un `started_at`
//! al lanzar y suma el elapsed al cerrar. Si la app se cierra de golpe, el
//! siguiente arranque recupera el último inicio pendiente.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::paths::Paths;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PlaytimeData {
    /// Segundos acumulados por id de instancia ("legacy" incluido).
    #[serde(default)]
    pub seconds: HashMap<String, u64>,
    /// Sesiones abiertas: id -> epoch de inicio.
    #[serde(default)]
    pub running: HashMap<String, u64>,
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn playtime_file(paths: &Paths) -> PathBuf {
    paths.obsidia.join("playtime.json")
}

/// Lee el archivo. Si está dañado devuelve un estado vacío y hace un respaldo,
/// igual que el resto del launcher: nunca se pierde el original.
fn read(paths: &Paths) -> PlaytimeData {
    let path = playtime_file(paths);
    let Ok(bytes) = fs::read(&path) else {
        return PlaytimeData::default();
    };
    match serde_json::from_slice::<PlaytimeData>(&bytes) {
        Ok(data) => data,
        Err(_) => {
            let backup = path.with_extension("json.bak");
            let _ = fs::write(&backup, &bytes);
            PlaytimeData::default()
        }
    }
}

fn write(paths: &Paths, data: &PlaytimeData) -> Result<(), String> {
    let json = serde_json::to_string_pretty(data).map_err(|e| e.to_string())?;
    crate::fsx::write_atomic(&playtime_file(paths), json.as_bytes(), None)
}

/// Cierra sesiones que quedaron abiertas de un arranque anterior sumando el
/// tiempo hasta ahora. Se llama al iniciar la app.
pub fn recover_stale(paths: &Paths) {
    let mut data = read(paths);
    if data.running.is_empty() {
        return;
    }
    let now = now_epoch();
    let stale: Vec<(String, u64)> = data
        .running
        .iter()
        .map(|(id, start)| (id.clone(), *start))
        .collect();
    for (id, start) in stale {
        if start <= now {
            let elapsed = now.saturating_sub(start);
            *data.seconds.entry(id.clone()).or_insert(0) += elapsed;
        }
        data.running.remove(&id);
    }
    let _ = write(paths, &data);
}

/// Marca el inicio de una sesión. `started_at` sirve al frontend para mostrar
/// el tiempo de la sesión actual en vivo.
pub fn session_started(paths: &Paths, instance: &str, started_at: u64) -> Result<(), String> {
    let mut data = read(paths);
    data.running.insert(instance.to_string(), started_at);
    write(paths, &data)
}

/// Cierra la sesión y suma el tiempo transcurrido.
pub fn session_ended(paths: &Paths, instance: &str, ended_at: u64) -> Result<(), String> {
    let mut data = read(paths);
    if let Some(start) = data.running.remove(instance) {
        if start <= ended_at {
            let elapsed = ended_at.saturating_sub(start);
            *data.seconds.entry(instance.to_string()).or_insert(0) += elapsed;
        }
    }
    write(paths, &data)
}

#[derive(Debug, Clone, Serialize)]
pub struct PlaytimeInfo {
    pub instance: String,
    pub seconds: u64,
    pub session_started_at: Option<u64>,
}

/// Devuelve el tiempo total y el de una instancia concreta (o todos).
pub fn get_playtime(paths: &Paths, instance: Option<&str>) -> Result<Vec<PlaytimeInfo>, String> {
    let data = read(paths);
    match instance {
        Some(id) => Ok(vec![PlaytimeInfo {
            instance: id.to_string(),
            seconds: data.seconds.get(id).copied().unwrap_or(0),
            session_started_at: data.running.get(id).copied(),
        }]),
        None => {
            let mut ids: Vec<String> = data.seconds.keys().cloned().collect();
            ids.extend(data.running.keys().cloned());
            ids.sort();
            ids.dedup();
            Ok(ids
                .into_iter()
                .map(|id| PlaytimeInfo {
                    seconds: data.seconds.get(&id).copied().unwrap_or(0),
                    session_started_at: data.running.get(&id).copied(),
                    instance: id,
                })
                .collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> Paths {
        let dir = std::env::temp_dir().join(format!("oblab-playtime-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Paths::new(dir)
    }

    #[test]
    fn suma_sesiones_y_recupera_abiertas() {
        let paths = tmp();
        session_started(&paths, "a", 100).unwrap();
        session_ended(&paths, "a", 160).unwrap();
        let info = get_playtime(&paths, Some("a")).unwrap();
        assert_eq!(info[0].seconds, 60);
        assert_eq!(info[0].session_started_at, None);

        session_started(&paths, "b", 1000).unwrap();
        let before = now_epoch();
        recover_stale(&paths);
        let info = get_playtime(&paths, Some("b")).unwrap();
        assert_eq!(info[0].session_started_at, None);
        assert!(info[0].seconds >= before.saturating_sub(1000));
        let _ = fs::remove_dir_all(paths.obsidia.parent().unwrap());
    }

    #[test]
    fn archivo_danado_no_borra_original() {
        let paths = tmp();
        fs::create_dir_all(&paths.obsidia).unwrap();
        let path = playtime_file(&paths);
        fs::write(&path, "{ esto no es json").unwrap();
        let data = read(&paths);
        assert!(data.seconds.is_empty());
        assert!(fs::read(&path).unwrap() == b"{ esto no es json");
        assert!(path.with_extension("json.bak").exists());
        let _ = fs::remove_dir_all(paths.obsidia.parent().unwrap());
    }
}

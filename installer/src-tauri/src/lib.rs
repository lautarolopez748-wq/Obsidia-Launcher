//! Backend del instalador propio de Obsidia.
//!
//! La instalación real la hace el setup NSIS de Obsidia embebido en el
//! binario: se ejecuta en modo silencioso contra la carpeta elegida, lo que
//! deja la misma estructura que una instalación normal (registro de
//! desinstalación, WebView2 si hace falta, etc.). Mientras corre, se consulta
//! el tamaño de la carpeta destino para mostrar progreso real.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tauri::{AppHandle, Emitter};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

// Setup NSIS embebido al compilar (lo inyecta scripts/build-installer.ps1).
#[cfg(obsidia_payload)]
static PAYLOAD: &[u8] = include_bytes!(env!("OBSIDIA_SETUP_PATH"));
#[cfg(not(obsidia_payload))]
static PAYLOAD: &[u8] = &[];

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Serialize, Clone)]
pub struct InstallerInfo {
    pub version: String,
    pub payload: bool,
    pub default_dir: String,
}

fn default_install_dir() -> String {
    std::env::var("LOCALAPPDATA")
        .map(|l| Path::new(&l).join("Obsidia").to_string_lossy().to_string())
        .unwrap_or_else(|_| "C:\\Obsidia".to_string())
}

#[tauri::command]
fn installer_info() -> InstallerInfo {
    InstallerInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        payload: !PAYLOAD.is_empty(),
        default_dir: default_install_dir(),
    }
}

#[tauri::command]
fn pick_install_dir(app: tauri::AppHandle, current: Option<String>) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    let mut dialog = app.dialog().file();
    if let Some(dir) = current.filter(|d| !d.trim().is_empty()) {
        dialog = dialog.set_directory(dir);
    }
    dialog
        .blocking_pick_folder()
        .and_then(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().to_string())
}

/// Tamaño ocupado por una carpeta (para progreso real).
fn dir_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            total = total.saturating_add(dir_size(&path));
        } else if meta.is_file() {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

/// Escribe el setup embebido en un archivo temporal ejecutable.
fn write_payload() -> Result<PathBuf, String> {
    if PAYLOAD.is_empty() {
        return Err(
            "Este instalador no tiene el paquete de Obsidia incorporado. Compilalo con scripts/build-installer.ps1."
                .to_string(),
        );
    }
    let path = std::env::temp_dir().join(format!("obsidia-setup-{}.exe", std::process::id()));
    std::fs::write(&path, PAYLOAD)
        .map_err(|e| format!("No se pudo preparar el instalador: {e}"))?;
    Ok(path)
}

fn emit(app: &AppHandle, pct: u64, stage: &str) {
    let _ = app.emit(
        "installer-progress",
        serde_json::json!({ "pct": pct.min(100), "stage": stage }),
    );
}

fn shortcut_paths() -> (Option<PathBuf>, Option<PathBuf>) {
    let desktop = std::env::var("USERPROFILE")
        .ok()
        .map(|u| PathBuf::from(u).join("Desktop").join("Obsidia.lnk"));
    let start = std::env::var("APPDATA").ok().map(|a| {
        PathBuf::from(a)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Obsidia.lnk")
    });
    (desktop, start)
}

/// Crea un acceso directo .lnk si no existe (vía WScript.Shell).
#[cfg(windows)]
fn ensure_shortcut(lnk: &Path, exe: &Path, workdir: &Path) {
    if lnk.exists() {
        return;
    }
    let esc = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}');$s.TargetPath='{}';$s.WorkingDirectory='{}';$s.IconLocation='{},0';$s.Save()",
        esc(lnk),
        esc(exe),
        esc(workdir),
        esc(exe)
    );
    let _ = Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

#[cfg(not(windows))]
fn ensure_shortcut(_lnk: &Path, _exe: &Path, _workdir: &Path) {}

/// Instala Obsidia en `dir` ejecutando el setup NSIS embebido en silencio,
/// emitiendo progreso real y aplicando los accesos directos elegidos.
///
/// `#[tauri::command(async)]` sobre una función normal: corre en un hilo de
/// trabajo, así el bucle de progreso no bloquea la UI.
#[tauri::command(async)]
fn install_obsidia(
    app: AppHandle,
    dir: String,
    desktop_shortcut: bool,
    start_menu_shortcut: bool,
) -> Result<(), String> {
    let target = PathBuf::from(dir.trim());
    if !target.is_absolute() {
        return Err("Elegí una carpeta de instalación válida.".to_string());
    }
    emit(&app, 1, "Preparando instalador…");
    let setup = write_payload()?;

    let mut cmd = Command::new(&setup);
    cmd.arg("/S");
    #[cfg(windows)]
    {
        // /D debe ir último y sin comillas.
        cmd.raw_arg(format!("/D={}", target.display()));
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let result = (|| -> Result<(), String> {
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("No se pudo iniciar el instalador: {e}"))?;
        // Total estimado: el setup comprimido suele expandir ~2x (exe + uninstaller).
        let est_total = (PAYLOAD.len() as u64).saturating_mul(2).max(1);
        loop {
            match child.try_wait().map_err(|e| e.to_string())? {
                Some(status) => {
                    if !status.success() {
                        return Err(format!(
                            "El instalador terminó con error (código {}).",
                            status.code().unwrap_or(-1)
                        ));
                    }
                    break;
                }
                None => {
                    let done = dir_size(&target);
                    let pct = 5 + (done.saturating_mul(85) / est_total).min(85);
                    emit(&app, pct, "Copiando archivos…");
                    std::thread::sleep(Duration::from_millis(150));
                }
            }
        }

        let exe = target.join("obsidia-app.exe");
        if !exe.exists() {
            return Err(
                "El instalador terminó pero no se encontró Obsidia en la carpeta elegida."
                    .to_string(),
            );
        }

        emit(&app, 93, "Configurando accesos directos…");
        let (desktop, start) = shortcut_paths();
        if let Some(lnk) = &desktop {
            if desktop_shortcut {
                ensure_shortcut(lnk, &exe, &target);
            } else {
                let _ = std::fs::remove_file(lnk);
            }
        }
        if let Some(lnk) = &start {
            if start_menu_shortcut {
                ensure_shortcut(lnk, &exe, &target);
            } else {
                let _ = std::fs::remove_file(lnk);
            }
        }

        emit(&app, 100, "Listo");
        Ok(())
    })();

    let _ = std::fs::remove_file(&setup);
    result
}

/// Abre Obsidia ya instalada. Se llama recién al hacer clic en "Finalizar",
/// no al terminar la copia de archivos.
#[tauri::command]
fn launch_obsidia(dir: String) -> Result<(), String> {
    let exe = PathBuf::from(dir.trim()).join("obsidia-app.exe");
    if !exe.exists() {
        return Err("No se encontró Obsidia en la carpeta de instalación.".to_string());
    }
    Command::new(&exe)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("No se pudo abrir Obsidia: {e}"))
}

/// Modo updater: reejecuta el setup NSIS embebido con los mismos flags que
/// recibió este instalador (/S /UPDATE /R /ARGS …), preservando el flujo
/// in-place del launcher.
pub fn delegate_update(args: &[String]) {
    #[cfg(obsidia_payload)]
    {
        let Ok(setup) = write_payload() else {
            return;
        };
        let mut cmd = Command::new(&setup);
        #[cfg(windows)]
        for a in args {
            cmd.raw_arg(a);
        }
        #[cfg(not(windows))]
        let _ = &mut cmd;
        let _ = cmd.status();
        let _ = std::fs::remove_file(&setup);
    }
    #[cfg(not(obsidia_payload))]
    let _ = args;
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            installer_info,
            pick_install_dir,
            install_obsidia,
            launch_obsidia
        ])
        .run(tauri::generate_context!())
        .expect("error while running installer");
}

//! Oblab: laboratorio de modpacks de Obsidia.
//!
//! Este mÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³dulo implementa el formato nativo `.oblab` (ZIP con `oblab.json`,
//! icono, mods embebidos y overrides) y la exportaciÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n estÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡ndar `.mrpack`.
//! TambiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â©n detecta los mods de una instancia y planifica actualizaciones
//! contra Modrinth para una versiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n de Minecraft y un loader concretos.
//!
//! El objetivo es que un modpack `.oblab` sea autocontenido: se puede pasar a
//! otra persona y abrirlo en Obsidia sin depender de que los archivos sigan
//! publicados. Para `.mrpack` se usan las URLs y hashes oficiales de Modrinth,
//! y los archivos locales se incluyen en `overrides/`.

use base64::Engine;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use sha2::Sha512;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::content::{self, ContentEntry};
use crate::fsx;
use crate::instances;
use crate::loader_version;
use crate::modpack_manager;
use crate::mrpack;
use crate::paths::Paths;
use crate::Profile;

/// Identificador del formato nativo.
pub const OBLAB_FORMAT: &str = "oblab";
/// VersiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n del manifiesto nativo.
pub const OBLAB_FORMAT_VERSION: u32 = 1;
/// TamaÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â±o mÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡ximo de un paquete (2 GB).
const MAX_PACK_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// TamaÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â±o mÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡ximo del manifiesto (5 MB).
const MAX_MANIFEST_BYTES: u64 = 5 * 1024 * 1024;
/// TamaÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â±o mÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡ximo del icono (1 MB).
const MAX_ICON_BYTES: usize = 1024 * 1024;
/// Cantidad mÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡xima de entradas del ZIP.
const MAX_ENTRIES: usize = 20_000;
/// TamaÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â±o mÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡ximo acumulado de overrides (1 GB).
const MAX_OVERRIDES_BYTES: u64 = 1024 * 1024 * 1024;

/// Dominios permitidos para descargas de Modrinth (misma lista que el resto
/// del launcher).
const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "cdn.modrinth.com",
    "github.com",
    "raw.githubusercontent.com",
    "gitlab.com",
];

/// Carpetas/archivos que se copian como overrides al exportar. Se excluyen
/// deliberadamente `mods`, `saves`, `logs`, `.obsidia` y todo lo que el
/// launcher comparte entre instancias.
const OVERRIDE_DIRS: &[&str] = &["config", "defaultconfigs"];
const OVERRIDE_FILES: &[&str] = &["options.txt", "optionsof.txt", "servers.dat"];

// ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ Tipos pÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Âºblicos ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬

/// Instancia detectada para la pestaÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â±a "Mis modpacks".
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OblabInstance {
    pub id: String,
    pub name: String,
    pub mc_version: String,
    pub loader: String,
    pub loader_version: Option<String>,
    pub origin: Option<String>,
    pub mods: usize,
    pub modpack: Option<String>,
    pub icon: Option<String>,
    /// Bloque elegido por el usuario en la instancia (para mostrar en "Tus instancias").
    pub block: Option<String>,
    /// `true` si la instancia proviene de un modpack (nativo `.oblab` o externo `.mrpack/.zip`).
    pub is_modpack: bool,
    pub size_bytes: u64,
}

/// Mod detectado dentro de una instancia.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OblabMod {
    pub filename: String,
    pub name: String,
    pub slug: Option<String>,
    pub project_id: Option<String>,
    pub version_id: Option<String>,
    pub sha1: Option<String>,
    pub icon_url: Option<String>,
    pub source: String,
    pub managed: bool,
    pub size: u64,
    /// `true` si hay proyecto/versiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n de Modrinth utilizables para actualizar.
    pub remote: bool,
}

/// Mod dentro del manifiesto `.oblab`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OblabManifestMod {
    pub filename: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub version_id: Option<String>,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub sha512: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default)]
    pub icon_url: Option<String>,
    /// Ruta dentro del ZIP (`mods/<archivo>.jar`) si el jar va embebido.
    #[serde(default)]
    pub embedded: Option<String>,
}

/// Manifiesto `oblab.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OblabManifest {
    pub format: String,
    pub format_version: u32,
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    pub minecraft: String,
    pub loader: String,
    #[serde(default)]
    pub loader_version: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub mods: Vec<OblabManifestMod>,
}

/// Resultado de inspeccionar un paquete antes de importarlo.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OblabPackInfo {
    pub format: String,
    pub name: String,
    pub version: Option<String>,
    pub summary: Option<String>,
    pub minecraft: String,
    pub loader: String,
    pub loader_version: Option<String>,
    pub mods: usize,
    pub icon: Option<String>,
}

/// Resultado de una exportaciÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OblabExportResult {
    pub path: String,
    pub format: String,
    pub mods: usize,
    pub embedded: usize,
    pub skipped: Vec<String>,
    pub bytes: u64,
}

/// VersiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n destino de un mod actualizable.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OblabDependency {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub version_id: Option<String>,
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default = "default_required_dependency")]
    pub dependency_type: String,
}

fn default_required_dependency() -> String { "required".to_string() }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OblabTarget {
    pub version_id: String,
    pub version_number: String,
    pub filename: String,
    pub download_url: String,
    pub sha1: String,
    pub sha512: Option<String>,
    pub size: Option<u64>,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub version_type: String,
    #[serde(default)]
    pub dependencies: Vec<OblabDependency>,
}

/// Estado de un mod dentro del plan de actualizaciÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OblabUpdateItem {
    pub filename: String,
    pub name: String,
    pub slug: Option<String>,
    pub project_id: Option<String>,
    pub current_version_id: Option<String>,
    /// Icono del mod (de Modrinth) para mostrar en la lista.
    pub icon_url: Option<String>,
    /// `update`, `up_to_date`, `unavailable`, `local` o `error`.
    pub status: String,
    pub target: Option<OblabTarget>,
    pub reason: Option<String>,
}

/// Plan completo de actualizaciÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OblabUpdatePlan {
    pub instance: String,
    pub name: String,
    pub current_mc: String,
    pub current_loader: String,
    pub target_mc: String,
    pub target_loader: String,
    pub items: Vec<OblabUpdateItem>,
    pub updates: usize,
    pub up_to_date: usize,
    pub unavailable: usize,
    pub local: usize,
}

// ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ Utilidades internas ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬

fn base64_png(bytes: &[u8]) -> Option<String> {
    if bytes.len() > MAX_ICON_BYTES || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    Some(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

fn icon_data_url(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    base64_png(&bytes)
}

/// Decodifica un data URL PNG y valida tamaÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â±o y firma.
fn decode_icon(data: Option<&str>) -> Result<Option<Vec<u8>>, String> {
    let Some(raw) = data.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let encoded = raw
        .strip_prefix("data:image/png;base64,")
        .ok_or_else(|| "La imagen debe ser un PNG".to_string())?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|e| format!("La imagen no es base64 vÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡lido: {e}"))?;
    if bytes.len() > MAX_ICON_BYTES {
        return Err("La imagen supera 1 MB".to_string());
    }
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("La imagen no es un PNG vÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡lido".to_string());
    }
    Ok(Some(bytes))
}

/// Valida un nombre de archivo simple (sin rutas).
fn safe_filename(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.contains('/') || name.contains('\\') {
        return Err(format!("Nombre de archivo invÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡lido: {name}"));
    }
    if name == "." || name == ".." || name.contains('\0') {
        return Err(format!("Nombre de archivo invÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡lido: {name}"));
    }
    Ok(())
}

/// Valida una ruta relativa dentro de un ZIP/instancia.
fn safe_relative(path: &str) -> Result<PathBuf, String> {
    let p = Path::new(path);
    if p.is_absolute() {
        return Err(format!("Ruta absoluta no permitida: {path}"));
    }
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::Normal(x) => out.push(x),
            _ => return Err(format!("Ruta no permitida: {path}")),
        }
    }
    if out.as_os_str().is_empty() {
        return Err("Ruta vacÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â­a".to_string());
    }
    Ok(out)
}

fn now_secs() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .to_string()
}

fn is_remote(entry: &ContentEntry) -> bool {
    !entry.slug.trim().is_empty()
        && !entry.slug.starts_with("local:")
        && entry.source.eq_ignore_ascii_case("modrinth")
        && !entry.version_id.trim().is_empty()
        && entry.version_id != "unknown"
        && (entry.project_id.is_some() || !entry.slug.trim().is_empty())
}

fn mod_name(entry: Option<&ContentEntry>, filename: &str) -> String {
    entry
        .map(|e| {
            if e.slug.starts_with("local:") {
                filename
                    .trim_end_matches(".jar")
                    .trim_end_matches(".JAR")
                    .to_string()
            } else {
                e.slug.clone()
            }
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            filename
                .trim_end_matches(".jar")
                .trim_end_matches(".JAR")
                .to_string()
        })
}

/// Lista los `.jar` reales de `mods/`.
fn list_mod_files(instance_dir: &Path) -> Result<Vec<String>, String> {
    let dir = instance_dir.join("mods");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let meta = entry.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.to_lowercase().ends_with(".jar") {
            out.push(name);
        }
    }
    out.sort_by_key(|s| s.to_lowercase());
    Ok(out)
}

/// Busca la entrada de ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â­ndice correspondiente a un archivo.
fn entry_for<'a>(entries: &'a [ContentEntry], filename: &str) -> Option<&'a ContentEntry> {
    entries
        .iter()
        .find(|e| e.filename.eq_ignore_ascii_case(filename))
}

fn sum_mods(instance_dir: &Path) -> (usize, u64) {
    let files = list_mod_files(instance_dir).unwrap_or_default();
    let mut total = 0u64;
    for f in &files {
        if let Ok(meta) = fs::metadata(instance_dir.join("mods").join(f)) {
            total = total.saturating_add(meta.len());
        }
    }
    (files.len(), total)
}

fn modpack_name(instance_dir: &Path) -> Option<String> {
    let manifest_path = instance_dir.join(".obsidia").join("oblab.json");
    if let Ok(bytes) = fs::read(&manifest_path)
        && let Ok(manifest) = serde_json::from_slice::<OblabManifest>(&bytes)
        && !manifest.name.trim().is_empty()
    {
        return Some(manifest.name);
    }
    let entries = content::read_index(instance_dir, "modpacks").ok()?;
    entries
        .first()
        .map(|e| e.slug.clone())
        .filter(|s| !s.trim().is_empty())
}

/// Recolecta los overrides de una instancia (config, options, servidores).
fn collect_overrides(instance_dir: &Path) -> Result<Vec<(PathBuf, u64)>, String> {
    let mut out = Vec::new();
    let mut total = 0u64;

    for name in OVERRIDE_FILES {
        let path = instance_dir.join(name);
        if !path.exists() {
            continue;
        }
        let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if !meta.is_file() || crate::paths::is_reparse_meta(&meta) {
            continue;
        }
        total = total.saturating_add(meta.len());
        if total > MAX_OVERRIDES_BYTES {
            return Err("Los overrides superan 1 GB".to_string());
        }
        out.push((PathBuf::from(name), meta.len()));
    }

    for dir_name in OVERRIDE_DIRS {
        let root = instance_dir.join(dir_name);
        if !root.exists() {
            continue;
        }
        let meta = fs::symlink_metadata(&root).map_err(|e| e.to_string())?;
        if !meta.is_dir() || crate::paths::is_reparse_meta(&meta) {
            continue;
        }
        collect_dir_overrides(instance_dir, &root, &mut out, &mut total)?;
    }

    Ok(out)
}

fn collect_dir_overrides(
    instance_dir: &Path,
    dir: &Path,
    out: &mut Vec<(PathBuf, u64)>,
    total: &mut u64,
) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if crate::paths::is_reparse_meta(&meta) {
            continue;
        }
        if meta.is_dir() {
            collect_dir_overrides(instance_dir, &path, out, total)?;
        } else if meta.is_file() {
            *total = total.saturating_add(meta.len());
            if *total > MAX_OVERRIDES_BYTES {
                return Err("Los overrides superan 1 GB".to_string());
            }
            let rel = path
                .strip_prefix(instance_dir)
                .map_err(|_| "Ruta de override fuera de la instancia".to_string())?
                .to_path_buf();
            out.push((rel, meta.len()));
        }
    }
    Ok(())
}

/// Calcula SHA1, SHA512 y tamaÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â±o de un archivo leyÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â©ndolo por bloques.
fn hash_file(path: &Path) -> Result<(String, String, u64), String> {
    let mut file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut sha1 = Sha1::new();
    let mut sha512 = Sha512::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        sha1.update(&buf[..n]);
        sha512.update(&buf[..n]);
        size += n as u64;
    }
    Ok((
        format!("{:x}", sha1.finalize()),
        format!("{:x}", sha512.finalize()),
        size,
    ))
}

fn validate_download_url(url: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("URL invÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡lida: {e}"))?;
    if parsed.scheme() != "https" {
        return Err("La descarga debe usar HTTPS".to_string());
    }
    let host = parsed.host_str().unwrap_or("");
    if !ALLOWED_DOWNLOAD_HOSTS
        .iter()
        .any(|h| h.eq_ignore_ascii_case(host))
    {
        return Err(format!("Host de descarga no permitido: {host}"));
    }
    Ok(())
}

// ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ Escaneo ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬

/// Detecta instancias y modpacks instalados.
pub fn scan_instances(paths: &Paths) -> Result<Vec<OblabInstance>, String> {
    let profiles = crate::read_json_list::<Profile>(&paths.profiles_file())?;
    let mut out = Vec::new();
    for profile in profiles {
        let token = profile.id.clone().unwrap_or_else(|| "legacy".to_string());
        let Ok(dir) = paths.instance_dir(&token) else {
            continue;
        };
        let (mods, size) = sum_mods(&dir);
        let icon = icon_data_url(&dir.join(".obsidia").join("oblab-icon.png"));
        let manifest_exists = dir.join(".obsidia").join("oblab.json").exists();
        let is_modpack = profile
            .origin
            .as_deref()
            .map(|o| matches!(o, "modpack" | "oblab-update" | "oblab-import"))
            .unwrap_or(false)
            || manifest_exists
            || modpack_name(&dir).is_some();
        out.push(OblabInstance {
            id: token,
            name: profile.name.clone(),
            mc_version: profile.version.clone(),
            loader: profile
                .loader
                .clone()
                .filter(|l| !l.trim().is_empty())
                .unwrap_or_else(|| "Vanilla".to_string()),
            loader_version: profile.loader_version.clone(),
            origin: profile.origin.clone(),
            mods,
            modpack: modpack_name(&dir),
            icon,
            block: profile.block.clone(),
            is_modpack,
            size_bytes: size,
        });
    }
    Ok(out)
}

/// Lista los mods de una instancia, combinando el ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â­ndice con los archivos reales.
pub fn instance_mods(paths: &Paths, instance: &str) -> Result<Vec<OblabMod>, String> {
    let dir = paths.instance_dir(instance)?;
    let entries = content::read_index(&dir, "mods")?;
    let files = list_mod_files(&dir)?;
    let mut out = Vec::new();
    for filename in files {
        let entry = entry_for(&entries, &filename);
        let size = fs::metadata(dir.join("mods").join(&filename))
            .map(|m| m.len())
            .unwrap_or(0);
        out.push(OblabMod {
            filename: filename.clone(),
            name: mod_name(entry, &filename),
            slug: entry.map(|e| e.slug.clone()).filter(|s| !s.is_empty()),
            project_id: entry.and_then(|e| e.project_id.clone()),
            version_id: entry
                .map(|e| e.version_id.clone())
                .filter(|s| !s.is_empty() && s != "unknown"),
            sha1: entry.and_then(|e| e.sha1.clone()),
            icon_url: entry.and_then(|e| e.icon_url.clone()),
            source: entry
                .map(|e| e.source.clone())
                .unwrap_or_else(|| "local".to_string()),
            managed: entry.map(|e| e.managed_by_obsidia).unwrap_or(false),
            size,
            remote: entry.map(is_remote).unwrap_or(false),
        });
    }
    Ok(out)
}

// ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ InspecciÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬

/// Lee el manifiesto de un `.oblab` o los metadatos de un `.mrpack`.
pub fn inspect_pack(path: &Path) -> Result<OblabPackInfo, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "oblab" => {
            let pack = read_oblab(path)?;
            Ok(OblabPackInfo {
                format: "oblab".to_string(),
                name: pack.manifest.name.clone(),
                version: pack.manifest.version.clone(),
                summary: pack.manifest.summary.clone(),
                minecraft: pack.manifest.minecraft.clone(),
                loader: pack.manifest.loader.clone(),
                loader_version: pack.manifest.loader_version.clone(),
                mods: pack.manifest.mods.len(),
                icon: pack.icon.as_deref().and_then(base64_png),
            })
        }
        "mrpack" => {
            let mr = mrpack::read_mrpack(path)?;
            let mc = mrpack::minecraft_version(&mr).unwrap_or("").to_string();
            let loader = mrpack::detected_loader(&mr).unwrap_or("Vanilla").to_string();
            Ok(OblabPackInfo {
                format: "mrpack".to_string(),
                name: if mr.name.trim().is_empty() {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Modpack")
                        .to_string()
                } else {
                    mr.name.clone()
                },
                version: mr.version_id.clone(),
                summary: mr.summary.clone(),
                minecraft: mc,
                loader,
                loader_version: None,
                mods: mr.files.len(),
                icon: None,
            })
        }
        "zip" => inspect_zip(path),
        _ => Err("El archivo debe ser .oblab, .mrpack o .zip".to_string()),
    }
}

/// Lee un campo de texto de `pack-info.json` ignorando nulos o tipos raros.
fn zip_pack_info(info: Option<&serde_json::Value>, key: &str) -> Option<String> {
    info.and_then(|v| v.get(key))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Inspecciona un `.zip` genérico exportado por Obsidia: `mods/`, overrides en
/// la raíz, `pack-info.json` e `icon.png`.
fn inspect_zip(path: &Path) -> Result<OblabPackInfo, String> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} no es un archivo", path.display()));
    }
    if meta.len() > MAX_PACK_BYTES {
        return Err("El paquete supera 2 GB".to_string());
    }
    let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("ZIP inválido: {e}"))?;
    if archive.len() > MAX_ENTRIES {
        return Err("El paquete tiene demasiadas entradas".to_string());
    }

    let mut mods = 0usize;
    let mut info: Option<serde_json::Value> = None;
    let mut icon: Option<Vec<u8>> = None;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        if name.starts_with("mods/") && name.to_lowercase().ends_with(".jar") {
            mods += 1;
        } else if name == "pack-info.json" {
            if entry.size() > MAX_MANIFEST_BYTES {
                return Err("pack-info.json es demasiado grande".to_string());
            }
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            info = serde_json::from_slice(&buf).ok();
        } else if name == "icon.png" {
            if entry.size() as usize > MAX_ICON_BYTES {
                return Err("El icono supera 1 MB".to_string());
            }
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            icon = Some(buf);
        }
    }

    let name = zip_pack_info(info.as_ref(), "name").unwrap_or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Modpack")
            .to_string()
    });
    Ok(OblabPackInfo {
        format: "zip".to_string(),
        name,
        version: zip_pack_info(info.as_ref(), "version"),
        summary: zip_pack_info(info.as_ref(), "summary"),
        minecraft: zip_pack_info(info.as_ref(), "minecraft").unwrap_or_default(),
        loader: zip_pack_info(info.as_ref(), "loader").unwrap_or_default(),
        loader_version: zip_pack_info(info.as_ref(), "loader_version"),
        mods,
        icon: icon.as_deref().and_then(base64_png),
    })
}

// ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ ExportaciÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬

/// Exporta una instancia a `.oblab`, `.mrpack` o `.zip` genérico.
#[allow(clippy::too_many_arguments)]
pub async fn export_pack(
    paths: &Paths,
    instance: &str,
    name: &str,
    version: Option<String>,
    summary: Option<String>,
    icon_data_url: Option<&str>,
    selected: &[String],
    format: &str,
    dest: &Path,
) -> Result<OblabExportResult, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("El nombre del modpack no puede estar vacÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â­o".to_string());
    }
    let format = format.to_lowercase();
    if format != "oblab" && format != "mrpack" && format != "zip" {
        return Err("Formato no soportado".to_string());
    }
    let expected_ext = format!("{format}");
    if dest
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case(&expected_ext))
        != Some(true)
    {
        return Err(format!("El archivo debe tener extensiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n .{expected_ext}"));
    }

    let dir = paths.instance_dir(instance)?;
    let profiles = crate::read_json_list::<Profile>(&paths.profiles_file())?;
    let profile = profiles
        .iter()
        .find(|p| {
            p.id.as_deref() == Some(instance)
                || (instance == "legacy" && p.id.is_none())
        })
        .ok_or_else(|| format!("No existe la instancia {instance}"))?;

    let mods_entries = content::read_index(&dir, "mods")?;
    let all_files = list_mod_files(&dir)?;
    let wanted: HashSet<String> = selected.iter().cloned().collect();
    let mut chosen: Vec<(String, Option<ContentEntry>, PathBuf, u64)> = Vec::new();
    let mut skipped = Vec::new();
    for filename in &all_files {
        if !wanted.contains(filename) {
            continue;
        }
        if safe_filename(filename).is_err() {
            skipped.push(filename.clone());
            continue;
        }
        let path = dir.join("mods").join(filename);
        let size = match fs::metadata(&path) {
            Ok(m) if m.is_file() => m.len(),
            _ => {
                skipped.push(filename.clone());
                continue;
            }
        };
        chosen.push((
            filename.clone(),
            entry_for(&mods_entries, filename).cloned(),
            path,
            size,
        ));
    }
    if chosen.is_empty() {
        return Err("SeleccionÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡ al menos un mod para exportar".to_string());
    }

    let overrides = collect_overrides(&dir)?;
    let icon = decode_icon(icon_data_url)?;
    let loader = profile
        .loader
        .clone()
        .filter(|l| !l.trim().is_empty())
        .unwrap_or_else(|| "Vanilla".to_string());
    let loader_version = if loader == "Vanilla" {
        None
    } else if profile.loader_version.is_some() {
        profile.loader_version.clone()
    } else {
        tauri::async_runtime::spawn_blocking({
            let loader = loader.clone();
            let mc = profile.version.clone();
            move || loader_version::resolve_loader_version(&loader, &mc)
        })
        .await
        .map_err(|e| e.to_string())??
    };

    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let tmp = dest.with_extension(format!("{format}.part"));
    let _ = fs::remove_file(&tmp);

    let result = match format.as_str() {
        "oblab" => write_oblab(
            &tmp,
            name,
            version.as_deref(),
            summary.as_deref(),
            &loader,
            loader_version.as_deref(),
            profile.version.as_str(),
            icon.as_deref(),
            &chosen,
            &overrides,
            &dir,
        ),
        "mrpack" => write_mrpack(
            &tmp,
            name,
            version.as_deref(),
            summary.as_deref(),
            &loader,
            loader_version.as_deref(),
            profile.version.as_str(),
            icon.as_deref(),
            &chosen,
            &overrides,
            &dir,
        )
        .await,
        "zip" => write_zip(
            &tmp,
            name,
            version.as_deref(),
            summary.as_deref(),
            &loader,
            loader_version.as_deref(),
            profile.version.as_str(),
            icon.as_deref(),
            &chosen,
            &overrides,
            &dir,
        ),
        _ => unreachable!(),
    };

    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if dest.exists() {
        fs::remove_file(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    }
    fs::rename(&tmp, dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let bytes = fs::metadata(dest).map(|m| m.len()).unwrap_or(0);

    Ok(OblabExportResult {
        path: dest.to_string_lossy().to_string(),
        format,
        mods: chosen.len(),
        embedded: chosen.len(),
        skipped,
        bytes,
    })
}

/// ZIP genérico: `mods/` + los overrides en la raíz + `pack-info.json` e ícono.
/// Es el formato "a mano": descomprimido sobre `.minecraft` deja la instancia jugable.
#[allow(clippy::too_many_arguments)]
fn write_zip(
    dest: &Path,
    name: &str,
    version: Option<&str>,
    summary: Option<&str>,
    loader: &str,
    loader_version: Option<&str>,
    minecraft: &str,
    icon: Option<&[u8]>,
    mods: &[(String, Option<ContentEntry>, PathBuf, u64)],
    overrides: &[(PathBuf, u64)],
    instance_dir: &Path,
) -> Result<(), String> {
    let file = fs::File::create(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let mut total: u64 = 0;
    for (filename, _entry, path, size) in mods {
        let real = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if real != *size {
            return Err(format!("El archivo {filename} cambió mientras se exportaba"));
        }
        total = total.saturating_add(real);
        if total > MAX_PACK_BYTES {
            return Err("El modpack supera 2 GB".to_string());
        }
        zip.start_file(format!("mods/{filename}"), opts)
            .map_err(|e| e.to_string())?;
        let mut f = fs::File::open(path).map_err(|e| e.to_string())?;
        std::io::copy(&mut f, &mut zip).map_err(|e| e.to_string())?;
    }

    for (rel, _size) in overrides {
        let full = instance_dir.join(rel);
        let entry_name = rel.to_string_lossy().replace('\\', "/");
        zip.start_file(entry_name, opts)
            .map_err(|e| e.to_string())?;
        let mut f = fs::File::open(&full).map_err(|e| e.to_string())?;
        std::io::copy(&mut f, &mut zip).map_err(|e| e.to_string())?;
    }

    let info = serde_json::json!({
        "name": name,
        "version": version,
        "summary": summary,
        "loader": loader,
        "loader_version": loader_version,
        "minecraft": minecraft,
    });
    zip.start_file("pack-info.json", opts)
        .map_err(|e| e.to_string())?;
    zip.write_all(serde_json::to_string_pretty(&info).map_err(|e| e.to_string())?.as_bytes())
        .map_err(|e| e.to_string())?;

    if let Some(icon) = icon {
        zip.start_file("icon.png", opts).map_err(|e| e.to_string())?;
        zip.write_all(icon).map_err(|e| e.to_string())?;
    }

    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write_oblab(
    dest: &Path,
    name: &str,
    version: Option<&str>,
    summary: Option<&str>,
    loader: &str,
    loader_version: Option<&str>,
    minecraft: &str,
    icon: Option<&[u8]>,
    mods: &[(String, Option<ContentEntry>, PathBuf, u64)],
    overrides: &[(PathBuf, u64)],
    instance_dir: &Path,
) -> Result<(), String> {
    let mut manifest_mods = Vec::new();
    let mut total: u64 = 0;
    for (filename, entry, path, size) in mods {
        let (sha1, sha512, real_size) = hash_file(path)?;
        if real_size != *size {
            return Err(format!("El archivo {filename} cambiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³ mientras se exportaba"));
        }
        total = total.saturating_add(real_size);
        if total > MAX_PACK_BYTES {
            return Err("El modpack supera 2 GB".to_string());
        }
        manifest_mods.push(OblabManifestMod {
            filename: filename.clone(),
            name: mod_name(entry.as_ref(), filename),
            slug: entry.as_ref().map(|e| e.slug.clone()),
            project_id: entry.as_ref().and_then(|e| e.project_id.clone()),
            version_id: entry.as_ref().map(|e| e.version_id.clone()),
            sha1: Some(sha1),
            sha512: Some(sha512),
            size: Some(real_size),
            download_url: None,
            icon_url: entry.as_ref().and_then(|e| e.icon_url.clone()),
            embedded: Some(format!("mods/{filename}")),
        });
    }

    let manifest = OblabManifest {
        format: OBLAB_FORMAT.to_string(),
        format_version: OBLAB_FORMAT_VERSION,
        name: name.to_string(),
        version: version.map(str::to_string),
        summary: summary.map(str::to_string),
        minecraft: minecraft.to_string(),
        loader: loader.to_string(),
        loader_version: loader_version.map(str::to_string),
        icon: icon.map(|_| "icon.png".to_string()),
        created_at: Some(now_secs()),
        mods: manifest_mods,
    };

    let file = fs::File::create(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let mut zip = ZipWriter::new(file);
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let json = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    zip.start_file("oblab.json", deflated)
        .map_err(|e| e.to_string())?;
    zip.write_all(&json).map_err(|e| e.to_string())?;

    if let Some(icon) = icon {
        zip.start_file("icon.png", deflated)
            .map_err(|e| e.to_string())?;
        zip.write_all(icon).map_err(|e| e.to_string())?;
    }

    for (filename, _, path, _) in mods {
        zip.start_file(format!("mods/{filename}"), stored)
            .map_err(|e| e.to_string())?;
        let mut f = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        std::io::copy(&mut f, &mut zip).map_err(|e| e.to_string())?;
    }

    for (rel, _) in overrides {
        let src = instance_dir.join(rel);
        let name = rel.to_string_lossy().replace('\\', "/");
        zip.start_file(format!("overrides/{name}"), deflated)
            .map_err(|e| e.to_string())?;
        let mut f = fs::File::open(&src).map_err(|e| format!("{}: {e}", src.display()))?;
        std::io::copy(&mut f, &mut zip).map_err(|e| e.to_string())?;
    }

    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn write_mrpack(
    dest: &Path,
    name: &str,
    version: Option<&str>,
    summary: Option<&str>,
    loader: &str,
    loader_version: Option<&str>,
    minecraft: &str,
    icon: Option<&[u8]>,
    mods: &[(String, Option<ContentEntry>, PathBuf, u64)],
    overrides: &[(PathBuf, u64)],
    instance_dir: &Path,
) -> Result<(), String> {
    // Metadatos de versiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n de Modrinth para los mods remotos.
    let client = crate::http()?;
    let mut meta: HashMap<String, serde_json::Value> = HashMap::new();
    for (_, entry, _, _) in mods {
        let Some(e) = entry else { continue };
        if !is_remote(e) {
            continue;
        }
        if meta.contains_key(&e.version_id) {
            continue;
        }
        let url = format!("https://api.modrinth.com/v2/version/{}", e.version_id);
        if let Ok(resp) = client.get(&url).send().await
            && let Ok(resp) = resp.error_for_status()
            && let Ok(json) = resp.json::<serde_json::Value>().await
        {
            meta.insert(e.version_id.clone(), json);
        }
    }

    let mut files_json = Vec::new();
    let mut local_overrides: Vec<(String, PathBuf)> = Vec::new();
    for (filename, entry, path, _) in mods {
        let mut added = false;
        if let Some(e) = entry
            && is_remote(e)
            && let Some(v) = meta.get(&e.version_id)
            && let Some(target) = target_from_version_json(v)
            && target.filename.eq_ignore_ascii_case(filename)
            && validate_download_url(&target.download_url).is_ok()
        {
            files_json.push(serde_json::json!({
                "path": format!("mods/{filename}"),
                "hashes": {
                    "sha1": target.sha1,
                    "sha512": target.sha512.clone().unwrap_or_default(),
                },
                "env": {"client": "required", "server": "required"},
                "downloads": [target.download_url],
                "fileSize": target.size.unwrap_or(0),
            }));
            added = true;
        }
        if !added {
            local_overrides.push((format!("mods/{filename}"), path.clone()));
        }
    }

    let mut dependencies = serde_json::Map::new();
    dependencies.insert(
        "minecraft".to_string(),
        serde_json::Value::String(minecraft.to_string()),
    );
    match loader {
        "Fabric" => {
            if let Some(v) = loader_version {
                dependencies.insert(
                    "fabric-loader".to_string(),
                    serde_json::Value::String(v.to_string()),
                );
            }
        }
        "Forge" => {
            if let Some(v) = loader_version {
                dependencies.insert(
                    "forge".to_string(),
                    serde_json::Value::String(v.to_string()),
                );
            }
        }
        _ => {}
    }

    let index = serde_json::json!({
        "formatVersion": 1,
        "game": "minecraft",
        "versionId": version.unwrap_or("1.0.0"),
        "name": name,
        "summary": summary.unwrap_or(""),
        "files": files_json,
        "dependencies": dependencies,
    });

    let file = fs::File::create(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let mut zip = ZipWriter::new(file);
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    zip.start_file("modrinth.index.json", deflated)
        .map_err(|e| e.to_string())?;
    zip.write_all(&serde_json::to_vec_pretty(&index).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;

    if let Some(icon) = icon {
        zip.start_file("icon.png", deflated)
            .map_err(|e| e.to_string())?;
        zip.write_all(icon).map_err(|e| e.to_string())?;
    }

    for (rel, src) in &local_overrides {
        zip.start_file(format!("overrides/{rel}"), stored)
            .map_err(|e| e.to_string())?;
        let mut f = fs::File::open(src).map_err(|e| format!("{}: {e}", src.display()))?;
        std::io::copy(&mut f, &mut zip).map_err(|e| e.to_string())?;
    }
    for (rel, _) in overrides {
        let src = instance_dir.join(rel);
        let name = rel.to_string_lossy().replace('\\', "/");
        zip.start_file(format!("overrides/{name}"), deflated)
            .map_err(|e| e.to_string())?;
        let mut f = fs::File::open(&src).map_err(|e| format!("{}: {e}", src.display()))?;
        std::io::copy(&mut f, &mut zip).map_err(|e| e.to_string())?;
    }

    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

// ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ Actualizaciones ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬

/// Elige la mejor versiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n compatible de una lista de versiones de Modrinth.
/// FunciÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n pura para poder probarla sin red.
fn select_version<'a>(
    versions: &'a [serde_json::Value],
    mc: &str,
    loader: &str,
) -> Option<&'a serde_json::Value> {
    let mut best: Option<(&serde_json::Value, u8, String)> = None;
    for v in versions {
        let game_ok = v
            .get("game_versions")
            .and_then(|g| g.as_array())
            .map(|arr| arr.iter().any(|x| x.as_str() == Some(mc)))
            .unwrap_or(false);
        if !game_ok {
            continue;
        }
        if loader != "Vanilla" {
            let loader_ok = v
                .get("loaders")
                .and_then(|g| g.as_array())
                .map(|arr| {
                    arr.iter()
                        .any(|x| x.as_str().map(|s| s.eq_ignore_ascii_case(loader)).unwrap_or(false))
                })
                .unwrap_or(false);
            if !loader_ok {
                continue;
            }
        }
        let has_file = v
            .get("files")
            .and_then(|f| f.as_array())
            .map(|f| !f.is_empty())
            .unwrap_or(false);
        if !has_file {
            continue;
        }
        let kind = v
            .get("version_type")
            .and_then(|t| t.as_str())
            .unwrap_or("release");
        let rank = match kind {
            "release" => 3,
            "beta" => 2,
            _ => 1,
        };
        let date = v
            .get("date_published")
            .and_then(|d| d.as_str())
            .unwrap_or("")
            .to_string();
        let better = match &best {
            None => true,
            Some((_, r, d)) => rank > *r || (rank == *r && date > *d),
        };
        if better {
            best = Some((v, rank, date));
        }
    }
    best.map(|(v, _, _)| v)
}

/// Extrae la informaciÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n de descarga de una versiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n de Modrinth.
fn dependencies_from_json(v: &serde_json::Value) -> Vec<OblabDependency> {
    v.get("dependencies")
        .and_then(|d| d.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|d| {
                    let project_id = d.get("project_id").and_then(|x| x.as_str()).map(str::to_string);
                    let version_id = d.get("version_id").and_then(|x| x.as_str()).map(str::to_string);
                    let file_name = d.get("file_name").and_then(|x| x.as_str()).map(str::to_string);
                    if project_id.is_none() && version_id.is_none() { return None; }
                    Some(OblabDependency {
                        project_id,
                        version_id,
                        file_name,
                        dependency_type: d
                            .get("dependency_type")
                            .and_then(|x| x.as_str())
                            .unwrap_or("required")
                            .to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}


fn target_from_version_json(v: &serde_json::Value) -> Option<OblabTarget> {
    let version_id = v.get("id").and_then(|x| x.as_str())?.to_string();
    let files = v.get("files").and_then(|f| f.as_array())?;
    let file = files
        .iter()
        .find(|f| f.get("primary").and_then(|p| p.as_bool()).unwrap_or(false))
        .or_else(|| files.first())?;
    let filename = file.get("filename").and_then(|x| x.as_str())?.to_string();
    safe_filename(&filename).ok()?;
    let download_url = file.get("url").and_then(|x| x.as_str())?.to_string();
    validate_download_url(&download_url).ok()?;
    let sha1 = file
        .get("hashes")
        .and_then(|h| h.get("sha1"))
        .and_then(|x| x.as_str())?
        .to_string();
    let sha512 = file
        .get("hashes")
        .and_then(|h| h.get("sha512"))
        .and_then(|x| x.as_str())
        .map(str::to_string);
    let size = file.get("size").and_then(|x| x.as_u64());
    Some(OblabTarget {
        version_id,
        version_number: v
            .get("version_number")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        filename,
        download_url,
        sha1,
        sha512,
        size,
        game_versions: v
            .get("game_versions")
            .and_then(|g| g.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default(),
        loaders: v
            .get("loaders")
            .and_then(|g| g.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default(),
        version_type: v
            .get("version_type")
            .and_then(|x| x.as_str())
            .unwrap_or("release")
            .to_string(),
        dependencies: dependencies_from_json(v),
    })
}

fn loader_facet(loader: &str) -> Option<String> {
    match loader {
        "Fabric" => Some("[\"fabric\"]".to_string()),
        "Forge" => Some("[\"forge\"]".to_string()),
        "NeoForge" => Some("[\"neoforge\"]".to_string()),
        "Quilt" => Some("[\"quilt\"]".to_string()),
        _ => None,
    }
}

/// Consulta Modrinth y arma el plan de actualizaciÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n de una instancia.
/// Resuelve dependencias required de las versiones elegidas. Si un mod del plan
/// tiene una dependencia obligatoria con version concreta, ajusta ese mod del
/// Comprueba que una versiÃ³n descargada sirva para el MC y loader destino.
/// Las dependencias de Modrinth suelen apuntar a una versiÃ³n concreta de otro
/// juego: forzarla sin validar mezcla jars de versiones distintas.
fn target_matches(target: &OblabTarget, mc: &str, loader: &str) -> bool {
    let game_ok = target.game_versions.iter().any(|v| v == mc);
    let loader_ok = loader == "Vanilla"
        || target.loaders.iter().any(|l| l.eq_ignore_ascii_case(loader));
    game_ok && loader_ok
}

/// Resuelve dependencias required de las versiones elegidas. Si un mod del plan
/// tiene una dependencia obligatoria con versiÃ³n concreta, ajusta ese mod del
/// plan (o lo agrega si falta) para que el conjunto sea compatible.
async fn resolve_dependencies(
    client: &reqwest::Client,
    items: &mut Vec<OblabUpdateItem>,
    target_mc: &str,
    target_loader: &str,
) {
    for _round in 0..4 {
        let snapshot: Vec<(usize, Vec<OblabDependency>)> = items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| it.target.as_ref().map(|t| (i, t.dependencies.clone())))
            .collect();
        let mut added: Vec<OblabUpdateItem> = Vec::new();
        let mut changed = false;

        for (i, deps) in snapshot {
            let parent_name = items[i].name.clone();
            for dep in deps {
                if dep.dependency_type != "required" { continue; }
                let Some(ver_id) = dep.version_id.as_deref() else { continue; };

                let find_idx = items.iter().position(|it| {
                    (dep.project_id.is_some() && it.project_id.as_deref() == dep.project_id.as_deref())
                        || it.current_version_id.as_deref() == Some(ver_id)
                        || it.slug.as_deref() == dep.project_id.as_deref()
                });

                if let Some(j) = find_idx {
                    let already = items[j].target.as_ref().map(|t| t.version_id.as_str()) == Some(ver_id);
                    if !already {
                        if let Some((_, target)) = fetch_version(client, ver_id).await {
                            if !target_matches(&target, target_mc, target_loader) {
                                items[i].reason = Some(format!(
                                    "La dependencia de {parent_name} no tiene versiÃ³n compatible con {target_mc} y {target_loader}"
                                ));
                                continue;
                            }
                            items[j].target = Some(target);
                            items[j].status = "update".to_string();
                            items[j].reason = Some(format!("VersiÃ³n ajustada por dependencia de {parent_name}"));
                            changed = true;
                        }
                    }
                } else {
                    let duplicate = items.iter().any(|it| {
                        dep.project_id.is_some() && it.project_id.as_deref() == dep.project_id.as_deref()
                    }) || added.iter().any(|it| {
                        dep.project_id.is_some() && it.project_id.as_deref() == dep.project_id.as_deref()
                    });
                    if duplicate { continue; }
                    if let Some((_, target)) = fetch_version(client, ver_id).await {
                        if !target_matches(&target, target_mc, target_loader) { continue; }
                        let name = dep.file_name.clone().unwrap_or_else(|| ver_id.to_string());
                        added.push(OblabUpdateItem {
                            filename: target.filename.clone(),
                            name,
                            slug: dep.project_id.clone(),
                            project_id: dep.project_id.clone(),
                            current_version_id: None,
                            icon_url: None,
                            status: "update".to_string(),
                            target: Some(target),
                            reason: Some(format!("Dependencia requerida por {parent_name}")),
                        });
                        changed = true;
                    }
                }
            }
        }
        items.extend(added);
        if !changed { break; }
    }
}



/// Descarga una versiÃ³n concreta de Modrinth por id.
async fn fetch_version(client: &reqwest::Client, version_id: &str) -> Option<(serde_json::Value, OblabTarget)> {
    let url = format!("https://api.modrinth.com/v2/version/{version_id}");
    let resp = client
        .get(&url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .ok()?;
    let json: serde_json::Value = resp.json().await.ok()?;
    let target = target_from_version_json(&json)?;
    Some((json, target))
}


pub async fn check_updates(
    paths: &Paths,
    instance: &str,
    target_mc: &str,
    target_loader: &str,
) -> Result<OblabUpdatePlan, String> {
    crate::check_mc_version(target_mc)?;
    if !loader_version::SUPPORTED_LOADERS.contains(&target_loader) {
        return Err(format!("Loader no soportado: {target_loader}"));
    }
    if target_loader == "NeoForge" || target_loader == "Quilt" {
        return Err(format!(
            "El loader {target_loader} no tiene instalador en esta versiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n de Obsidia"
        ));
    }
    let _ = paths.instance_dir(instance)?; // valida que exista
    let profiles = crate::read_json_list::<Profile>(&paths.profiles_file())?;
    let profile = profiles
        .iter()
        .find(|p| p.id.as_deref() == Some(instance) || (instance == "legacy" && p.id.is_none()))
        .ok_or_else(|| format!("No existe la instancia {instance}"))?;
    let mods = instance_mods(paths, instance)?;
    let client = crate::http()?;
    let mut items = Vec::new();

    for m in mods {
        let mut item = OblabUpdateItem {
            filename: m.filename.clone(),
            name: m.name.clone(),
            slug: m.slug.clone(),
            project_id: m.project_id.clone(),
            current_version_id: m.version_id.clone(),
            icon_url: m.icon_url.clone(),
            status: "local".to_string(),
            target: None,
            reason: None,
        };
        let key = m
            .project_id
            .clone()
            .or_else(|| m.slug.clone())
            .filter(|s| !s.trim().is_empty() && !s.starts_with("local:"));
        let Some(key) = key else {
            item.reason = Some("Archivo local sin proyecto de Modrinth".to_string());
            items.push(item);
            continue;
        };
        if !m.remote && m.version_id.is_none() {
            // Puede ser un archivo local con slug de Modrinth: se intenta igual.
        }

        let mut req = client.get(format!("https://api.modrinth.com/v2/project/{key}/version"));
        req = req.query(&[("game_versions", format!("[\"{target_mc}\"]"))]);
        if let Some(loaders) = loader_facet(target_loader) {
            req = req.query(&[("loaders", loaders)]);
        }
        let resp = req.send().await;
        let versions: Vec<serde_json::Value> = match resp {
            Ok(r) => match r.error_for_status() {
                Ok(r) => match r.json().await {
                    Ok(v) => v,
                    Err(e) => {
                        item.status = "error".to_string();
                        item.reason = Some(format!("Respuesta invÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡lida de Modrinth: {e}"));
                        items.push(item);
                        continue;
                    }
                },
                Err(e) => {
                    item.status = "error".to_string();
                    item.reason = Some(format!("Modrinth respondiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³ con error: {e}"));
                    items.push(item);
                    continue;
                }
            },
            Err(e) => {
                item.status = "error".to_string();
                item.reason = Some(format!("No se pudo consultar Modrinth: {e}"));
                items.push(item);
                continue;
            }
        };

        let Some(chosen) = select_version(&versions, target_mc, target_loader) else {
            item.status = "unavailable".to_string();
            item.reason = Some(format!(
                "No hay versiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n compatible con Minecraft {target_mc} y {target_loader}"
            ));
            items.push(item);
            continue;
        };
        let Some(target) = target_from_version_json(chosen) else {
            item.status = "error".to_string();
            item.reason = Some("La versiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n encontrada no tiene un archivo descargable vÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡lido".to_string());
            items.push(item);
            continue;
        };
        let same = m
            .version_id
            .as_deref()
            .map(|v| v == target.version_id)
            .unwrap_or(false);
        if same {
            item.status = "up_to_date".to_string();
        } else {
            item.status = "update".to_string();
            item.target = Some(target);
        }
        items.push(item);
    }

    // Ajustamos dependencias required para que el conjunto sea compatible.
    resolve_dependencies(&client, &mut items, target_mc, target_loader).await;
    let updates = items.iter().filter(|i| i.status == "update").count();
    let up_to_date = items.iter().filter(|i| i.status == "up_to_date").count();
    let unavailable = items
        .iter()
        .filter(|i| i.status == "unavailable" || i.status == "error")
        .count();
    let local = items.iter().filter(|i| i.status == "local").count();

    Ok(OblabUpdatePlan {
        instance: instance.to_string(),
        name: profile.name.clone(),
        current_mc: profile.version.clone(),
        current_loader: profile
            .loader
            .clone()
            .unwrap_or_else(|| "Vanilla".to_string()),
        target_mc: target_mc.to_string(),
        target_loader: target_loader.to_string(),
        items,
        updates,
        up_to_date,
        unavailable,
        local,
    })
}

/// Copia `mods/` y `.obsidia/mods.json` a `obsidia/backups/<instancia>/<timestamp>/`
/// antes de actualizar una instancia in-place. Si algo falla, la actualización
/// no debe continuar: es preferible no tocar nada que actualizar sin respaldo.
fn backup_before_update(paths: &Paths, instance: &str, dir: &Path) -> Result<PathBuf, String> {
    let base = paths.obsidia.join("backups").join(instance);
    fs::create_dir_all(&base).map_err(|e| format!("{}: {e}", base.display()))?;
    let stamp = now_secs();
    let mut dest = base.join(&stamp);
    let mut suffix = 1u32;
    while dest.exists() {
        dest = base.join(format!("{stamp}-{suffix}"));
        suffix += 1;
        if suffix > 1000 {
            return Err("No se pudo generar una carpeta de respaldo única".to_string());
        }
    }
    fs::create_dir_all(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;

    let mods = dir.join("mods");
    if mods.exists() {
        copy_dir_plain(&mods, &dest.join("mods"))?;
    }
    let index = dir.join(".obsidia").join("mods.json");
    if index.exists() {
        let target = dest.join(".obsidia").join("mods.json");
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        fs::copy(&index, &target)
            .map_err(|e| format!("{} -> {}: {e}", index.display(), target.display()))?;
    }
    Ok(dest)
}

/// Copia recursiva que nunca sigue junctions ni symlinks.
fn copy_dir_plain(src: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    for entry in fs::read_dir(src).map_err(|e| format!("{}: {e}", src.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if crate::paths::is_reparse_meta(&meta) {
            continue;
        }
        let target = dest.join(entry.file_name());
        if meta.is_dir() {
            copy_dir_plain(&path, &target)?;
        } else if meta.is_file() {
            fs::copy(&path, &target)
                .map_err(|e| format!("{} -> {}: {e}", path.display(), target.display()))?;
        }
    }
    Ok(())
}

/// Aplica un plan de actualizaciÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n: crea una instancia nueva o actualiza la
/// existente. `selected` contiene los nombres de archivo que el usuario decidiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³
/// incluir.
#[allow(clippy::too_many_arguments)]
pub async fn apply_update(
    app: &tauri::AppHandle,
    paths: &Paths,
    instance: &str,
    target_mc: &str,
    target_loader: &str,
    selected: &[String],
    _mode: &str,
    _new_name: Option<&str>,
    _icon_data_url: Option<&str>,
) -> Result<String, String> {
    //Analizamos contra la version/cargador destino para saber que mods tienen
    // version compatible. El plan NO crea nada: solo decide que jars se
    // reemplazan dentro de esta misma instancia.
    let plan = check_updates(paths, instance, target_mc, target_loader).await?;
    let selected: HashSet<String> = selected.iter().cloned().collect();
    if selected.is_empty() {
        return Err("SeleccionÃƒÂ¡ al menos un mod".to_string());
    }
    let by_name: HashMap<String, &OblabUpdateItem> =
        plan.items.iter().map(|i| (i.filename.clone(), i)).collect();
    for name in &selected {
        if !by_name.contains_key(name) {
            return Err(format!("El mod {name} no pertenece a la instancia"));
        }
    }

    let dir = paths.instance_dir(instance)?;
    // Respaldo obligatorio antes de tocar la instancia. `apply_update` siempre
    // opera in-place (el modo "new" no está implementado en esta función), así
    // que se respalda antes de cualquier cambio, sea cual sea el modo pedido.
    let backup = backup_before_update(paths, instance, &dir)?;
    let profiles = crate::read_json_list::<Profile>(&paths.profiles_file())?;
    let mut profile = profiles
        .iter()
        .find(|p| p.id.as_deref() == Some(instance) || (instance == "legacy" && p.id.is_none()))
        .ok_or_else(|| format!("No existe la instancia {instance}"))?
        .clone();

    //La version y el cargador del perfil SI cambian: para eso sirve actualizar.
    // El launcher prepara/instala el loader al presionar Jugar, asi que Oblab
    // no llama al instalador aqui (evita el error de Fabric).
    profile.version = target_mc.to_string();
    profile.loader = Some(target_loader.to_string());
    profile.loader_version = if target_loader == "Vanilla" {
        None
    } else {
        tauri::async_runtime::spawn_blocking({
            let loader = target_loader.to_string();
            let mc = target_mc.to_string();
            move || loader_version::resolve_loader_version(&loader, &mc)
        })
        .await
        .ok()
        .and_then(|r| r.ok())
        .flatten()
    };
    instances::update_instance(paths, instance.to_string(), profile)?;

    // Guardamos el indice anterior para poder borrar jars viejos aunque el slug
    // haya cambiado (por ejemplo en mods instalados desde .mrpack).
    let old_entries = content::read_index(&dir, "mods")?;
    let mut items = Vec::new();
    let mut temp_files = Vec::new();
    let temp_dir = dir.join(".obsidia").join(".oblab-temp");
    fs::create_dir_all(&temp_dir).map_err(|e| e.to_string())?;

    for filename in &selected {
        let item = by_name[filename];
        let old_path = dir.join("mods").join(filename);
        let (source, sha1, target_meta) = match (&item.target, item.status.as_str()) {
            (Some(target), "update") => {
                let (bytes, hash) = crate::download_with_progress(
                    &crate::http()?,
                    &target.download_url,
                    Some(&target.sha1),
                    app,
                    &item.name,
                    instance,
                )
                .await?;
                let temp = temp_dir.join(format!("dl-{}", target.filename));
                fs::write(&temp, &bytes).map_err(|e| e.to_string())?;
                temp_files.push(temp.clone());
                (temp, hash, Some(target.clone()))
            }
            _ => {
                // Mod sin version nueva (o "Mantener igual"): se deja el jar
                // actual sin tocarlo, solo se reindexa.
                if !old_path.exists() {
                    continue;
                }
                let (sha1, _, _) = hash_file(&old_path)?;
                (old_path.clone(), sha1, None)
            }
        };

        let entry = match &target_meta {
            Some(target) => ContentEntry {
                slug: item
                    .slug
                    .clone()
                    .filter(|s| !s.starts_with("local:"))
                    .unwrap_or_else(|| item.filename.clone()),
                project_id: item.project_id.clone(),
                version_id: target.version_id.clone(),
                filename: target.filename.clone(),
                sha1: Some(sha1.clone()),
                loader: Some(target_loader.to_string()),
                mc_version: Some(target_mc.to_string()),
                icon_url: item.icon_url.clone(),
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
            None => {
                let entries = content::read_index(&dir, "mods")?;
                let old = entry_for(&entries, filename);
                ContentEntry {
                    slug: old
                        .map(|e| e.slug.clone())
                        .unwrap_or_else(|| format!("local:{filename}")),
                    project_id: old.and_then(|e| e.project_id.clone()),
                    version_id: old
                        .map(|e| e.version_id.clone())
                        .unwrap_or_else(|| "unknown".to_string()),
                    filename: filename.clone(),
                    sha1: Some(sha1),
                    loader: old.and_then(|e| e.loader.clone()),
                    mc_version: old.and_then(|e| e.mc_version.clone()),
                    icon_url: old.and_then(|e| e.icon_url.clone()),
                    source: old
                        .map(|e| e.source.clone())
                        .unwrap_or_else(|| "local".to_string()),
                    managed_by_obsidia: true,
                }
            }
        };
        items.push(fsx::BatchItem {
            dest: dir.join("mods").join(&entry.filename),
            bytes: Vec::new(),
            expected_sha1: Some(entry.sha1.clone().unwrap_or_default()),
            source_file: Some(source),
            entry,
        });
    }

    if !items.is_empty() {
        let cancelled = AtomicBool::new(false);
        if let Err(e) = fsx::apply_batch_transactional(
            &dir,
            "mods",
            &dir.join("mods"),
            items,
            &cancelled,
        ) {
            for f in &temp_files {
                let _ = fs::remove_file(f);
            }
            return Err(format!(
                "No se pudo aplicar la actualizaciÃƒÂ³n: {e}. El respaldo quedó en {}",
                backup.display()
            ));
        }
    }

    // Borrado explicito del jar anterior: apply_batch_transactional solo lo
    // hace cuando el slug coincide exactamente. Aqui comparamos tambien por
    // project_id y por nombre base para no dejar dos versiones del mismo mod.
    for filename in &selected {
        let item = by_name[filename];
        let desired = content::read_index(&dir, "mods")
            .ok()
            .and_then(|entries| entries.iter().find(|e| e.filename == *filename || e.project_id.as_deref() == item.project_id.as_deref()).cloned());
        let desired_name = desired.as_ref().map(|e| e.filename.clone()).unwrap_or_else(|| filename.clone());
        let base = desired_name.trim_end_matches(".jar").trim_end_matches(".JAR").to_lowercase();
        for old in &old_entries {
            if old.filename == desired_name { continue; }
            let same_project = item.project_id.is_some()
                && old.project_id.as_deref() == item.project_id.as_deref();
            let same_base = old.filename.trim_end_matches(".jar").trim_end_matches(".JAR").to_lowercase() == base;
            if (same_project || same_base) && old.managed_by_obsidia {
                let old_path = dir.join("mods").join(&old.filename);
                if old_path.exists() {
                    let _ = fs::remove_file(&old_path);
                }
            }
        }
    }


    for f in &temp_files {
        let _ = fs::remove_file(f);
    }
    let _ = fs::remove_dir(&temp_dir);

    Ok(instance.to_string())
}


// ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ ImportaciÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬

/// Estructura leÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â­da de un `.oblab`.
struct OblabPack {
    manifest: OblabManifest,
    icon: Option<Vec<u8>>,
    source: PathBuf,
}

/// Lee y valida un `.oblab` (manifiesto, lÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â­mites y nombres).
fn read_oblab(path: &Path) -> Result<OblabPack, String> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} no es un archivo", path.display()));
    }
    if meta.len() > MAX_PACK_BYTES {
        return Err("El paquete supera 2 GB".to_string());
    }
    let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("ZIP invÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡lido: {e}"))?;
    if archive.len() > MAX_ENTRIES {
        return Err("El paquete tiene demasiadas entradas".to_string());
    }

    let mut manifest_bytes = None;
    let mut icon = None;
    let mut total = 0u64;
    let mut names: HashSet<String> = HashSet::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        if !entry.is_file() && !entry.is_dir() {
            return Err(format!("Entrada ZIP no admitida: {}", entry.name()));
        }
        total = total.saturating_add(entry.size());
        if total > MAX_PACK_BYTES {
            return Err("El contenido descomprimido supera 2 GB".to_string());
        }
        let name = entry.name().to_string();
        if name.ends_with('/') {
            continue;
        }
        if !names.insert(name.clone()) {
            return Err(format!("Entrada ZIP duplicada: {name}"));
        }
        if name == "oblab.json" {
            if entry.size() > MAX_MANIFEST_BYTES {
                return Err("oblab.json es demasiado grande".to_string());
            }
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            manifest_bytes = Some(buf);
        } else if name == "icon.png" {
            if entry.size() as usize > MAX_ICON_BYTES {
                return Err("El icono supera 1 MB".to_string());
            }
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            icon = Some(buf);
        }
    }

    let bytes = manifest_bytes.ok_or_else(|| "El paquete no contiene oblab.json".to_string())?;
    let manifest: OblabManifest =
        serde_json::from_slice(&bytes).map_err(|e| format!("oblab.json invÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡lido: {e}"))?;
    if manifest.format != OBLAB_FORMAT {
        return Err("El archivo no es un modpack de Obsidia".to_string());
    }
    if manifest.format_version != OBLAB_FORMAT_VERSION {
        return Err(format!(
            "VersiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n de formato no soportada: {}",
            manifest.format_version
        ));
    }
    if manifest.name.trim().is_empty() {
        return Err("El modpack no tiene nombre".to_string());
    }
    crate::check_mc_version(&manifest.minecraft)?;
    if !loader_version::SUPPORTED_LOADERS.contains(&manifest.loader.as_str()) {
        return Err(format!("Loader no soportado: {}", manifest.loader));
    }
    let mut seen = HashSet::new();
    for m in &manifest.mods {
        safe_filename(&m.filename)?;
        if !seen.insert(m.filename.to_lowercase()) {
            return Err(format!("Mod duplicado en el manifiesto: {}", m.filename));
        }
        match (&m.embedded, &m.download_url) {
            (Some(embedded), _) => {
                let expected = format!("mods/{}", m.filename);
                if embedded != &expected {
                    return Err(format!("Ruta embebida invÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡lida para {}", m.filename));
                }
                if !names.contains(embedded) {
                    return Err(format!("Falta {embedded} en el paquete"));
                }
            }
            (None, Some(url)) => {
                validate_download_url(url)?;
                let sha1 = m.sha1.as_deref().unwrap_or("");
                if sha1.len() != 40 || !sha1.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err(format!("El mod {} no tiene SHA1 vÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡lido", m.filename));
                }
            }
            (None, None) => {
                return Err(format!(
                    "El mod {} no estÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡ embebido ni tiene URL de descarga",
                    m.filename
                ));
            }
        }
    }
    Ok(OblabPack {
        manifest,
        icon,
        source: path.to_path_buf(),
    })
}

/// Importa un `.oblab` o `.mrpack` creando una instancia nueva.
pub async fn import_pack(
    app: &tauri::AppHandle,
    paths: &Paths,
    path: &Path,
    instance_name: &str,
) -> Result<String, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "mrpack" => {
            let mr = mrpack::read_mrpack(path)?;
            modpack_manager::install_modpack_orchestrate(
                app.clone(),
                paths,
                &mr,
                path,
                instance_name.to_string(),
                Vec::new(),
            )
            .await
        }
        "oblab" => {
            let pack = read_oblab(path)?;
            if pack.manifest.loader == "NeoForge" || pack.manifest.loader == "Quilt" {
                return Err(format!(
                    "El loader {} no tiene instalador en esta versiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n de Obsidia",
                    pack.manifest.loader
                ));
            }
            let temp_dir = paths.obsidia.join(".oblab-import");
            fs::create_dir_all(&temp_dir).map_err(|e| e.to_string())?;
            let temp_zip = temp_dir.join(format!(
                "{}-{}.mrpack",
                now_secs(),
                std::process::id()
            ));
            let build = convert_oblab_to_mrpack(&pack, &temp_zip);
            if let Err(e) = build {
                let _ = fs::remove_file(&temp_zip);
                return Err(e);
            }
            let mr = match mrpack::read_mrpack(&temp_zip) {
                Ok(m) => m,
                Err(e) => {
                    let _ = fs::remove_file(&temp_zip);
                    return Err(format!("El paquete .oblab no se pudo convertir: {e}"));
                }
            };
            let result = modpack_manager::install_modpack_orchestrate(
                app.clone(),
                paths,
                &mr,
                &temp_zip,
                instance_name.to_string(),
                Vec::new(),
            )
            .await;
            let _ = fs::remove_file(&temp_zip);
            let id = result?;

            // Corregir el ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â­ndice: el motor de .mrpack indexa por ruta, pero el
            // manifiesto .oblab conoce slug, proyecto, versiÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n e icono reales.
            let instance_dir = paths.instance_dir(&id)?;
            fix_imported_index(&instance_dir, &pack.manifest)?;
            if let Some(icon) = &pack.icon {
                let _ = fs::create_dir_all(instance_dir.join(".obsidia"));
                let _ = fs::write(instance_dir.join(".obsidia").join("oblab-icon.png"), icon);
            }
            let _ = fs::create_dir_all(instance_dir.join(".obsidia"));
            let _ = fs::write(
                instance_dir.join(".obsidia").join("oblab.json"),
                serde_json::to_vec_pretty(&pack.manifest).unwrap_or_default(),
            );
            Ok(id)
        }
        "zip" => import_zip(paths, path, instance_name),
        _ => Err("El archivo debe ser .oblab, .mrpack o .zip".to_string()),
    }
}

/// Rol de una entrada dentro de un `.zip` genérico.
enum ZipRole {
    /// Jar de `mods/` con su nombre de archivo ya validado.
    Mod(String),
    /// Override relativo seguro que se escribe en la instancia.
    Override(PathBuf),
    /// Metadatos leídos aparte o entrada ignorada.
    Skip,
}

/// Plan de importación de un `.zip` genérico: metadatos y rol por entrada.
struct ZipImportPlan {
    info: Option<serde_json::Value>,
    info_bytes: Option<Vec<u8>>,
    icon: Option<Vec<u8>>,
    roles: Vec<ZipRole>,
}

/// Recorre el ZIP validando rutas y clasificando cada entrada. No escribe nada.
fn plan_zip_import(archive: &mut ZipArchive<fs::File>) -> Result<ZipImportPlan, String> {
    if archive.len() > MAX_ENTRIES {
        return Err("El paquete tiene demasiadas entradas".to_string());
    }
    let mut plan = ZipImportPlan {
        info: None,
        info_bytes: None,
        icon: None,
        roles: Vec::with_capacity(archive.len()),
    };
    let mut seen: HashSet<String> = HashSet::new();
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        if !entry.is_file() && !entry.is_dir() {
            return Err(format!("Entrada ZIP no admitida: {}", entry.name()));
        }
        let name = entry.name().to_string();
        if entry.is_dir() || name.ends_with('/') {
            plan.roles.push(ZipRole::Skip);
            continue;
        }
        total = total.saturating_add(entry.size());
        if total > MAX_PACK_BYTES {
            return Err("El contenido descomprimido supera 2 GB".to_string());
        }
        if name == "pack-info.json" {
            if entry.size() > MAX_MANIFEST_BYTES {
                return Err("pack-info.json es demasiado grande".to_string());
            }
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            plan.info = serde_json::from_slice(&buf).ok();
            plan.info_bytes = Some(buf);
            plan.roles.push(ZipRole::Skip);
            continue;
        }
        if name == "icon.png" {
            if entry.size() as usize > MAX_ICON_BYTES {
                return Err("El icono supera 1 MB".to_string());
            }
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            plan.icon = Some(buf);
            plan.roles.push(ZipRole::Skip);
            continue;
        }
        if let Some(rest) = name.strip_prefix("mods/") {
            if !rest.to_lowercase().ends_with(".jar") {
                plan.roles.push(ZipRole::Skip);
                continue;
            }
            safe_filename(rest)?;
            if !seen.insert(format!("mods/{}", rest.to_lowercase())) {
                return Err(format!("Entrada ZIP duplicada: {name}"));
            }
            plan.roles.push(ZipRole::Mod(rest.to_string()));
            continue;
        }
        let rel = safe_relative(&name)?;
        let first = rel
            .components()
            .next()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .unwrap_or_default();
        if first.eq_ignore_ascii_case(".obsidia") {
            return Err(format!("Ruta protegida en el ZIP: {name}"));
        }
        if !seen.insert(rel.to_string_lossy().replace('\\', "/").to_lowercase()) {
            return Err(format!("Entrada ZIP duplicada: {name}"));
        }
        plan.roles.push(ZipRole::Override(rel));
    }
    Ok(plan)
}

/// Extrae el plan a la instancia. `mods/` ya viene validado con
/// `safe_filename` y el resto con `safe_relative`; además se comprueba que
/// ningún destino escape de la instancia ni pase por un junction (p. ej.
/// `saves`, que apunta a la carpeta compartida).
fn extract_zip_import(
    archive: &mut ZipArchive<fs::File>,
    plan: &ZipImportPlan,
    dir: &Path,
    loader: &str,
    minecraft: &str,
) -> Result<(), String> {
    let mut entries: Vec<ContentEntry> = Vec::new();
    for (i, role) in plan.roles.iter().enumerate() {
        let dest = match role {
            ZipRole::Skip => continue,
            ZipRole::Mod(filename) => dir.join("mods").join(filename),
            ZipRole::Override(rel) => dir.join(rel),
        };
        crate::paths::ensure_inside(dir, &dest)?;
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let mut out = fs::File::create(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        std::io::copy(&mut entry, &mut out).map_err(|e| format!("{}: {e}", dest.display()))?;

        if let ZipRole::Mod(filename) = role {
            entries.push(ContentEntry {
                slug: format!("local:{filename}"),
                project_id: None,
                version_id: "unknown".to_string(),
                filename: filename.clone(),
                sha1: None,
                loader: (!loader.is_empty()).then(|| loader.to_string()),
                mc_version: (!minecraft.is_empty()).then(|| minecraft.to_string()),
                icon_url: None,
                source: "local".to_string(),
                managed_by_obsidia: true,
            });
        }
    }
    if !entries.is_empty() {
        content::write_index(dir, "mods", &entries)?;
    }
    Ok(())
}

/// Importa un `.zip` genérico creando una instancia nueva con sus mods,
/// overrides, icono y `pack-info.json`.
fn import_zip(paths: &Paths, path: &Path, instance_name: &str) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} no es un archivo", path.display()));
    }
    if meta.len() > MAX_PACK_BYTES {
        return Err("El paquete supera 2 GB".to_string());
    }
    let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("ZIP inválido: {e}"))?;
    let plan = plan_zip_import(&mut archive)?;

    let name = instance_name.trim();
    let base_id = modpack_manager::validate_instance_name(name)?;
    let profiles = crate::read_json_list::<Profile>(&paths.profiles_file())?;
    let mut id = base_id.clone();
    let mut counter = 1u32;
    while profiles.iter().any(|p| p.id.as_deref() == Some(id.as_str()))
        || profiles.iter().any(|p| p.name == name)
    {
        id = format!("{base_id}-{counter}");
        counter += 1;
        if counter > 1000 {
            return Err("No se pudo generar un identificador de instancia único".to_string());
        }
    }

    let info = plan.info.as_ref();
    let minecraft = zip_pack_info(info, "minecraft").unwrap_or_default();
    if !minecraft.is_empty() {
        crate::check_mc_version(&minecraft)?;
    }
    let loader = zip_pack_info(info, "loader")
        .and_then(|l| {
            loader_version::SUPPORTED_LOADERS
                .iter()
                .find(|s| s.eq_ignore_ascii_case(&l))
                .map(|s| s.to_string())
        })
        .unwrap_or_default();
    let loader_version = zip_pack_info(info, "loader_version")
        .filter(|_| !loader.is_empty() && !loader.eq_ignore_ascii_case("Vanilla"));

    let profile = Profile {
        name: name.to_string(),
        version: minecraft.clone(),
        username: "Jugador".to_string(),
        ram: "4G".to_string(),
        java_path: None,
        loader: (!loader.is_empty()).then(|| loader.clone()),
        loader_version,
        fullscreen: false,
        id: Some(id.clone()),
        block: None,
        schema: 2,
        created_at: Some(crate::now_string()),
        origin: Some("oblab-import".to_string()),
    };
    instances::create_instance(paths, profile)?;
    let dir = paths.instance_dir(&id)?;

    let result = extract_zip_import(&mut archive, &plan, &dir, &loader, &minecraft).and_then(|()| {
        let obsidia = dir.join(".obsidia");
        fs::create_dir_all(&obsidia).map_err(|e| format!("{}: {e}", obsidia.display()))?;
        if let Some(icon) = &plan.icon {
            let icon_path = obsidia.join("oblab-icon.png");
            fs::write(&icon_path, icon).map_err(|e| format!("{}: {e}", icon_path.display()))?;
        }
        if let Some(bytes) = &plan.info_bytes {
            let info_path = obsidia.join("pack-info.json");
            fs::write(&info_path, bytes).map_err(|e| format!("{}: {e}", info_path.display()))?;
        }
        Ok(())
    });
    if let Err(e) = result {
        return Err(match instances::delete_instance(paths, id.clone()) {
            Ok(()) => format!("No se pudo importar el .zip: {e}"),
            Err(del) => format!(
                "No se pudo importar el .zip: {e}. Además no se pudo deshacer la instancia: {del}"
            ),
        });
    }
    Ok(id)
}

/// Corrige el ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â­ndice de mods de una instancia importada usando el manifiesto.
fn fix_imported_index(instance_dir: &Path, manifest: &OblabManifest) -> Result<(), String> {
    let mut entries = content::read_index(instance_dir, "mods")?;
    let by_file: HashMap<String, &OblabManifestMod> = manifest
        .mods
        .iter()
        .map(|m| (m.filename.to_lowercase(), m))
        .collect();
    for entry in &mut entries {
        if let Some(m) = by_file.get(&entry.filename.to_lowercase()) {
            entry.slug = m
                .slug
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    if m.download_url.is_some() {
                        m.filename.clone()
                    } else {
                        format!("local:{}", m.filename)
                    }
                });
            entry.project_id = m.project_id.clone();
            entry.version_id = m
                .version_id
                .clone()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| "unknown".to_string());
            entry.sha1 = m.sha1.clone().or(entry.sha1.clone());
            entry.icon_url = m.icon_url.clone();
            entry.loader = Some(manifest.loader.clone());
            entry.mc_version = Some(manifest.minecraft.clone());
            entry.source = if m.download_url.is_some() {
                "modrinth".to_string()
            } else {
                "local".to_string()
            };
            entry.managed_by_obsidia = true;
        }
    }
    content::write_index(instance_dir, "mods", &entries)
}

/// Convierte un `.oblab` a un `.mrpack` temporal para reutilizar el motor de
/// instalaciÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â³n existente (loader, journal, rollback y overrides).
fn convert_oblab_to_mrpack(pack: &OblabPack, dest: &Path) -> Result<(), String> {
    let mut source = ZipArchive::new(
        fs::File::open(&pack.source).map_err(|e| format!("{}: {e}", pack.source.display()))?,
    )
    .map_err(|e| format!("ZIP invÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡lido: {e}"))?;

    let mut files = Vec::new();
    let mut embedded: Vec<(String, String)> = Vec::new();
    for m in &pack.manifest.mods {
        if let Some(path) = &m.embedded {
            embedded.push((path.clone(), m.filename.clone()));
        } else if let (Some(url), Some(sha1)) = (&m.download_url, &m.sha1) {
            validate_download_url(url)?;
            files.push(serde_json::json!({
                "path": format!("mods/{}", m.filename),
                "hashes": {
                    "sha1": sha1,
                    "sha512": m.sha512.clone().unwrap_or_default(),
                },
                "env": {"client": "required", "server": "required"},
                "downloads": [url],
                "fileSize": m.size.unwrap_or(0),
            }));
        } else {
            return Err(format!(
                "El mod {} no estÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¡ embebido ni tiene URL de descarga",
                m.filename
            ));
        }
    }

    let mut deps = serde_json::Map::new();
    deps.insert(
        "minecraft".to_string(),
        serde_json::Value::String(pack.manifest.minecraft.clone()),
    );
    match pack.manifest.loader.as_str() {
        "Fabric" => {
            if let Some(v) = &pack.manifest.loader_version {
                deps.insert(
                    "fabric-loader".to_string(),
                    serde_json::Value::String(v.clone()),
                );
            }
        }
        "Forge" => {
            if let Some(v) = &pack.manifest.loader_version {
                deps.insert("forge".to_string(), serde_json::Value::String(v.clone()));
            }
        }
        _ => {}
    }
    let index = serde_json::json!({
        "formatVersion": 1,
        "game": "minecraft",
        "versionId": pack.manifest.version.clone().unwrap_or_else(|| "1.0.0".to_string()),
        "name": pack.manifest.name,
        "summary": pack.manifest.summary.clone().unwrap_or_default(),
        "files": files,
        "dependencies": deps,
    });

    let file = fs::File::create(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let mut zip = ZipWriter::new(file);
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    zip.start_file("modrinth.index.json", deflated)
        .map_err(|e| e.to_string())?;
    zip.write_all(&serde_json::to_vec_pretty(&index).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;

    for (zip_path, filename) in embedded {
        let mut entry = source
            .by_name(&zip_path)
            .map_err(|e| format!("Falta {zip_path} en el paquete: {e}"))?;
        if entry.size() > MAX_PACK_BYTES {
            return Err("Un mod embebido supera 2 GB".to_string());
        }
        zip.start_file(format!("overrides/mods/{filename}"), stored)
            .map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut zip).map_err(|e| e.to_string())?;
    }

    for i in 0..source.len() {
        let mut entry = source.by_index(i).map_err(|e| e.to_string())?;
        let name = entry.name().to_string();
        if let Some(rel) = name.strip_prefix("overrides/") {
            safe_relative(rel)?;
            if rel == "mods" || rel.starts_with("mods/") {
                continue; // ya se copiaron los embebidos
            }
            zip.start_file(name, deflated).map_err(|e| e.to_string())?;
            std::io::copy(&mut entry, &mut zip).map_err(|e| e.to_string())?;
        }
    }

    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

// ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ Pruebas ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚ÂÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬


/// Devuelve un mapa slug -> URL de icono consultando Modrinth en lotes pequenos.
/// Solo acepta slugs simples para no construir URLs con paths raros.
pub async fn mod_icons(slugs: Vec<String>) -> std::collections::HashMap<String, String> {
    let Ok(client) = crate::http() else {
        return std::collections::HashMap::new();
    };
    let mut unique: Vec<String> = Vec::new();
    for slug in slugs {
        let slug = slug.trim().to_string();
        if slug.is_empty() || slug.starts_with("local:") { continue; }
        if !slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') { continue; }
        if !unique.contains(&slug) { unique.push(slug); }
    }
    let mut out = std::collections::HashMap::new();
    for chunk in unique.chunks(10) {
        let mut jobs = Vec::new();
        for slug in chunk {
            let c = client.clone();
            let s = slug.clone();
            jobs.push(async move {
                let url = format!("https://api.modrinth.com/v2/project/{s}");
                let resp = c.get(&url).send().await.and_then(|r| r.error_for_status()).ok()?;
                let json: serde_json::Value = resp.json().await.ok()?;
                let icon = json.get("icon_url")?.as_str()?;
                if !icon.starts_with("https://cdn.modrinth.com/") && !icon.starts_with("https://modrinth.com/") { return None; }
                Some((s, icon.to_string()))
            });
        }
        for pair in futures_util::future::join_all(jobs).await.into_iter().flatten() {
            out.insert(pair.0, pair.1);
        }
    }
    out
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icono_png_valido_y_rechazo_de_otros_formatos() {
        let png = b"\x89PNG\r\n\x1a\nresto";
        let url = base64_png(png).unwrap();
        assert!(decode_icon(Some(&url)).unwrap().is_some());
        assert!(decode_icon(Some("data:image/jpeg;base64,AAAA")).is_err());
        assert!(decode_icon(Some("data:image/png;base64,AAAA")).is_err());
    }

    #[test]
    fn nombres_de_archivo_inseguros_rechazados() {
        for name in ["../x.jar", "a/b.jar", "a\\b.jar", "", ".."] {
            assert!(safe_filename(name).is_err(), "deberÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â­a rechazar {name:?}");
        }
        assert!(safe_filename("sodium-0.6.jar").is_ok());
    }

    #[test]
    fn rutas_relativas_inseguras_rechazadas() {
        for p in ["../x", "/abs", "a/../../b", ""] {
            assert!(safe_relative(p).is_err(), "deberÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â­a rechazar {p:?}");
        }
        assert_eq!(safe_relative("config/foo.toml").unwrap(), PathBuf::from("config/foo.toml"));
    }

    #[test]
    fn manifiesto_ida_y_vuelta() {
        let manifest = OblabManifest {
            format: OBLAB_FORMAT.to_string(),
            format_version: OBLAB_FORMAT_VERSION,
            name: "Mi pack".to_string(),
            version: Some("1.0.0".to_string()),
            summary: None,
            minecraft: "1.21.1".to_string(),
            loader: "Fabric".to_string(),
            loader_version: Some("0.16.0".to_string()),
            icon: Some("icon.png".to_string()),
            created_at: Some("0".to_string()),
            mods: vec![OblabManifestMod {
                filename: "sodium.jar".to_string(),
                name: "sodium".to_string(),
                slug: Some("sodium".to_string()),
                project_id: Some("AANobbMI".to_string()),
                version_id: Some("abc".to_string()),
                sha1: Some("a".repeat(40)),
                sha512: None,
                size: Some(10),
                download_url: None,
                icon_url: None,
                embedded: Some("mods/sodium.jar".to_string()),
            }],
        };
        let json = serde_json::to_string(&manifest).unwrap();
        let back: OblabManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(back.name, manifest.name);
        assert_eq!(back.mods.len(), 1);
    }

    #[test]
    fn extrae_dependencias_requeridas_de_una_version() {
        let v = serde_json::json!({
            "id": "v1",
            "version_number": "1.0.0",
            "game_versions": ["1.21.1"],
            "loaders": ["fabric"],
            "files": [{
                "primary": true,
                "filename": "iris.jar",
                "url": "https://cdn.modrinth.com/data/x/iris.jar",
                "hashes": {"sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "sha512": "bbbb"},
                "size": 10
            }],
            "dependencies": [
                {"project_id": "sodium-id", "version_id": "sodium-v2", "dependency_type": "required"},
                {"project_id": "optional-id", "version_id": "opt-v1", "dependency_type": "optional"}
            ]
        });
        let deps = dependencies_from_json(&v);
        assert_eq!(deps.len(), 2);
        assert_eq!(deps[0].dependency_type, "required");
        assert_eq!(deps[0].project_id.as_deref(), Some("sodium-id"));
        assert_eq!(deps[0].version_id.as_deref(), Some("sodium-v2"));
        assert_eq!(deps[1].dependency_type, "optional");
    }


    #[test]
    fn selecciona_version_por_mc_loader_y_prioridad() {
        let versions = serde_json::json!([
            {"id":"a","game_versions":["1.20.1"],"loaders":["fabric"],"version_type":"release","date_published":"2024-01-01","files":[{"primary":true}]},
            {"id":"b","game_versions":["1.21.1"],"loaders":["fabric"],"version_type":"beta","date_published":"2025-01-01","files":[{"primary":true}]},
            {"id":"c","game_versions":["1.21.1"],"loaders":["fabric"],"version_type":"release","date_published":"2024-12-01","files":[{"primary":true}]},
            {"id":"d","game_versions":["1.21.1"],"loaders":["forge"],"version_type":"release","date_published":"2025-02-01","files":[{"primary":true}]}
        ]);
        let arr = versions.as_array().unwrap();
        let chosen = select_version(arr, "1.21.1", "Fabric").unwrap();
        assert_eq!(chosen["id"], "c");
        assert!(select_version(arr, "1.19", "Fabric").is_none());
        assert!(select_version(arr, "1.21.1", "Quilt").is_none());
    }

    #[test]
    fn overrides_incluye_config_y_excluye_mods_y_saves() {
        let dir = std::env::temp_dir().join(format!("oblab-overrides-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("config")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        fs::create_dir_all(dir.join("saves")).unwrap();
        fs::write(dir.join("config").join("a.toml"), b"x").unwrap();
        fs::write(dir.join("options.txt"), b"fov:90").unwrap();
        fs::write(dir.join("mods").join("a.jar"), b"jar").unwrap();
        fs::write(dir.join("saves").join("level.dat"), b"world").unwrap();
        let list = collect_overrides(&dir).unwrap();
        let names: Vec<String> = list
            .iter()
            .map(|(p, _)| p.to_string_lossy().replace('\\', "/"))
            .collect();
        assert!(names.contains(&"config/a.toml".to_string()));
        assert!(names.contains(&"options.txt".to_string()));
        assert!(!names.iter().any(|n| n.starts_with("mods/")));
        assert!(!names.iter().any(|n| n.starts_with("saves/")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn exporta_oblab_con_manifiesto_icono_y_overrides() {
        let root = std::env::temp_dir().join(format!("oblab-export-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let inst = root.join("inst");
        fs::create_dir_all(inst.join("mods")).unwrap();
        fs::create_dir_all(inst.join("config")).unwrap();
        fs::write(inst.join("mods").join("demo.jar"), b"jar-data").unwrap();
        fs::write(inst.join("config").join("demo.toml"), b"cfg").unwrap();
        let png = b"\x89PNG\r\n\x1a\nicon".to_vec();
        let dest = root.join("salida.oblab");
        let mods = vec![(
            "demo.jar".to_string(),
            Some(ContentEntry {
                slug: "demo".to_string(),
                project_id: Some("P1".to_string()),
                version_id: "V1".to_string(),
                filename: "demo.jar".to_string(),
                sha1: None,
                loader: Some("Fabric".to_string()),
                mc_version: Some("1.21.1".to_string()),
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }),
            inst.join("mods").join("demo.jar"),
            8u64,
        )];
        let overrides = collect_overrides(&inst).unwrap();
        write_oblab(
            &dest,
            "Demo",
            Some("1.0.0"),
            Some("pack de prueba"),
            "Fabric",
            Some("0.16.0"),
            "1.21.1",
            Some(&png),
            &mods,
            &overrides,
            &inst,
        )
        .unwrap();
        let pack = read_oblab(&dest).unwrap();
        assert_eq!(pack.manifest.name, "Demo");
        assert_eq!(pack.manifest.mods.len(), 1);
        assert!(pack.icon.is_some());
        let mut archive = ZipArchive::new(fs::File::open(&dest).unwrap()).unwrap();
        assert!(archive.by_name("mods/demo.jar").is_ok());
        assert!(archive.by_name("overrides/config/demo.toml").is_ok());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn oblab_rechaza_mod_embebido_faltante() {
        let root = std::env::temp_dir().join(format!("oblab-bad-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let dest = root.join("bad.oblab");
        let file = fs::File::create(&dest).unwrap();
        let mut zip = ZipWriter::new(file);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let manifest = OblabManifest {
            format: OBLAB_FORMAT.to_string(),
            format_version: OBLAB_FORMAT_VERSION,
            name: "Bad".to_string(),
            version: None,
            summary: None,
            minecraft: "1.21.1".to_string(),
            loader: "Vanilla".to_string(),
            loader_version: None,
            icon: None,
            created_at: None,
            mods: vec![OblabManifestMod {
                filename: "x.jar".to_string(),
                name: "x".to_string(),
                slug: None,
                project_id: None,
                version_id: None,
                sha1: Some("0".repeat(40)),
                sha512: None,
                size: Some(1),
                download_url: None,
                icon_url: None,
                embedded: Some("mods/x.jar".to_string()),
            }],
        };
        zip.start_file("oblab.json", deflated).unwrap();
        zip.write_all(&serde_json::to_vec(&manifest).unwrap()).unwrap();
        zip.finish().unwrap();
        assert!(read_oblab(&dest).is_err());
        let _ = fs::remove_dir_all(&root);
    }

}
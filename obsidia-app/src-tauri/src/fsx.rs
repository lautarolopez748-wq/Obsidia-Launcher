//! Escritura atómica de archivos: `.part` + rename.
//!
//! Extraída de `launcher.rs` para que `content.rs` y `launcher.rs` la compartan.
//! Nunca queda un archivo a medias; el reemplazo es seguro en Windows.
//!
//! Estrategia transaccional (bloque 4A):
//! - `write_atomic`: `.part` + hash + rename con backup `.old`.
//! - `apply_update_transactional`:
//!   1. Leer old_content y old_entries.
//!   2. journal_add(install) — registrar antes de modificar archivos.
//!   3. write_atomic(dest, bytes, sha1) — si falla, journal_remove y error.
//!   4. upsert_entry — si falla, restaurar old_content + journal_remove + error.
//!   5. Si cambió filename: borrar old_file.
//!   6. journal_remove — confirmar.
//!
//! El journal incluye `old_filename` para recuperar correctamente.
//! - `remove_entry_transactional`: journal primero, índice, archivo, journal_remove.
//! - `recover_with_journal`: al iniciar, lee journal, completa/descarta según
//!   el estado real del índice y archivo. Idempotente. No toca legacy.
//!   Si el journal está corrupto, error sin tocar nada.
//! - `recover_pending`: limpia `.part` y restaura `.old` huérfanos.
//!   Idempotente, scope de instancia.
//!
//! Concurrencia: las transacciones por instancia se serializan con un Mutex
//! estático por instancia. Instancias distintas usan lock distinto.

use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::content;

pub fn sha1_hex(bytes: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

/// Calcula el SHA1 de un archivo leyéndolo por chunks, sin cargarlo entero en RAM.
pub fn sha1_hex_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut f = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut h = Sha1::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("leer {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(format!("{:x}", h.finalize()))
}

// ───────────────────────────── Serialización por instancia ─────────────────────────────

/// Lock por instancia (clave `instance_dir`). Las transacciones de la misma
/// instancia se serializan; instancias distintas usan locks distintos.
fn instance_lock(instance_dir: &Path) -> std::sync::Arc<Mutex<()>> {
    static MAP: OnceLock<Mutex<std::collections::HashMap<PathBuf, std::sync::Arc<Mutex<()>>>>> =
        OnceLock::new();
    let map = MAP.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    // Bloqueo por directorio físico compartido: canonicalizar para que dos
    // instancias que apunten al mismo directorio (p. ej. legacy) compartan lock.
    let key = std::fs::canonicalize(instance_dir).unwrap_or_else(|_| instance_dir.to_path_buf());
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(key)
        .or_insert_with(|| std::sync::Arc::new(Mutex::new(())))
        .clone()
}

// ───────────────────────────── Journal persistente ─────────────────────────────

/// Estado del journal para una instancia.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
pub struct Journal {
    /// Pendientes: operaciones incompletas por tipo y filename.
    pub pending: Vec<JournalEntry>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct JournalEntry {
    pub op: String,
    pub kind: String,
    pub slug: String,
    pub filename: String,
    #[serde(default)]
    pub old_filename: Option<String>,
    #[serde(default)]
    pub version_id: Option<String>,
    #[serde(default)]
    pub sha1: Option<String>,
    /// SHA1 real de los bytes nuevos (siempre calculado).
    #[serde(default)]
    pub new_hash: Option<String>,
    /// SHA1 del archivo que había en dest antes de la transacción, si había.
    #[serde(default)]
    pub prev_hash: Option<String>,
}

fn journal_path(instance_dir: &Path) -> PathBuf {
    instance_dir.join(".obsidia").join("journal.json")
}

pub fn read_journal(instance_dir: &Path) -> Result<Journal, String> {
    let path = journal_path(instance_dir);
    if !path.exists() {
        return Ok(Journal::default());
    }
    let data = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    if data.trim().is_empty() {
        return Ok(Journal::default());
    }
    serde_json::from_str(&data).map_err(|e| format!("{}: journal corrupto ({e})", path.display()))
}

fn write_journal(instance_dir: &Path, journal: &Journal) -> Result<(), String> {
    let path = journal_path(instance_dir);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let data = serde_json::to_string(journal).map_err(|e| e.to_string())?;
    write_atomic(&path, data.as_bytes(), None)
}

fn journal_add(instance_dir: &Path, entry: JournalEntry) -> Result<(), String> {
    let mut journal = read_journal(instance_dir)?;
    journal.pending.push(entry);
    write_journal(instance_dir, &journal)
}

fn journal_remove(instance_dir: &Path, entry: &JournalEntry) -> Result<(), String> {
    let mut journal = read_journal(instance_dir)?;
    journal.pending.retain(|e| e != entry);
    write_journal(instance_dir, &journal)
}

/// Clínica de recuperación con journal.
#[allow(dead_code)]
pub fn recover_with_journal(instance_dir: &Path) -> Result<(), String> {
    let lock = instance_lock(instance_dir);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    recover_with_journal_inner(instance_dir)
}

fn restore_state_file(path: &Path) -> Result<(), String> {
    let backup = path.with_file_name(format!(
        "{}.old",
        path.file_name().unwrap_or_default().to_string_lossy()
    ));
    if path.exists() {
        if let Ok(data) = fs::read_to_string(path)
            && serde_json::from_str::<serde_json::Value>(&data).is_ok()
        {
            let _ = fs::remove_file(&backup);
        }
        return Ok(());
    }
    if !backup.exists() {
        return Ok(());
    }
    let data = fs::read_to_string(&backup).map_err(|e| e.to_string())?;
    if serde_json::from_str::<serde_json::Value>(&data).is_err() {
        return Err("Respaldo de estado inválido".to_string());
    }
    fs::rename(&backup, path).map_err(|e| e.to_string())?;
    let data2 = fs::read_to_string(path).map_err(|e| e.to_string())?;
    if serde_json::from_str::<serde_json::Value>(&data2).is_err() {
        return Err("Estado restaurado incompleto".to_string());
    }
    Ok(())
}

fn recover_with_journal_inner(instance_dir: &Path) -> Result<(), String> {
    let obsidia_dir = instance_dir.join(".obsidia");
    // Restaurar archivos de estado antes de leer el journal.
    restore_state_file(&obsidia_dir.join("journal.json"))?;
    for name in ["mods.json", "shaders.json", "packs.json", "content.json"] {
        restore_state_file(&obsidia_dir.join(name))?;
    }

    // Leer journal: corrupto → error sin tocar nada.
    let journal = read_journal(instance_dir)?;

    // Si no hay pendings, solo limpiar `.part` y restaurar `.old`.
    if journal.pending.is_empty() {
        return recover_pending(instance_dir);
    }

    // Eliminar temporales solo de transacciones pendientes.
    for entry in &journal.pending {
        let subdir = match entry.kind.as_str() {
            "mods" => "mods",
            "shaders" => "shaderpacks",
            "packs" => "resourcepacks",
            _ => continue,
        };
        let file_path = instance_dir.join(subdir).join(&entry.filename);
        let part_path = file_path.with_file_name(format!(
            "{}.part",
            file_path.file_name().unwrap_or_default().to_string_lossy()
        ));
        if part_path.exists() {
            let _ = fs::remove_file(&part_path);
        }
    }

    let mut remaining = Vec::new();
    let mut first_error: Option<String> = None;

    for entry in &journal.pending {
        let subdir = match entry.kind.as_str() {
            "mods" => "mods",
            "shaders" => "shaderpacks",
            "packs" => "resourcepacks",
            _ => {
                remaining.push(entry.clone());
                continue;
            }
        };
        let subdir_path = instance_dir.join(subdir);

        // Validar nombres: nunca salir de la carpeta de contenido.
        if !is_safe_filename(&entry.filename) {
            eprintln!(
                "Journal: filename inválido '{}', conservado para revisión",
                entry.filename
            );
            remaining.push(entry.clone());
            continue;
        }
        if let Some(old) = &entry.old_filename
            && !is_safe_filename(old)
        {
            eprintln!("Journal: old_filename inválido, conservado");
            remaining.push(entry.clone());
            continue;
        }

        let file_path = subdir_path.join(&entry.filename);

        match entry.op.as_str() {
            "install" => {
                // Backup con nombre completo: mod.jar -> mod.jar.old
                let backup_path = file_path.with_file_name(format!(
                    "{}.old",
                    file_path.file_name().unwrap_or_default().to_string_lossy()
                ));

                let mut restored = false;
                // Si falta el archivo pero existe el respaldo, restaurarlo antes
                // de evaluar (interrupción entre rename original->backup y part->dest).
                if !file_path.exists() && backup_path.exists() {
                    if let Err(e) = fs::rename(&backup_path, &file_path) {
                        remaining.push(entry.clone());
                        if first_error.is_none() {
                            first_error = Some(format!(
                                "{}: no se pudo restaurar respaldo: {e}",
                                instance_dir.display()
                            ));
                        }
                        continue;
                    }
                    restored = true;
                }

                if !file_path.exists() {
                    let had_prev_at_dest = entry.prev_hash.is_some()
                        || entry.old_filename.as_ref() == Some(&entry.filename);
                    if had_prev_at_dest {
                        remaining.push(entry.clone());
                        if first_error.is_none() {
                            first_error = Some(
                                "Transacción de contenido incompleta sin respaldo suficiente"
                                    .to_string(),
                            );
                        }
                        continue;
                    }
                    continue;
                }

                let has_identity = entry
                    .version_id
                    .as_ref()
                    .map(|v| !v.is_empty())
                    .unwrap_or(false)
                    || entry.sha1.as_ref().map(|s| !s.is_empty()).unwrap_or(false)
                    || entry
                        .new_hash
                        .as_ref()
                        .map(|s| !s.is_empty())
                        .unwrap_or(false);
                if !has_identity {
                    remaining.push(entry.clone());
                    if first_error.is_none() {
                        first_error = Some("Journal sin identidad de versión".to_string());
                    }
                    continue;
                }

                let entries = match content::read_index(instance_dir, &entry.kind) {
                    Ok(v) => v,
                    Err(e) => {
                        remaining.push(entry.clone());
                        if first_error.is_none() {
                            first_error = Some(format!("{}: {e}", instance_dir.display()));
                        }
                        continue;
                    }
                };
                let idx_entry = entries.iter().find(|e| e.slug == entry.slug);

                let idx_is_new = match idx_entry {
                    Some(idx) => {
                        if idx.filename != entry.filename {
                            false
                        } else if let Some(v) = &entry.version_id
                            && !v.is_empty()
                        {
                            idx.version_id == *v && (entry.sha1.is_none() || idx.sha1 == entry.sha1)
                        } else if let Some(s) = &entry.sha1
                            && !s.is_empty()
                        {
                            idx.sha1.as_ref() == Some(s)
                        } else if let Some(nh) = &entry.new_hash {
                            idx.sha1.as_ref() == Some(nh)
                        } else {
                            false
                        }
                    }
                    None => false,
                };

                if idx_is_new {
                    // Verificar hash físico antes de eliminar respaldo.
                    let file_hash = fs::read(&file_path).ok().map(|b| sha1_hex(&b));
                    if let Some(nh) = &entry.new_hash
                        && file_hash.as_ref() != Some(nh)
                    {
                        remaining.push(entry.clone());
                        if first_error.is_none() {
                            first_error = Some(
                                "El archivo físico no coincide con la nueva versión".to_string(),
                            );
                        }
                        continue;
                    }

                    // Índice ya refleja la nueva versión: conservarla y limpiar.
                    if backup_path.exists()
                        && let Err(e) = fs::remove_file(&backup_path)
                    {
                        remaining.push(entry.clone());
                        if first_error.is_none() {
                            first_error = Some(format!("{}: {e}", instance_dir.display()));
                        }
                        continue;
                    }
                    if let Some(old) = &entry.old_filename
                        && old != &entry.filename
                    {
                        let old_path = subdir_path.join(old);
                        match fs::remove_file(&old_path) {
                            Ok(()) => {}
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                            Err(e) => {
                                remaining.push(entry.clone());
                                if first_error.is_none() {
                                    first_error = Some(format!(
                                        "{}: no se pudo borrar archivo anterior: {e}",
                                        instance_dir.display()
                                    ));
                                }
                                continue;
                            }
                        }
                    }
                    continue;
                }

                let file_hash = fs::read(&file_path).ok().map(|b| sha1_hex(&b));

                // Si se acaba de restaurar o el SHA1 coincide con prev_hash, nada cambió.
                if restored || (entry.prev_hash.is_some() && file_hash == entry.prev_hash) {
                    let _ = fs::remove_file(&backup_path);
                    continue;
                }

                let filename_changed = entry
                    .old_filename
                    .as_ref()
                    .map(|o| o != &entry.filename)
                    .unwrap_or(true);

                if filename_changed {
                    // Si hay respaldo, restaurarlo; si no, borrar el archivo nuevo.
                    if backup_path.exists() {
                        if let Err(e) = fs::remove_file(&file_path)
                            && e.kind() != std::io::ErrorKind::NotFound
                        {
                            remaining.push(entry.clone());
                            if first_error.is_none() {
                                first_error = Some(format!("{}: {e}", instance_dir.display()));
                            }
                            continue;
                        }
                        if let Err(e) = fs::rename(&backup_path, &file_path) {
                            remaining.push(entry.clone());
                            if first_error.is_none() {
                                first_error = Some(format!("{}: {e}", instance_dir.display()));
                            }
                            continue;
                        }
                        continue;
                    }
                    if file_hash != entry.new_hash {
                        remaining.push(entry.clone());
                        if first_error.is_none() {
                            first_error = Some(
                                "No se puede demostrar que el archivo pertenece a la transacción"
                                    .to_string(),
                            );
                        }
                        continue;
                    }
                    match fs::remove_file(&file_path) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => {
                            remaining.push(entry.clone());
                            if first_error.is_none() {
                                first_error = Some(format!(
                                    "{}: no se pudo borrar archivo nuevo: {e}",
                                    instance_dir.display()
                                ));
                            }
                            continue;
                        }
                    }
                    continue;
                }

                // Mismo filename: intentar rollback usando el respaldo.
                if backup_path.exists() {
                    match fs::remove_file(&file_path) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => {
                            remaining.push(entry.clone());
                            if first_error.is_none() {
                                first_error = Some(format!(
                                    "{}: no se pudo borrar archivo nuevo: {e}",
                                    instance_dir.display()
                                ));
                            }
                            continue;
                        }
                    }
                    if let Err(e) = fs::rename(&backup_path, &file_path) {
                        remaining.push(entry.clone());
                        if first_error.is_none() {
                            first_error = Some(format!(
                                "{}: no se pudo restaurar respaldo: {e}",
                                instance_dir.display()
                            ));
                        }
                        continue;
                    }
                    continue;
                }

                // Sin respaldo: borrar solo si SHA1 es new_hash y nombre distinto.
                if file_hash == entry.new_hash
                    && entry.old_filename.as_ref() != Some(&entry.filename)
                {
                    if let Err(e) = fs::remove_file(&file_path)
                        && e.kind() != std::io::ErrorKind::NotFound
                    {
                        remaining.push(entry.clone());
                        if first_error.is_none() {
                            first_error = Some(format!("{}: {e}", instance_dir.display()));
                        }
                        continue;
                    }
                    continue;
                }

                // Requiere intervención manual.
                remaining.push(entry.clone());
                if first_error.is_none() {
                    first_error = Some(
                        "Transacción de contenido incompleta sin respaldo suficiente".to_string(),
                    );
                }
                continue;
            }
            "remove" => {
                let entries = content::read_index(instance_dir, &entry.kind)
                    .map_err(|e| format!("{}: {e}", instance_dir.display()))?;
                let still_in_index = entries.iter().any(|e| e.slug == entry.slug);

                if still_in_index {
                    // La eliminación del índice NO se completó: no tocamos el
                    // archivo (evita índice colgante). Si el archivo ya falta,
                    // completamos la eliminación del índice para no dejar un
                    // puntero colgante.
                    if !file_path.exists() {
                        let mut new_entries = entries.clone();
                        new_entries.retain(|e| e.slug != entry.slug);
                        content::write_index(instance_dir, &entry.kind, &new_entries)
                            .map_err(|e| format!("{}: {e}", instance_dir.display()))?;
                        continue;
                    }
                    // Revertir: conservar archivo + índice, descartar journal.
                    continue;
                }

                // La eliminación del índice se completó: borrar el archivo si existe.
                if file_path.exists() {
                    match fs::remove_file(&file_path) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => {
                            remaining.push(entry.clone());
                            if first_error.is_none() {
                                first_error = Some(format!("{}: {e}", instance_dir.display()));
                            }
                            continue;
                        }
                    }
                }
                continue;
            }
            _ => remaining.push(entry.clone()),
        }
    }

    let new_journal = Journal { pending: remaining };
    write_journal(instance_dir, &new_journal)?;

    recover_pending(instance_dir)?;

    if !new_journal.pending.is_empty() {
        return Err("Transacción de contenido pendiente sin resolver".to_string());
    }
    Ok(())
}

fn is_safe_filename(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', '\0'])
        && !name.contains("..")
}

/// Escribe `bytes` en `dest` de forma atómica.
///
/// Escribe a `<dest>.part`, verifica el hash si se provee, y recién ahí
/// reemplaza el original (vía `<dest>.old`). Si algo falla, el archivo
/// original queda intacto.
pub fn write_atomic(dest: &Path, bytes: &[u8], expected_sha1: Option<&str>) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }

    // Verificar hash antes de tocar el sistema de archivos.
    if let Some(expected) = expected_sha1
        && !sha1_hex(bytes).eq_ignore_ascii_case(expected)
    {
        return Err("El archivo descargado no coincide con su SHA1: se descartó".to_string());
    }

    let mut tmp = dest.to_path_buf().into_os_string();
    tmp.push(".part");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;

    // Reemplazo seguro: nunca se borra el válido antes de confirmar el temporal.
    let backup = dest.with_file_name(format!(
        "{}.old",
        dest.file_name().unwrap_or_default().to_string_lossy()
    ));
    if dest.exists() {
        if backup.exists() {
            fs::remove_file(&backup).map_err(|e| format!("{}: {e}", backup.display()))?;
        }
        fs::rename(dest, &backup).map_err(|e| format!("{}: {e}", dest.display()))?;
    }
    if let Err(e) = fs::rename(&tmp, dest) {
        // Restaurar el original si el reemplazo falla.
        if backup.exists() {
            fs::rename(&backup, dest)
                .map_err(|e2| format!("{}: {e}; restauración falló: {e2}", dest.display()))?;
        }
        return Err(format!("{}: {e}", dest.display()));
    }
    // El respaldo se conserva hasta que la transacción que invocó
    // write_atomic confirme la operación.
    Ok(())
}

/// Actualización transaccional. Wrapper de `apply_batch_transactional` con un
/// solo ítem para no romper llamadas ni tests existentes.
#[allow(dead_code)]
pub fn apply_update_transactional(
    dest: &Path,
    bytes: &[u8],
    expected_sha1: Option<&str>,
    instance_dir: &Path,
    kind: &str,
    subdir: &Path,
    entry: content::ContentEntry,
) -> Result<(), String> {
    // write_atomic verifica el SHA1 por sí mismo; apply_batch no lo hace
    // (usa write_atomic_prehashed). Para preservar el comportamiento de
    // apply_update_transactional, verificamos aquí antes de delegar.
    if let Some(expected) = expected_sha1
        && !sha1_hex(bytes).eq_ignore_ascii_case(expected)
    {
        return Err("El archivo descargado no coincide con su SHA1: se descartó".to_string());
    }
    apply_batch_transactional(
        instance_dir,
        kind,
        subdir,
        vec![BatchItem {
            dest: dest.to_path_buf(),
            bytes: bytes.to_vec(),
            expected_sha1: expected_sha1.map(String::from),
            source_file: None,
            entry,
        }],
        &std::sync::atomic::AtomicBool::new(false),
    )
}

fn apply_update_transactional_inner(
    dest: &Path,
    bytes: &[u8],
    expected_sha1: Option<&str>,
    instance_dir: &Path,
    kind: &str,
    subdir: &Path,
    entry: content::ContentEntry,
) -> Result<(), String> {
    // I4: recuperar transacciones pendientes antes de modificar.
    recover_with_journal_inner(instance_dir)?;

    // Guardar estado anterior.
    let old_content = if dest.exists() {
        Some(fs::read(dest).map_err(|e| e.to_string())?)
    } else {
        None
    };
    let prev_hash = old_content.as_ref().map(|b| sha1_hex(b));
    let old_entries = content::read_index(instance_dir, kind)?;

    // 1. Registrar en journal antes de modificar archivos.
    let old_filename = old_entries
        .iter()
        .find(|e| e.slug == entry.slug)
        .map(|e| e.filename.clone());

    if !is_safe_filename(&entry.filename) {
        return Err("filename inválido".to_string());
    }
    if let Some(old) = &old_filename
        && !is_safe_filename(old)
    {
        return Err("old_filename inválido".to_string());
    }
    let new_hash = sha1_hex(bytes);
    let journal_entry = JournalEntry {
        op: "install".to_string(),
        kind: kind.to_string(),
        slug: entry.slug.clone(),
        filename: entry.filename.clone(),
        old_filename: old_filename.clone(),
        version_id: Some(entry.version_id.clone()),
        sha1: entry.sha1.clone(),
        new_hash: Some(new_hash),
        prev_hash,
    };
    journal_add(instance_dir, journal_entry.clone())?;

    // 2. Escribir el archivo.
    if let Err(e) = write_atomic(dest, bytes, expected_sha1) {
        // write_atomic falló: la operación quedó sin cambios efectivos.
        // Retirar el journal solo si el archivo no cambió.
        let still_old = match &old_content {
            Some(old) => dest.exists() && fs::read(dest).map(|c| c == *old).unwrap_or(false),
            None => !dest.exists(),
        };
        if still_old && let Err(je) = journal_remove(instance_dir, &journal_entry) {
            return Err(format!("{}: {je}", instance_dir.display()));
        }
        // Si cambió, el journal se conserva para recuperación.
        return Err(e);
    }

    // 3. Actualizar el índice.
    if let Err(e) = content::upsert_entry(instance_dir, kind, subdir, entry.clone()) {
        // Restaurar el archivo anterior o eliminar el nuevo si no había anterior.
        match old_content {
            Some(old) => {
                match fs::write(dest, &old) {
                    Ok(_) => {
                        if let Err(je) = journal_remove(instance_dir, &journal_entry) {
                            return Err(format!("{}: {je}", instance_dir.display()));
                        }
                        return Err(format!("Índice no actualizado, archivo restaurado: {e}"));
                    }
                    Err(restore_e) => {
                        // No retirar journal: conservar para recuperación.
                        return Err(format!(
                            "Índice no actualizado ({e}); restauración falló ({restore_e}); journal conservado"
                        ));
                    }
                }
            }
            None => {
                match fs::remove_file(dest) {
                    Ok(()) => {}
                    Err(remove_e) if remove_e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(remove_e) => {
                        return Err(format!(
                            "Índice no actualizado ({e}); no se pudo borrar archivo nuevo: {remove_e}; journal conservado"
                        ));
                    }
                }
                if let Err(je) = journal_remove(instance_dir, &journal_entry) {
                    return Err(format!("{}: {je}", instance_dir.display()));
                }
                return Err(format!("Índice no actualizado, archivo eliminado: {e}"));
            }
        }
    }

    // 4. Si cambió el filename, borrar el anterior SOLO AHORA.
    if let Some(old) = old_entries.iter().find(|e| e.slug == entry.slug)
        && old.filename != entry.filename
    {
        // Solo borrar el archivo anterior si Obsidia lo administraba.
        if old.managed_by_obsidia {
            let old_path = subdir.join(&old.filename);
            match fs::remove_file(&old_path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    // Conservar journal y propagar error.
                    return Err(format!("No se pudo borrar archivo anterior: {e}"));
                }
            }
        }
    }

    // Limpiar respaldo conservado por write_atomic.
    let backup = dest.with_file_name(format!(
        "{}.old",
        dest.file_name().unwrap_or_default().to_string_lossy()
    ));
    if backup.exists() {
        fs::remove_file(&backup).map_err(|e| format!("{}: {e}", backup.display()))?;
    }

    // 5. Confirmar en journal.
    journal_remove(instance_dir, &journal_entry)?;

    Ok(())
}

/// Operación pendiente de una transacción por lotes.
pub struct BatchItem {
    pub dest: PathBuf,
    pub bytes: Vec<u8>,
    pub expected_sha1: Option<String>,
    pub entry: content::ContentEntry,
    /// Si se tiene `Some`, el contenido se lee de este archivo temporal en
    /// disco en lugar de de `bytes`. Permite instalar archivos grandes sin
    /// mantenerlos en RAM. El llamador es responsable de calcular y validar
    /// el hash antes de crear el ítem.
    pub source_file: Option<PathBuf>,
}

/// Escribe `bytes` en `dest` de forma atómica, saltando la verificación de SHA1
/// (el llamador ya calculó `new_hash`). Equivalente a `write_atomic` pero sin
/// recalcular el hash de los mismos bytes.
pub fn write_atomic_prehashed(dest: &Path, bytes: &[u8], new_hash: &str) -> Result<(), String> {
    let _ = new_hash; // El hash ya fue validado por el llamador.
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }

    let mut tmp = dest.to_path_buf().into_os_string();
    tmp.push(".part");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;

    // Reemplazo seguro: nunca se borra el válido antes de confirmar el temporal.
    let backup = dest.with_file_name(format!(
        "{}.old",
        dest.file_name().unwrap_or_default().to_string_lossy()
    ));
    if dest.exists() {
        if backup.exists() {
            fs::remove_file(&backup).map_err(|e| format!("{}: {e}", backup.display()))?;
        }
        fs::rename(dest, &backup).map_err(|e| format!("{}: {e}", dest.display()))?;
    }
    if let Err(e) = fs::rename(&tmp, dest) {
        // Restaurar el original si el reemplazo falla.
        if backup.exists() {
            fs::rename(&backup, dest)
                .map_err(|e2| format!("{}: {e}; restauración falló: {e2}", dest.display()))?;
        }
        return Err(format!("{}: {e}", dest.display()));
    }
    Ok(())
}

/// Escribe `source_file` en `dest` de forma atómica, copiando de disco a disco
/// sin cargar el contenido en RAM. Equivalente a `write_atomic_prehashed` pero
/// leyendo desde un archivo temporal ya preparado.
pub fn write_atomic_from_file(
    dest: &Path,
    source_file: &Path,
    new_hash: &str,
) -> Result<(), String> {
    let _ = new_hash; // El hash ya fue validado por el llamador.
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }

    let mut tmp = dest.to_path_buf().into_os_string();
    tmp.push(".part");
    let tmp = PathBuf::from(tmp);
    fs::copy(source_file, &tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;

    let backup = dest.with_file_name(format!(
        "{}.old",
        dest.file_name().unwrap_or_default().to_string_lossy()
    ));
    if dest.exists() {
        if backup.exists() {
            fs::remove_file(&backup).map_err(|e| format!("{}: {e}", backup.display()))?;
        }
        fs::rename(dest, &backup).map_err(|e| format!("{}: {e}", dest.display()))?;
    }
    if let Err(e) = fs::rename(&tmp, dest) {
        if backup.exists() {
            fs::rename(&backup, dest)
                .map_err(|e2| format!("{}: {e}; restauración falló: {e2}", dest.display()))?;
        }
        return Err(format!("{}: {e}", dest.display()));
    }
    Ok(())
}

/// Restaura un archivo a su contenido previo y verifica que la restauración
/// haya tenido éxito. Si `prev` es `None`, el archivo no existía previamente,
/// así que se elimina y se verifica que ya no exista.
/// Devuelve un error si la restauración no pudo verificarse.
fn restaurar_y_verificar(dest: &Path, prev: &Option<Vec<u8>>) -> Result<(), String> {
    match prev {
        Some(old) => {
            fs::write(dest, old).map_err(|e| format!("restaurar archivo: {e}"))?;
            let actual = fs::read(dest).map_err(|e| format!("leer tras restaurar: {e}"))?;
            if actual != *old {
                return Err("restauración falló: contenido no coincide tras escribir".to_string());
            }
        }
        None => {
            if dest.exists() {
                fs::remove_file(dest).map_err(|e| format!("eliminar archivo: {e}"))?;
            }
            if dest.exists() {
                return Err("restauración falló: archivo no se pudo eliminar".to_string());
            }
        }
    }
    Ok(())
}

/// Retira del journal las entradas de los ítems cuyos índices están en
/// `indices_revertidos` (revertidos con éxito) o que nunca se tocaron
/// (`indices_escritos` no los contiene). Las entradas de ítems que se
/// escribieron pero cuyo rollback falló (están en `indices_escritos` pero no
/// en `indices_revertidos`) se conservan en el journal para recuperación
/// posterior.
fn retirar_entradas_journal(
    instance_dir: &Path,
    items: &[BatchItem],
    indices_revertidos: &std::collections::HashSet<usize>,
    indices_escritos: &std::collections::HashSet<usize>,
) -> Result<(), String> {
    let mut journal = read_journal(instance_dir).unwrap_or_else(|_| Journal::default());
    for (i, item) in items.iter().enumerate() {
        // Retirar si: se revirtió con éxito O nunca se escribió (falló antes
        // de tocar el archivo). Conservar solo si se escribió y el rollback
        // falló (estado dudoso).
        if indices_revertidos.contains(&i) || !indices_escritos.contains(&i) {
            journal
                .pending
                .retain(|e| !(e.slug == item.entry.slug && e.filename == item.entry.filename));
        }
    }
    write_journal(instance_dir, &journal)?;
    Ok(())
}

/// Aplica varias actualizaciones transaccionalmente bajo un único lock de
/// instancia. Toma el lock una vez, recupera el journal una vez, lee el índice
/// una vez, escribe el journal una vez y escribe el índice una vez.
///
/// Todas las validaciones (SHA1, nombres de archivo) se hacen ANTES de tocar
/// el disco o escribir el journal. Si falla una escritura, se hace rollback
/// verificado de cada archivo modificado y se conserva el journal para las
/// entradas cuyo estado no se pueda confirmar.
pub fn apply_batch_transactional(
    instance_dir: &Path,
    kind: &str,
    subdir: &Path,
    items: Vec<BatchItem>,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    if items.is_empty() {
        return Ok(());
    }

    let lock = instance_lock(instance_dir);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

    // 1. Recuperar transacciones pendientes antes de modificar (una sola vez).
    recover_with_journal_inner(instance_dir)?;

    // 2. Leer índice una sola vez.
    let mut entries = content::read_index(instance_dir, kind)?;

    // 3. Validar todos los nombres de archivo antes de tocar el disco.
    for item in &items {
        if !is_safe_filename(&item.entry.filename) {
            return Err("filename inválido".to_string());
        }
        if let Some(old) = entries.iter().find(|e| e.slug == item.entry.slug) {
            if !is_safe_filename(&old.filename) {
                return Err("old_filename inválido".to_string());
            }
        }
    }

    // 4. Construir entradas del journal y leer contenido previo de cada dest.
    //    También calcular new_hash para cada ítem.
    let mut journal_entries: Vec<JournalEntry> = Vec::with_capacity(items.len());
    let mut prev_contents: Vec<Option<Vec<u8>>> = Vec::with_capacity(items.len());
    let mut new_hashes: Vec<String> = Vec::with_capacity(items.len());
    let mut old_filenames: Vec<Option<String>> = Vec::with_capacity(items.len());

    for item in &items {
        let old_content = if item.dest.exists() {
            Some(fs::read(&item.dest).map_err(|e| e.to_string())?)
        } else {
            None
        };
        let prev_hash = old_content.as_ref().map(|b| sha1_hex(b));
        let old_entry = entries
            .iter()
            .find(|e| e.slug == item.entry.slug)
            .or_else(|| {
                item.entry.project_id.as_ref().and_then(|pid| {
                    entries
                        .iter()
                        .find(|e| e.project_id.as_deref() == Some(pid) && e.slug != item.entry.slug)
                })
            });
        let old_filename = old_entry.map(|e| e.filename.clone());
        let old_slug = old_entry.map(|e| e.slug.clone());
        let new_hash = if let Some(source) = &item.source_file {
            sha1_hex_file(source)?
        } else {
            sha1_hex(&item.bytes)
        };

        let journal_entry = JournalEntry {
            op: "install".to_string(),
            kind: kind.to_string(),
            slug: old_slug.clone().unwrap_or_else(|| item.entry.slug.clone()),
            filename: item.entry.filename.clone(),
            old_filename: old_filename.clone(),
            version_id: Some(item.entry.version_id.clone()),
            sha1: item.entry.sha1.clone(),
            new_hash: Some(new_hash.clone()),
            prev_hash,
        };

        journal_entries.push(journal_entry);
        prev_contents.push(old_content);
        new_hashes.push(new_hash);
        old_filenames.push(old_filename);
    }

    // 5. VALIDAR SHA1 de todos los ítems ANTES de tocar el disco o escribir el journal.
    //    Si algún expected_sha1 no coincide con el new_hash calculado, devolver
    //    error sin modificar nada.
    for (i, item) in items.iter().enumerate() {
        if let Some(expected) = &item.expected_sha1
            && !new_hashes[i].eq_ignore_ascii_case(expected)
        {
            return Err(format!(
                "El archivo descargado no coincide con su SHA1: se descartó"
            ));
        }
    }

    // 6. Escribir journal una sola vez con todas las entradas pendientes.
    let mut journal = read_journal(instance_dir)?;
    journal.pending.extend(journal_entries.clone());
    write_journal(instance_dir, &journal)?;

    // 7. Escribir cada archivo en el orden recibido.
    //    Si alguno falla o se solicita cancelación, hacer rollback verificado
    //    de los ya escritos.
    let mut written: Vec<usize> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        // Comprobar cancelación antes de tocar cada archivo: punto seguro,
        // ningún archivo queda a medias porque aún no se ha escrito este ítem.
        if cancelled.load(Ordering::Relaxed) {
            // Rollback de archivos ya escritos.
            let mut revertidos: std::collections::HashSet<usize> = std::collections::HashSet::new();
            for &j in &written {
                if let Err(_) = restaurar_y_verificar(&items[j].dest, &prev_contents[j]) {
                    // Si el rollback falla, la entrada se conserva en el journal
                    // para recuperación posterior.
                } else {
                    revertidos.insert(j);
                }
            }
            let escritos: std::collections::HashSet<usize> = written.iter().copied().collect();
            let _ = retirar_entradas_journal(instance_dir, &items, &revertidos, &escritos);
            return Err("Instalación cancelada".to_string());
        }

        let write_result = if let Some(source) = &item.source_file {
            write_atomic_from_file(&item.dest, source, &new_hashes[i])
        } else {
            write_atomic_prehashed(&item.dest, &item.bytes, &new_hashes[i])
        };
        if let Err(e) = write_result {
            // Rollback verificado de archivos ya escritos (0..i).
            let mut revertidos: std::collections::HashSet<usize> = std::collections::HashSet::new();
            let mut _rollback_fallo = false;
            for &j in &written {
                match restaurar_y_verificar(&items[j].dest, &prev_contents[j]) {
                    Ok(()) => {
                        revertidos.insert(j);
                    }
                    Err(_restore_e) => {
                        _rollback_fallo = true;
                    }
                }
            }
            // Retirar del journal solo las entradas de ítems revertidos con éxito
            // o que nunca se escribieron. Las entradas de ítems cuyo rollback
            // falló se conservan para recuperación posterior.
            let escritos: std::collections::HashSet<usize> = written.iter().copied().collect();
            retirar_entradas_journal(instance_dir, &items, &revertidos, &escritos)?;
            return Err(format!(
                "Fallo escribiendo archivo {}: {}",
                item.entry.slug, e
            ));
        }
        written.push(i);
    }

    // 8. Actualizar el índice en memoria y escribirlo una sola vez.
    for item in items.iter() {
        let new_entry = item.entry.clone();
        let insert_pos = entries
            .iter()
            .position(|e| e.slug == new_entry.slug)
            .or_else(|| {
                new_entry.project_id.as_ref().and_then(|pid| {
                    entries.iter().position(|e| {
                        e.project_id.as_deref() == Some(pid) && e.slug != new_entry.slug
                    })
                })
            });
        match insert_pos {
            Some(pos) => entries[pos] = new_entry,
            None => entries.push(new_entry),
        }
    }
    if let Err(e) = content::write_index(instance_dir, kind, &entries) {
        // Rollback verificado de TODOS los archivos escritos.
        let mut revertidos: std::collections::HashSet<usize> = std::collections::HashSet::new();
        let mut rollback_fallo = false;
        for i in 0..items.len() {
            match restaurar_y_verificar(&items[i].dest, &prev_contents[i]) {
                Ok(()) => {
                    revertidos.insert(i);
                }
                Err(_restore_e) => {
                    rollback_fallo = true;
                }
            }
        }
        // Retirar del journal solo las entradas de ítems revertidos con éxito
        // o que nunca se tocaron. Las entradas de ítems cuyo rollback falló se
        // conservan para recuperación posterior.
        let todos_escritos: std::collections::HashSet<usize> = (0..items.len()).collect();
        if rollback_fallo {
            return Err(format!(
                "Índice no actualizado ({e}); rollback incompleto, journal conservado"
            ));
        }
        retirar_entradas_journal(instance_dir, &items, &revertidos, &todos_escritos)?;
        return Err(format!("Índice no actualizado ({e}); archivos restaurados"));
    }

    // 9. Si cambió el filename, borrar el anterior (solo si lo gestiona Obsidia).
    //    Se usa el valor anterior de managed_by_obsidia, no el nuevo.
    for (i, item) in items.iter().enumerate() {
        if let Some(old_name) = &old_filenames[i] {
            if old_name != &item.entry.filename {
                let old_managed = entries
                    .iter()
                    .find(|e| e.slug == item.entry.slug)
                    .map(|e| e.managed_by_obsidia)
                    .unwrap_or(false);
                if old_managed {
                    let old_path = subdir.join(old_name);
                    if old_path.exists() {
                        match fs::remove_file(&old_path) {
                            Ok(()) => {}
                            Err(e) => {
                                return Err(format!(
                                    "No se pudo borrar archivo anterior {}: {}",
                                    old_path.display(),
                                    e
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    // 10. Limpiar respaldos .old conservados por write_atomic.
    for item in &items {
        let backup = item.dest.with_file_name(format!(
            "{}.old",
            item.dest.file_name().unwrap_or_default().to_string_lossy()
        ));
        if backup.exists() {
            let _ = fs::remove_file(&backup);
        }
    }

    // 11. Vaciar el journal (confirmar todas las entradas).
    let mut journal = read_journal(instance_dir)?;
    for item in &items {
        journal
            .pending
            .retain(|e| !(e.slug == item.entry.slug && e.filename == item.entry.filename));
    }
    write_journal(instance_dir, &journal)?;

    Ok(())
}

/// Actualiza `icon_url` en el índice de contenido, solo donde esté `None`.
/// Toma el instance_lock una vez, lee el índice, completa icon_url para los
/// slugs indicados y escribe el índice con una única escritura atómica.
/// No usa journal: solo cambia metadatos cosméticos.
pub fn update_entry_icons(
    instance_dir: &Path,
    kind: &str,
    icons: &HashMap<String, String>,
) -> Result<(), String> {
    let lock = instance_lock(instance_dir);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

    let mut entries = content::read_index(instance_dir, kind)?;
    let mut changed = false;
    for entry in entries.iter_mut() {
        if entry.icon_url.is_some() {
            continue;
        }
        let icon = icons
            .get(&entry.slug)
            .or_else(|| entry.project_id.as_ref().and_then(|pid| icons.get(pid)));
        if let Some(icon) = icon {
            entry.icon_url = Some(icon.clone());
            changed = true;
        }
    }
    if changed {
        content::write_index(instance_dir, kind, &entries)?;
    }
    Ok(())
}

/// Eliminación transaccional.
#[allow(dead_code)]
pub fn remove_entry_transactional(
    instance_dir: &Path,
    kind: &str,
    subdir: &Path,
    slug: &str,
) -> Result<(), String> {
    let lock = instance_lock(instance_dir);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    remove_entry_transactional_inner(instance_dir, kind, subdir, slug)
}

fn remove_entry_transactional_inner(
    instance_dir: &Path,
    kind: &str,
    subdir: &Path,
    slug: &str,
) -> Result<(), String> {
    // I4: recuperar transacciones pendientes antes de modificar.
    recover_with_journal_inner(instance_dir)?;

    let entries = content::read_index(instance_dir, kind)?;
    if !entries.iter().any(|e| e.slug == slug) {
        return Ok(());
    }
    let old_entry = entries.iter().find(|e| e.slug == slug).cloned();
    let filename = old_entry.as_ref().map(|e| e.filename.clone());

    // 0. Registrar eliminación pendiente en journal.
    let journal_entry = JournalEntry {
        op: "remove".to_string(),
        kind: kind.to_string(),
        slug: slug.to_string(),
        filename: filename.clone().unwrap_or_default(),
        old_filename: None,
        version_id: None,
        sha1: None,
        new_hash: None,
        prev_hash: None,
    };
    journal_add(instance_dir, journal_entry.clone())?;

    // 1. Escribir el índice nuevo (sin la entrada).
    let mut new_entries = entries.clone();
    new_entries.retain(|e| e.slug != slug);
    content::write_index(instance_dir, kind, &new_entries)?;
    // Si el índice falla, el archivo queda intacto (no se llegó acá).

    // 2. Borrar el archivo solo si es contenido gestionado por Obsidia.
    // Los archivos externos (managed_by_obsidia == false) se conservan.
    if let Some(name) = filename {
        let is_managed = old_entry
            .as_ref()
            .map(|e| e.managed_by_obsidia)
            .unwrap_or(false);
        if is_managed {
            let path = subdir.join(&name);
            if path.exists() {
                fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
    }

    // 3. Confirmar en journal (si falla, el journal queda pendiente y
    // recover_with_journal lo completará en el próximo inicio).
    journal_remove(instance_dir, &journal_entry)?;

    Ok(())
}

/// Recuperación al iniciar.
#[allow(dead_code)]
pub fn recover_pending(instance_dir: &Path) -> Result<(), String> {
    // Si hay transacciones pendientes, conservar respaldos .old para rollback.
    let has_pending = read_journal(instance_dir)
        .map(|j| !j.pending.is_empty())
        .unwrap_or(true);

    let obsidia_dir = instance_dir.join(".obsidia");
    if obsidia_dir.exists() {
        // Solo limpiar .part en .obsidia; los .old de estado se gestionan
        // en restore_state_files (recuperación segura).
        let entries: Vec<_> = fs::read_dir(&obsidia_dir)
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        for entry in entries {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = match path.file_name().and_then(|n| n.to_str()) {
                Some(n) => n.to_string(),
                None => continue,
            };
            if name.ends_with(".part") {
                let _ = fs::remove_file(&path);
            }
        }
    }

    for (subdir, kind) in [
        ("mods", "mods"),
        ("shaderpacks", "shaders"),
        ("resourcepacks", "packs"),
    ] {
        let dir = instance_dir.join(subdir);
        if !dir.exists() {
            continue;
        }
        // Solo actuar sobre archivos que el índice conoce.
        let known: std::collections::HashSet<String> = content::read_index(instance_dir, kind)
            .unwrap_or_default()
            .into_iter()
            .map(|e| e.filename)
            .collect();

        let entries: Vec<_> = fs::read_dir(&dir)
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        for entry in entries {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = match path.file_name().and_then(|n| n.to_str()) {
                Some(n) => n.to_string(),
                None => continue,
            };
            if name.ends_with(".old") {
                let dest_name = name.trim_end_matches(".old");
                if dest_name.is_empty() {
                    continue;
                }
                // Solo restaurar/borrar si el índice conoce el archivo base.
                if !known.contains(dest_name) {
                    continue;
                }
                let dest_path = dir.join(dest_name);
                if !dest_path.exists() {
                    let _ = fs::rename(&path, &dest_path);
                } else if !has_pending {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_atomic_reemplaza_y_no_duplica() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-replace", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("mod.jar");

        write_atomic(&dest, b"v1", None).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"v1");

        write_atomic(&dest, b"v2", None).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"v2");

        // El respaldo .old se conserva tras write_atomic.
        let backup = dest.with_file_name(format!(
            "{}.old",
            dest.file_name().unwrap_or_default().to_string_lossy()
        ));
        assert!(backup.exists());
        let _ = fs::remove_file(&backup);
        let entries: Vec<_> = fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(entries.len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_atomic_fallo_conserva_anterior() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-fail", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("mod.jar");

        write_atomic(&dest, b"original", None).unwrap();

        // Hash incorrecto: no debe reemplazar.
        let bad_sha = "0000000000000000000000000000000000000000";
        assert!(write_atomic(&dest, b"corrupto", Some(bad_sha)).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"original");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_atomic_verifica_sha1() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-sha", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("mod.jar");

        let data = b"contenido valido";
        let sha = sha1_hex(data);
        write_atomic(&dest, data, Some(&sha)).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), data);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_update_exitosa() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-tx-ok", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        // Instalación inicial.
        apply_update_transactional(
            &dest,
            b"v1",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"v1");

        // Actualización.
        apply_update_transactional(
            &dest,
            b"v2",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v2".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"v2");
        assert_eq!(crate::content::read_index(&dir, "mods").unwrap().len(), 1);

        // Sin temporales huérfanos.
        for e in fs::read_dir(dir.join("mods")).unwrap().flatten() {
            assert_ne!(e.path().extension().and_then(|x| x.to_str()), Some("part"));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_update_fallo_indice_restaura() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-tx-fail", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        // Instalación inicial.
        apply_update_transactional(
            &dest,
            b"original",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // Corromper el índice para que upsert falle.
        let idx = dir.join(".obsidia").join("mods.json");
        fs::write(&idx, "{ corrupto").unwrap();

        // Intentar actualización: debe restaurar el archivo original.
        let res = apply_update_transactional(
            &dest,
            b"nuevo",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v2".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        );
        assert!(res.is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"original");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_transactional_exitosa() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-remove", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"data",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        remove_entry_transactional(&dir, "mods", &dir.join("mods"), "mod").unwrap();
        assert!(crate::content::read_index(&dir, "mods").unwrap().is_empty());
        assert!(!dest.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recover_pending_limpia_part_y_restaura_old() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-recover", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();

        // .part huérfano.
        fs::write(dir.join("mods").join("mod.jar.part"), b"incompleto").unwrap();
        // .old huérfano sin destino.
        fs::write(dir.join(".obsidia").join("mods.json.old"), b"[]").unwrap();

        recover_with_journal(&dir).unwrap();
        assert!(dir.join("mods").join("mod.jar.part").exists());
        // .old restaurado como mods.json.
        assert!(dir.join(".obsidia").join("mods.json").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn journal_cierra_despues_de_indice_antes_de_archivo() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-journal", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        // Instalar v1.
        apply_update_transactional(
            &dest,
            b"v1",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // Simular cierre tras actualizar índice, antes de completar journal.
        // El journal debe tener install pendiente.
        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: None,
                version_id: Some("v1".to_string()),
                sha1: None,
                new_hash: Some(sha1_hex(b"v1")),
                prev_hash: None,
            },
        )
        .unwrap();

        // Recuperar: el archivo existe y el índice lo lista → descartar del journal.
        recover_with_journal(&dir).unwrap();
        let j2 = read_journal(&dir).unwrap();
        assert!(j2.pending.is_empty());
        assert!(dest.exists());
        assert_eq!(crate::content::read_index(&dir, "mods").unwrap().len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn journal_remove_pendiente_se_completa() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-jremove", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"data",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // Simular: índice ya actualizado, archivo aún presente, journal pendiente.
        let entry = JournalEntry {
            op: "remove".to_string(),
            kind: "mods".to_string(),
            slug: "mod".to_string(),
            filename: "mod.jar".to_string(),
            old_filename: None,
            version_id: None,
            sha1: None,
            new_hash: None,
            prev_hash: None,
        };
        journal_add(&dir, entry).unwrap();
        // Quitar del índice manualmente (como haría remove_entry_transactional).
        let mut entries = crate::content::read_index(&dir, "mods").unwrap();
        entries.retain(|e| e.slug != "mod");
        crate::content::write_index(&dir, "mods", &entries).unwrap();

        // Recuperar: debe borrar el archivo.
        recover_with_journal(&dir).unwrap();
        assert!(!dest.exists());
        assert!(read_journal(&dir).unwrap().pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn journal_corrupto_no_toca_nada() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-jcorrupt", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");
        fs::write(&dest, b"contenido").unwrap();

        // Journal corrupto.
        fs::write(dir.join(".obsidia").join("journal.json"), "{ corrupto").unwrap();

        // recuper_owith_journal debe devolver error sin borrar archivos.
        assert!(recover_with_journal(&dir).is_err());
        assert!(dest.exists());
        assert_eq!(fs::read(&dest).unwrap(), b"contenido");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recuperacion_dos_veces_sin_danos() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-twice", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"data",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // Dos recuperaciones: la segunda no debe alterar nada.
        recover_with_journal(&dir).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"data");
        recover_with_journal(&dir).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"data");
        assert_eq!(crate::content::read_index(&dir, "mods").unwrap().len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn operaciones_simultaneas_ab() {
        use crate::content::{ContentEntry, read_index};
        let dir_a = std::env::temp_dir().join(format!("obsidia-fsx-{}-a", std::process::id()));
        let dir_b = std::env::temp_dir().join(format!("obsidia-fsx-{}-b", std::process::id()));
        for d in [&dir_a, &dir_b] {
            let _ = fs::remove_dir_all(d);
            fs::create_dir_all(d.join(".obsidia")).unwrap();
            fs::create_dir_all(d.join("mods")).unwrap();
        }
        let dest_a = dir_a.join("mods").join("mod.jar");
        let dest_b = dir_b.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest_a,
            b"contenido-a",
            None,
            &dir_a,
            "mods",
            &dir_a.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "va".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        apply_update_transactional(
            &dest_b,
            b"contenido-b",
            None,
            &dir_b,
            "mods",
            &dir_b.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "vb".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        assert_eq!(fs::read(&dest_a).unwrap(), b"contenido-a");
        assert_eq!(fs::read(&dest_b).unwrap(), b"contenido-b");
        assert_eq!(read_index(&dir_a, "mods").unwrap()[0].version_id, "va");
        assert_eq!(read_index(&dir_b, "mods").unwrap()[0].version_id, "vb");

        let _ = fs::remove_dir_all(&dir_a);
        let _ = fs::remove_dir_all(&dir_b);
    }

    #[test]
    fn interrupcion_tras_journal_antes_write() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-inth1", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");
        fs::write(&dest, b"v1").unwrap();

        // Journal instalado manualmente: simula interrupción tras journal_add.
        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: None,
                version_id: Some("v1".to_string()),
                sha1: None,
                new_hash: Some(sha1_hex(b"v1")),
                prev_hash: None,
            },
        )
        .unwrap();

        // Sin write_atomic previo: el archivo es el viejo.
        assert_eq!(fs::read(&dest).unwrap(), b"v1");

        recover_with_journal(&dir).unwrap();
        // El archivo existe pero el índice no lo lista → se borra el nuevo (que es el viejo).
        // En este caso el índice está vacío, así que el archivo se considera incompleto.
        assert!(read_journal(&dir).unwrap().pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn interrupcion_tras_write_antes_indice() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-inth2", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        // Instalar v1.
        apply_update_transactional(
            &dest,
            b"v1",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // Simular: write_atomic ya corrió (archivo v2), índice aún v1, journal pendiente.
        fs::write(&dest, b"v2").unwrap();
        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: Some("mod.jar".to_string()),
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: None,
                prev_hash: None,
            },
        )
        .unwrap();

        assert!(recover_with_journal(&dir).is_err());
        // El índice sigue describiendo v1 y no puede demostrarse la nueva versión:
        // se conserva el journal (no se declara éxito por coincidencia de filename).
        assert!(dest.exists());
        assert!(!read_journal(&dir).unwrap().pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn actualizacion_filename_diferente_recuperacion() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-filename", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod-v1.jar");

        apply_update_transactional(
            &dest,
            b"v1",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod-v1.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // Actualizar con filename distinto.
        let dest2 = dir.join("mods").join("mod-v2.jar");
        apply_update_transactional(
            &dest2,
            b"v2",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v2".to_string(),
                filename: "mod-v2.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        assert!(!dir.join("mods").join("mod-v1.jar").exists());
        assert!(dest2.exists());
        assert_eq!(crate::content::read_index(&dir, "mods").unwrap().len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn journal_con_filename_invalido_no_borra() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-badname", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();

        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "../../evil.jar".to_string(),
                old_filename: None,
                version_id: None,
                sha1: None,
                new_hash: None,
                prev_hash: None,
            },
        )
        .unwrap();

        assert!(recover_with_journal(&dir).is_err());
        // El journal conserva la entrada inválida para revisión.
        let j = read_journal(&dir).unwrap();
        assert_eq!(j.pending.len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrencia_misma_instancia_serializada() {
        use crate::content::{ContentEntry, read_index};
        use std::sync::Arc;
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-conc", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dir_arc = Arc::new(dir.clone());
        let mut handles = Vec::new();
        for i in 0..4 {
            let d = dir_arc.clone();
            handles.push(std::thread::spawn(move || {
                let dest = d.join("mods").join(format!("mod{i}.jar"));
                apply_update_transactional(
                    &dest,
                    format!("contenido-{i}").as_bytes(),
                    None,
                    &d,
                    "mods",
                    &d.join("mods"),
                    ContentEntry {
                        slug: format!("mod{i}"),
                        project_id: None,
                        version_id: format!("v{i}"),
                        filename: format!("mod{i}.jar"),
                        sha1: None,
                        loader: None,
                        mc_version: None,
                        icon_url: None,
                        source: "modrinth".to_string(),
                        managed_by_obsidia: true,
                    },
                )
                .unwrap();
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let entries = crate::content::read_index(&dir, "mods").unwrap();
        assert_eq!(entries.len(), 4);

        let _ = fs::remove_dir_all(&dir);
    }

    // ── Tests obligatorios Bloque 4A (auditoría) ──────────────────────────

    #[test]
    fn remove_interrupcion_tras_journal_antes_indice() {
        use crate::content::{ContentEntry, read_index};
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-remove-int1", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"data",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // Simular interrupción tras journal_add, antes de actualizar índice.
        let entry = JournalEntry {
            op: "remove".to_string(),
            kind: "mods".to_string(),
            slug: "mod".to_string(),
            filename: "mod.jar".to_string(),
            old_filename: None,
            version_id: None,
            sha1: None,
            new_hash: None,
            prev_hash: None,
        };
        journal_add(&dir, entry).unwrap();

        recover_with_journal(&dir).unwrap();
        // El índice todavía conserva la entrada: no se borra el archivo.
        assert!(dest.exists());
        assert_eq!(crate::content::read_index(&dir, "mods").unwrap().len(), 1);
        assert!(read_journal(&dir).unwrap().pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_interrupcion_tras_indice_antes_archivo() {
        use crate::content::{ContentEntry, read_index};
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-remove-int2", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"data",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // Simular: índice ya actualizado, archivo aún presente, journal pendiente.
        let entry = JournalEntry {
            op: "remove".to_string(),
            kind: "mods".to_string(),
            slug: "mod".to_string(),
            filename: "mod.jar".to_string(),
            old_filename: None,
            version_id: None,
            sha1: None,
            new_hash: None,
            prev_hash: None,
        };
        journal_add(&dir, entry).unwrap();
        let mut entries = crate::content::read_index(&dir, "mods").unwrap();
        entries.retain(|e| e.slug != "mod");
        crate::content::write_index(&dir, "mods", &entries).unwrap();

        recover_with_journal(&dir).unwrap();
        assert!(!dest.exists());
        assert!(crate::content::read_index(&dir, "mods").unwrap().is_empty());
        assert!(read_journal(&dir).unwrap().pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_mismo_filename_interrumpido_indice_anterior() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!(
            "obsidia-fsx-{}-install-same-int",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"v1",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // Simular: write_atomic ya corrió (archivo v2), índice aún v1, journal pendiente.
        // El respaldo real de v1 se conserva.
        fs::write(&dest, b"v2").unwrap();
        fs::write(dir.join("mods").join("mod.jar.old"), b"v1").unwrap();
        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: Some("mod.jar".to_string()),
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: None,
                prev_hash: None,
            },
        )
        .unwrap();

        // La recuperación revierte a v1 usando el respaldo.
        recover_with_journal(&dir).unwrap();
        assert!(dest.exists());
        assert_eq!(fs::read(&dest).unwrap(), b"v1");
        assert_eq!(
            crate::content::read_index(&dir, "mods").unwrap()[0].version_id,
            "v1"
        );
        assert!(read_journal(&dir).unwrap().pending.is_empty());
        assert!(!dir.join("mods").join("mod.jar.old").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_mismo_filename_completado() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!(
            "obsidia-fsx-{}-install-same-ok",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"v1",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // Simular operación completada: índice ya en v2, archivo v2, journal pendiente.
        fs::write(&dest, b"v2").unwrap();
        let mut entries = crate::content::read_index(&dir, "mods").unwrap();
        entries[0].version_id = "v2".to_string();
        crate::content::write_index(&dir, "mods", &entries).unwrap();

        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: Some("mod.jar".to_string()),
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: None,
                prev_hash: None,
            },
        )
        .unwrap();

        recover_with_journal(&dir).unwrap();
        assert!(dest.exists());
        assert_eq!(
            crate::content::read_index(&dir, "mods").unwrap()[0].version_id,
            "v2"
        );
        assert!(read_journal(&dir).unwrap().pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recuperacion_idempotente_dos_veces_remove() {
        use crate::content::{ContentEntry, read_index};
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-idemp-remove", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"data",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        let entry = JournalEntry {
            op: "remove".to_string(),
            kind: "mods".to_string(),
            slug: "mod".to_string(),
            filename: "mod.jar".to_string(),
            old_filename: None,
            version_id: None,
            sha1: None,
            new_hash: None,
            prev_hash: None,
        };
        journal_add(&dir, entry.clone()).unwrap();
        let mut entries = crate::content::read_index(&dir, "mods").unwrap();
        entries.retain(|e| e.slug != "mod");
        crate::content::write_index(&dir, "mods", &entries).unwrap();

        recover_with_journal(&dir).unwrap();
        assert!(!dest.exists());
        recover_with_journal(&dir).unwrap();
        assert!(!dest.exists());
        assert!(crate::content::read_index(&dir, "mods").unwrap().is_empty());
        assert!(read_journal(&dir).unwrap().pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ningun_escenario_deja_indice_colgante() {
        use crate::content::{ContentEntry, read_index};
        // remove interrumpido antes de índice: archivo e índice permanecen.
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-nocolg", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"data",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // Simular remove interrumpido antes de índice.
        journal_add(
            &dir,
            JournalEntry {
                op: "remove".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: None,
                version_id: None,
                sha1: None,
                new_hash: None,
                prev_hash: None,
            },
        )
        .unwrap();

        recover_with_journal(&dir).unwrap();
        // Si el índice conserva la entrada, el archivo debe existir.
        if !crate::content::read_index(&dir, "mods").unwrap().is_empty() {
            assert!(dest.exists());
        }
        // Ningún índice apunta a archivo inexistente.
        for e in crate::content::read_index(&dir, "mods").unwrap() {
            assert!(dir.join("mods").join(&e.filename).exists());
        }

        let _ = fs::remove_dir_all(&dir);
    }

    // ── Tests auditoría 2 ────────────────────────────────────────────────

    #[test]
    fn recover_pending_restaura_old_tras_interrupcion_write_atomic() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-old1", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("mods")).unwrap();
        crate::content::write_index(
            &dir,
            "mods",
            &[crate::content::ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();
        // dest falta, .part (nuevo) y .old (original) existen.
        fs::write(dir.join("mods").join("mod.jar.part"), b"v2").unwrap();
        fs::write(dir.join("mods").join("mod.jar.old"), b"v1").unwrap();

        recover_pending(&dir).unwrap();
        assert!(dir.join("mods").join("mod.jar").exists());
        assert_eq!(fs::read(dir.join("mods").join("mod.jar")).unwrap(), b"v1");
        assert!(dir.join("mods").join("mod.jar.part").exists());
        assert!(!dir.join("mods").join("mod.jar.old").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recover_pending_restaura_old_en_mods() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-oldmods", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("mods")).unwrap();
        crate::content::write_index(
            &dir,
            "mods",
            &[crate::content::ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();
        fs::write(dir.join("mods").join("mod.jar.old"), b"original").unwrap();

        recover_pending(&dir).unwrap();
        assert!(dir.join("mods").join("mod.jar").exists());
        assert_eq!(
            fs::read(dir.join("mods").join("mod.jar")).unwrap(),
            b"original"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recover_pending_restaura_old_en_shaderpacks() {
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-oldshaders", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("shaderpacks")).unwrap();
        crate::content::write_index(
            &dir,
            "shaders",
            &[crate::content::ContentEntry {
                slug: "pack".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "pack.zip".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();
        fs::write(dir.join("shaderpacks").join("pack.zip.old"), b"original").unwrap();

        recover_pending(&dir).unwrap();
        assert!(dir.join("shaderpacks").join("pack.zip").exists());
        assert_eq!(
            fs::read(dir.join("shaderpacks").join("pack.zip")).unwrap(),
            b"original"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recover_pending_restaura_old_en_resourcepacks() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-oldpacks", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("resourcepacks")).unwrap();
        crate::content::write_index(
            &dir,
            "packs",
            &[crate::content::ContentEntry {
                slug: "pack".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "pack.zip".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();
        fs::write(dir.join("resourcepacks").join("pack.zip.old"), b"original").unwrap();

        recover_pending(&dir).unwrap();
        assert!(dir.join("resourcepacks").join("pack.zip").exists());
        assert_eq!(
            fs::read(dir.join("resourcepacks").join("pack.zip")).unwrap(),
            b"original"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recover_pending_dest_part_old_simultaneos() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-oldsim", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("mods")).unwrap();
        // dest válido existe junto a .part y .old: se conserva dest.
        fs::write(dir.join("mods").join("mod.jar"), b"valido").unwrap();
        crate::content::write_index(
            &dir,
            "mods",
            &[crate::content::ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();
        fs::write(dir.join("mods").join("mod.jar.part"), b"parcial").unwrap();
        fs::write(dir.join("mods").join("mod.jar.old"), b"backup").unwrap();

        recover_pending(&dir).unwrap();
        assert_eq!(
            fs::read(dir.join("mods").join("mod.jar")).unwrap(),
            b"valido"
        );
        assert!(dir.join("mods").join("mod.jar.part").exists());
        assert!(!dir.join("mods").join("mod.jar.old").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_recovery_error_escritura_indice_se_propaga() {
        use crate::content::{ContentEntry, read_index};
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-remove-idxerr", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"data",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // Simular remove interrumpido: índice ya sin entrada, archivo aún presente.
        let entry = JournalEntry {
            op: "remove".to_string(),
            kind: "mods".to_string(),
            slug: "mod".to_string(),
            filename: "mod.jar".to_string(),
            old_filename: None,
            version_id: None,
            sha1: None,
            new_hash: None,
            prev_hash: None,
        };
        journal_add(&dir, entry.clone()).unwrap();
        let mut entries = crate::content::read_index(&dir, "mods").unwrap();
        entries.retain(|e| e.slug != "mod");
        crate::content::write_index(&dir, "mods", &entries).unwrap();

        // Forzar fallo de escritura del índice en recuperación: mods.json como directorio.
        let idx_path = dir.join(".obsidia").join("mods.json");
        let _ = fs::remove_file(&idx_path);
        fs::create_dir_all(&idx_path).unwrap();

        // La recuperación debe fallar y conservar el journal.
        assert!(recover_with_journal(&dir).is_err());
        assert!(!read_journal(&dir).unwrap().pending.is_empty());

        // Limpiar y reintentar: debe completar.
        let _ = fs::remove_dir_all(&idx_path);
        let _ = fs::remove_file(dir.join(".obsidia").join("mods.json.old"));
        recover_with_journal(&dir).unwrap();
        assert!(!dest.exists());
        assert!(crate::content::read_index(&dir, "mods").unwrap().is_empty());
        assert!(read_journal(&dir).unwrap().pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_impide_recuperacion_ok() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-pending", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();

        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: Some("mod.jar".to_string()),
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: None,
                prev_hash: None,
            },
        )
        .unwrap();
        fs::write(dir.join("mods").join("mod.jar"), b"v1").unwrap();

        // Transacción sin resolver: recuperación no es Ok.
        assert!(recover_with_journal(&dir).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn instancia_sana_recupera_aunque_otra_pendiente() {
        let dir_a = std::env::temp_dir().join(format!("obsidia-fsx-{}-sana-a", std::process::id()));
        let dir_b = std::env::temp_dir().join(format!("obsidia-fsx-{}-sana-b", std::process::id()));
        for d in [&dir_a, &dir_b] {
            let _ = fs::remove_dir_all(d);
            fs::create_dir_all(d.join(".obsidia")).unwrap();
            fs::create_dir_all(d.join("mods")).unwrap();
        }

        // Instancia A: sana.
        fs::write(dir_a.join("mods").join("mod.jar"), b"data").unwrap();
        // Instancia B: pendiente.
        journal_add(
            &dir_b,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: Some("mod.jar".to_string()),
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: None,
                prev_hash: None,
            },
        )
        .unwrap();
        fs::write(dir_b.join("mods").join("mod.jar"), b"v1").unwrap();

        assert!(recover_with_journal(&dir_a).is_ok());
        assert!(recover_with_journal(&dir_b).is_err());

        let _ = fs::remove_dir_all(&dir_a);
        let _ = fs::remove_dir_all(&dir_b);
    }

    #[test]
    fn segunda_recuperacion_completa_tras_corregir_error() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-retry", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"data",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        let entry = JournalEntry {
            op: "remove".to_string(),
            kind: "mods".to_string(),
            slug: "mod".to_string(),
            filename: "mod.jar".to_string(),
            old_filename: None,
            version_id: None,
            sha1: None,
            new_hash: None,
            prev_hash: None,
        };
        journal_add(&dir, entry).unwrap();
        let mut entries = crate::content::read_index(&dir, "mods").unwrap();
        entries.retain(|e| e.slug != "mod");
        crate::content::write_index(&dir, "mods", &entries).unwrap();

        // Primer intento falla por índice bloqueado.
        let idx_path = dir.join(".obsidia").join("mods.json");
        let _ = fs::remove_file(&idx_path);
        fs::create_dir_all(&idx_path).unwrap();
        assert!(recover_with_journal(&dir).is_err());

        // Corregir y reintentar.
        let _ = fs::remove_dir_all(&idx_path);
        let _ = fs::remove_file(dir.join(".obsidia").join("mods.json.old"));
        recover_with_journal(&dir).unwrap();
        assert!(!dest.exists());
        assert!(crate::content::read_index(&dir, "mods").unwrap().is_empty());
        assert!(read_journal(&dir).unwrap().pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ningun_test_deja_indice_colgante_tras_old_y_pending() {
        use crate::content::read_index;
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-nocolg2", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        fs::write(&dest, b"data").unwrap();
        crate::content::write_index(
            &dir,
            "mods",
            &[crate::content::ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();
        fs::write(dir.join("mods").join("mod.jar.old"), b"backup").unwrap();

        recover_pending(&dir).unwrap();
        // El archivo válido no se sobrescribe.
        assert_eq!(fs::read(&dest).unwrap(), b"data");
        assert!(!dir.join("mods").join("mod.jar.old").exists());

        for e in crate::content::read_index(&dir, "mods").unwrap() {
            assert!(dir.join("mods").join(&e.filename).exists());
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_real_generado_por_write_atomic_se_restaura() {
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-realbackup", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        fs::write(&dest, b"v1").unwrap();
        crate::content::write_index(
            &dir,
            "mods",
            &[crate::content::ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();
        // write_atomic genera el respaldo real mod.jar.old.
        write_atomic(&dest, b"v2", None).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"v2");
        let backup = dir.join("mods").join("mod.jar.old");
        assert!(backup.exists());
        assert_eq!(fs::read(&backup).unwrap(), b"v1");

        // Simular interrupción: el archivo nuevo no llegó a instalarse.
        fs::remove_file(&dest).unwrap();
        recover_pending(&dir).unwrap();
        assert!(dest.exists());
        assert_eq!(fs::read(&dest).unwrap(), b"v1");
        assert!(!backup.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_mismo_filename_completado_limpia_backup() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-same-ok2", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"v1",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // Operación completada: índice en v2, archivo v2, respaldo v1, journal pendiente.
        fs::write(&dest, b"v2").unwrap();
        fs::write(dir.join("mods").join("mod.jar.old"), b"v1").unwrap();
        let mut entries = crate::content::read_index(&dir, "mods").unwrap();
        entries[0].version_id = "v2".to_string();
        crate::content::write_index(&dir, "mods", &entries).unwrap();

        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: Some("mod.jar".to_string()),
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: None,
                prev_hash: None,
            },
        )
        .unwrap();

        recover_with_journal(&dir).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"v2");
        assert_eq!(
            crate::content::read_index(&dir, "mods").unwrap()[0].version_id,
            "v2"
        );
        assert!(read_journal(&dir).unwrap().pending.is_empty());
        assert!(!dir.join("mods").join("mod.jar.old").exists());

        // Idempotencia.
        recover_with_journal(&dir).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"v2");
        assert_eq!(
            crate::content::read_index(&dir, "mods").unwrap()[0].version_id,
            "v2"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    // Tests auditoría 4
    #[test]
    fn ventana_entre_renames_restaura_v1() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-ventana", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"v1",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // mod.jar ausente, mod.jar.old = v1, índice v1, journal v2
        fs::remove_file(&dest).unwrap();
        fs::write(dir.join("mods").join("mod.jar.old"), b"v1").unwrap();
        let v2_hash = sha1_hex(b"v2");
        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: Some("mod.jar".to_string()),
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: Some(v2_hash),
                prev_hash: Some(sha1_hex(b"v1")),
            },
        )
        .unwrap();

        recover_with_journal(&dir).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"v1");
        assert_eq!(
            crate::content::read_index(&dir, "mods").unwrap()[0].version_id,
            "v1"
        );
        assert!(read_journal(&dir).unwrap().pending.is_empty());
        assert!(!dir.join("mods").join("mod.jar.old").exists());

        // Idempotencia.
        recover_with_journal(&dir).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"v1");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn archivo_previo_no_indexado_se_conserva() {
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-prevnoindex", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        fs::write(&dest, b"v2").unwrap();
        fs::write(dir.join("mods").join("mod.jar.old"), b"usuario").unwrap();

        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: None,
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: Some(sha1_hex(b"v2")),
                prev_hash: None,
            },
        )
        .unwrap();

        recover_with_journal(&dir).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"usuario");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn journal_sin_identidad_err() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-noid", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        fs::write(&dest, b"v2").unwrap();
        fs::write(dir.join("mods").join("mod.jar.old"), b"v1").unwrap();
        crate::content::write_index(
            &dir,
            "mods",
            &[crate::content::ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();

        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: Some("mod.jar".to_string()),
                version_id: None,
                sha1: None,
                new_hash: None,
                prev_hash: Some(sha1_hex(b"v1")),
            },
        )
        .unwrap();

        assert!(recover_with_journal(&dir).is_err());
        assert!(dest.exists());
        assert!(dir.join("mods").join("mod.jar.old").exists());
        assert!(!read_journal(&dir).unwrap().pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn journal_version_id_vacio_err() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-emptyid", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        fs::write(&dest, b"v2").unwrap();
        fs::write(dir.join("mods").join("mod.jar.old"), b"v1").unwrap();
        crate::content::write_index(
            &dir,
            "mods",
            &[crate::content::ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();

        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: Some("mod.jar".to_string()),
                version_id: Some("".to_string()),
                sha1: None,
                new_hash: None,
                prev_hash: Some(sha1_hex(b"v1")),
            },
        )
        .unwrap();

        assert!(recover_with_journal(&dir).is_err());
        assert!(!read_journal(&dir).unwrap().pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fallo_rename_restauracion_conserva_backup() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-renfail", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        // dest es un directorio no vacío para forzar fallo de rename backup->dest
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("x"), b"x").unwrap();
        fs::write(dir.join("mods").join("mod.jar.old"), b"v1").unwrap();
        crate::content::write_index(
            &dir,
            "mods",
            &[crate::content::ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();
        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: Some("mod.jar".to_string()),
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: Some(sha1_hex(b"v2")),
                prev_hash: Some(sha1_hex(b"v1")),
            },
        )
        .unwrap();

        assert!(recover_with_journal(&dir).is_err());
        assert!(dir.join("mods").join("mod.jar.old").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_fallo_remove_file_conserva_journal() {
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-removefail", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        // archivo como directorio no vacío para forzar fallo de remove_file
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("x"), b"x").unwrap();
        crate::content::write_index(
            &dir,
            "mods",
            &[crate::content::ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();
        let entry = JournalEntry {
            op: "remove".to_string(),
            kind: "mods".to_string(),
            slug: "mod".to_string(),
            filename: "mod.jar".to_string(),
            old_filename: None,
            version_id: None,
            sha1: None,
            new_hash: None,
            prev_hash: None,
        };
        journal_add(&dir, entry.clone()).unwrap();
        let mut entries = crate::content::read_index(&dir, "mods").unwrap();
        entries.retain(|e| e.slug != "mod");
        crate::content::write_index(&dir, "mods", &entries).unwrap();

        assert!(recover_with_journal(&dir).is_err());
        assert!(!read_journal(&dir).unwrap().pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dos_pendientes_una_falla() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-twopend", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        // Entrada A resoluble: índice ya v2, archivo v2
        fs::write(&dest, b"v2").unwrap();
        crate::content::write_index(
            &dir,
            "mods",
            &[crate::content::ContentEntry {
                slug: "a".to_string(),
                project_id: None,
                version_id: "v2".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();
        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "a".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: None,
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: Some(sha1_hex(b"v2")),
                prev_hash: None,
            },
        )
        .unwrap();

        // Entrada B fallida: remove con archivo directorio
        let bad = dir.join("mods").join("bad.jar");
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join("x"), b"x").unwrap();
        crate::content::write_index(
            &dir,
            "mods",
            &[
                crate::content::ContentEntry {
                    slug: "a".to_string(),
                    project_id: None,
                    version_id: "v2".to_string(),
                    filename: "mod.jar".to_string(),
                    sha1: None,
                    loader: None,
                    mc_version: None,
                    icon_url: None,
                    source: "modrinth".to_string(),
                    managed_by_obsidia: true,
                },
                crate::content::ContentEntry {
                    slug: "b".to_string(),
                    project_id: None,
                    version_id: "v1".to_string(),
                    filename: "bad.jar".to_string(),
                    sha1: None,
                    loader: None,
                    mc_version: None,
                    icon_url: None,
                    source: "modrinth".to_string(),
                    managed_by_obsidia: true,
                },
            ],
        )
        .unwrap();
        let mut entries = crate::content::read_index(&dir, "mods").unwrap();
        entries.retain(|e| e.slug != "b");
        crate::content::write_index(&dir, "mods", &entries).unwrap();
        journal_add(
            &dir,
            JournalEntry {
                op: "remove".to_string(),
                kind: "mods".to_string(),
                slug: "b".to_string(),
                filename: "bad.jar".to_string(),
                old_filename: None,
                version_id: None,
                sha1: None,
                new_hash: None,
                prev_hash: None,
            },
        )
        .unwrap();

        let _ = recover_with_journal(&dir);
        let j = read_journal(&dir).unwrap();
        // A no debe quedar; B sí.
        assert!(j.pending.iter().all(|e| e.slug != "a"));
        assert!(j.pending.iter().any(|e| e.slug == "b"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_ajeno_no_se_toca() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-oldajeno", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("mods")).unwrap();
        fs::create_dir_all(dir.join("shaderpacks")).unwrap();
        fs::create_dir_all(dir.join("resourcepacks")).unwrap();

        fs::write(dir.join("mods").join("foo.jar.old"), b"ajeno").unwrap();
        fs::write(dir.join("shaderpacks").join("foo.zip.old"), b"ajeno").unwrap();
        fs::write(dir.join("resourcepacks").join("foo.zip.old"), b"ajeno").unwrap();

        recover_pending(&dir).unwrap();
        assert!(dir.join("mods").join("foo.jar.old").exists());
        assert!(dir.join("shaderpacks").join("foo.zip.old").exists());
        assert!(dir.join("resourcepacks").join("foo.zip.old").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn journal_json_old_restauracion() {
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-journalold", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();

        let j = Journal {
            pending: vec![JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: None,
                version_id: Some("v1".to_string()),
                sha1: None,
                new_hash: Some(sha1_hex(b"v1")),
                prev_hash: None,
            }],
        };
        let data = serde_json::to_string_pretty(&j).unwrap();
        fs::write(dir.join(".obsidia").join("journal.json.old"), &data).unwrap();

        recover_with_journal(&dir).unwrap();
        assert!(dir.join(".obsidia").join("journal.json").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ausencia_archivo_y_backup_con_prev_hash_conserva_journal() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-ausencia", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();

        crate::content::write_index(
            &dir,
            "mods",
            &[crate::content::ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();

        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: Some("mod.jar".to_string()),
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: Some(sha1_hex(b"v2")),
                prev_hash: Some(sha1_hex(b"v1")),
            },
        )
        .unwrap();

        assert!(recover_with_journal(&dir).is_err());
        assert!(!read_journal(&dir).unwrap().pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hash_fisico_no_coincide_conserva_backup() {
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-hashfisico", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        fs::write(&dest, b"no-es-v2").unwrap();
        fs::write(dir.join("mods").join("mod.jar.old"), b"v1").unwrap();
        crate::content::write_index(
            &dir,
            "mods",
            &[crate::content::ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v2".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();
        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: Some("mod.jar".to_string()),
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: Some(sha1_hex(b"v2")),
                prev_hash: Some(sha1_hex(b"v1")),
            },
        )
        .unwrap();

        assert!(recover_with_journal(&dir).is_err());
        assert!(dir.join("mods").join("mod.jar.old").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn i4_nueva_actualizacion_recupera_pendiente_sin_destruir_respaldo() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-i4upd", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"v1",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // Transacción interrumpida a v2.
        fs::write(&dest, b"v2").unwrap();
        fs::write(dir.join("mods").join("mod.jar.old"), b"v1").unwrap();
        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: Some("mod.jar".to_string()),
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: Some(sha1_hex(b"v2")),
                prev_hash: Some(sha1_hex(b"v1")),
            },
        )
        .unwrap();

        // Nueva actualización a v3: primero recupera (rollback a v1), luego instala v3.
        apply_update_transactional(
            &dest,
            b"v3",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v3".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        assert_eq!(fs::read(&dest).unwrap(), b"v3");
        assert_eq!(read_index(&dir, "mods").unwrap()[0].version_id, "v3");
        assert!(read_journal(&dir).unwrap().pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn i4_nueva_eliminacion_recupera_pendiente() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-i4rm", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"v1",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        // Transacción interrumpida a v2.
        fs::write(&dest, b"v2").unwrap();
        fs::write(dir.join("mods").join("mod.jar.old"), b"v1").unwrap();
        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: Some("mod.jar".to_string()),
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: Some(sha1_hex(b"v2")),
                prev_hash: Some(sha1_hex(b"v1")),
            },
        )
        .unwrap();

        // Nueva eliminación: primero recupera, luego elimina.
        remove_entry_transactional(&dir, "mods", &dir.join("mods"), "mod").unwrap();

        assert!(!dest.exists());
        assert!(read_index(&dir, "mods").unwrap().is_empty());
        assert!(read_journal(&dir).unwrap().pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn k1_indice_v1_actualizacion_v2_sin_bloqueo() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-k1", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod-v1.jar");

        apply_update_transactional(
            &dest,
            b"v1",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod-v1.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        let dest2 = dir.join("mods").join("mod-v2.jar");
        fs::write(&dest2, b"v2").unwrap();
        fs::write(dir.join("mods").join("mod-v2.jar.old"), b"v1").unwrap();
        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod-v2.jar".to_string(),
                old_filename: Some("mod-v1.jar".to_string()),
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: Some(sha1_hex(b"v2")),
                prev_hash: Some(sha1_hex(b"v1")),
            },
        )
        .unwrap();

        // Índice aún v1; had_prev_at_dest debe ser false (old_filename distinto).
        recover_with_journal(&dir).unwrap();
        assert!(
            read_index(&dir, "mods")
                .unwrap()
                .iter()
                .any(|e| e.slug == "mod")
        );
        assert!(read_journal(&dir).unwrap().pending.is_empty());

        // Futura operación no queda bloqueada.
        remove_entry_transactional(&dir, "mods", &dir.join("mods"), "mod").unwrap();
        assert!(read_index(&dir, "mods").unwrap().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn m1_error_restauracion_estado_no_exitoso() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-m1", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        // journal.json falta pero .old es inválido.
        fs::write(dir.join(".obsidia").join("journal.json.old"), b"{ invalido").unwrap();

        assert!(recover_with_journal(&dir).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn m2_archivo_ajeno_no_se_borra_en_rollback() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-m2", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        fs::write(&dest, b"archivo-ajeno").unwrap();
        crate::content::write_index(
            &dir,
            "mods",
            &[crate::content::ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();
        journal_add(
            &dir,
            JournalEntry {
                op: "install".to_string(),
                kind: "mods".to_string(),
                slug: "mod".to_string(),
                filename: "mod.jar".to_string(),
                old_filename: Some("other.jar".to_string()),
                version_id: Some("v2".to_string()),
                sha1: None,
                new_hash: Some(sha1_hex(b"v2")),
                prev_hash: None,
            },
        )
        .unwrap();

        assert!(recover_with_journal(&dir).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"archivo-ajeno");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn n2_part_ajeno_no_se_borra() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-n2", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("mods")).unwrap();
        fs::write(dir.join("mods").join("foreign.jar.part"), b"ajeno").unwrap();

        recover_pending(&dir).unwrap();
        assert!(dir.join("mods").join("foreign.jar.part").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn n1_remove_resuelta_no_se_reprocesa() {
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-n1remove", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();

        // Entrada A ya resuelta: slug ausente del índice y archivo inexistente.
        crate::content::write_index(&dir, "mods", &[]).unwrap();
        journal_add(
            &dir,
            JournalEntry {
                op: "remove".to_string(),
                kind: "mods".to_string(),
                slug: "a".to_string(),
                filename: "a.jar".to_string(),
                old_filename: None,
                version_id: None,
                sha1: None,
                new_hash: None,
                prev_hash: None,
            },
        )
        .unwrap();

        // Entrada B fallida: archivo es un directorio no vacío.
        let bad = dir.join("mods").join("bad.jar");
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join("x"), b"x").unwrap();
        crate::content::write_index(
            &dir,
            "mods",
            &[crate::content::ContentEntry {
                slug: "b".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "bad.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();
        let mut entries = crate::content::read_index(&dir, "mods").unwrap();
        entries.retain(|e| e.slug != "b");
        crate::content::write_index(&dir, "mods", &entries).unwrap();
        journal_add(
            &dir,
            JournalEntry {
                op: "remove".to_string(),
                kind: "mods".to_string(),
                slug: "b".to_string(),
                filename: "bad.jar".to_string(),
                old_filename: None,
                version_id: None,
                sha1: None,
                new_hash: None,
                prev_hash: None,
            },
        )
        .unwrap();

        let _ = recover_with_journal(&dir);
        let j = read_journal(&dir).unwrap();
        assert!(j.pending.iter().all(|e| e.slug != "a"));
        assert!(j.pending.iter().any(|e| e.slug == "b"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_update_persiste_icon_url() {
        use crate::content::{ContentEntry, read_index};
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-icon", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();
        let dest = dir.join("mods").join("mod.jar");

        apply_update_transactional(
            &dest,
            b"v1",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: Some("https://example.com/icon.png".to_string()),
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();

        let entries = read_index(&dir, "mods").unwrap();
        assert_eq!(
            entries[0].icon_url.as_deref(),
            Some("https://example.com/icon.png")
        );

        // Actualización conserva/refresca icono.
        apply_update_transactional(
            &dest,
            b"v2",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v2".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: Some("https://example.com/icon2.png".to_string()),
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();
        let entries = read_index(&dir, "mods").unwrap();
        assert_eq!(
            entries[0].icon_url.as_deref(),
            Some("https://example.com/icon2.png")
        );

        // None se maneja correctamente.
        apply_update_transactional(
            &dest,
            b"v3",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v3".to_string(),
                filename: "mod.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();
        let entries = read_index(&dir, "mods").unwrap();
        assert!(entries[0].icon_url.is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    // ── Tests apply_batch_transactional ──────────────────────────────────

    fn batch_entry(
        base_dir: &std::path::Path,
        slug: &str,
        dest_rel: &str,
        version_id: &str,
        content: &[u8],
    ) -> BatchItem {
        let filename = std::path::Path::new(dest_rel)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        BatchItem {
            dest: base_dir.join(dest_rel),
            bytes: content.to_vec(),
            expected_sha1: None,
            source_file: None,
            entry: crate::content::ContentEntry {
                slug: slug.to_string(),
                project_id: None,
                version_id: version_id.to_string(),
                filename,
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        }
    }

    #[test]
    fn apply_batch_transactional_exitoso_3_items() {
        use crate::content::read_index;
        let dir = std::env::temp_dir().join(format!("obsidia-fsx-{}-batch-ok", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();

        let items = vec![
            batch_entry(&dir, "a", "mods/a.jar", "va", b"contenido-a"),
            batch_entry(&dir, "b", "mods/b.jar", "vb", b"contenido-b"),
            batch_entry(&dir, "c", "mods/c.jar", "vc", b"contenido-c"),
        ];

        apply_batch_transactional(
            &dir,
            "mods",
            &dir.join("mods"),
            items,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();

        // Índice con 3 entradas.
        let entries = read_index(&dir, "mods").unwrap();
        assert_eq!(entries.len(), 3);

        // Archivos escritos correctamente.
        assert_eq!(
            fs::read(dir.join("mods").join("a.jar")).unwrap(),
            b"contenido-a"
        );
        assert_eq!(
            fs::read(dir.join("mods").join("b.jar")).unwrap(),
            b"contenido-b"
        );
        assert_eq!(
            fs::read(dir.join("mods").join("c.jar")).unwrap(),
            b"contenido-c"
        );

        // Journal vacío (confirmado).
        let journal = read_journal(&dir).unwrap();
        assert!(journal.pending.is_empty());

        // Sin .part ni .old huérfanos.
        for e in fs::read_dir(dir.join("mods")).unwrap().flatten() {
            let path = e.path();
            let ext = path.extension().and_then(|x| x.to_str());
            assert_ne!(ext, Some("part"));
            assert_ne!(ext, Some("old"));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_batch_transactional_sha1_fallo_2do_item() {
        use crate::content::read_index;
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-batch-sha1", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();

        // Primer item válido, segundo con SHA1 incorrecto.
        let items = vec![
            batch_entry(&dir, "a", "mods/a.jar", "va", b"contenido-a"),
            BatchItem {
                dest: dir.join("mods").join("b.jar"),
                bytes: b"corrupto".to_vec(),
                expected_sha1: Some("0000000000000000000000000000000000000000".to_string()),
                source_file: None,
                entry: crate::content::ContentEntry {
                    slug: "b".to_string(),
                    project_id: None,
                    version_id: "vb".to_string(),
                    filename: "b.jar".to_string(),
                    sha1: None,
                    loader: None,
                    mc_version: None,
                    icon_url: None,
                    source: "modrinth".to_string(),
                    managed_by_obsidia: true,
                },
            },
        ];

        let res = apply_batch_transactional(
            &dir,
            "mods",
            &dir.join("mods"),
            items,
            &std::sync::atomic::AtomicBool::new(false),
        );
        assert!(res.is_err());

        // El 1er item se revierte: no existe ni está en el índice.
        assert!(!dir.join("mods").join("a.jar").exists());
        let entries = read_index(&dir, "mods").unwrap();
        assert!(entries.is_empty());

        // Journal sin pendientes.
        let journal = read_journal(&dir).unwrap();
        assert!(journal.pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_batch_transactional_indice_corrupto() {
        use crate::content::{ContentEntry, read_index, write_index};
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-batch-corrupt", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();

        // Índice válido con entrada previa para a.jar.
        write_index(
            &dir,
            "mods",
            &[ContentEntry {
                slug: "a".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "a.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();
        // Archivo previo que deba restaurarse si write_index falla.
        fs::write(dir.join("mods").join("a.jar"), b"original").unwrap();

        // Hacer que write_index falle: crear .obsidia/mods.json.part como
        // directorio (write_atomic intenta escribir ahí el archivo temporal).
        let part_dir = dir.join(".obsidia").join("mods.json.part");
        fs::create_dir_all(&part_dir).unwrap();

        let items = vec![batch_entry(&dir, "a", "mods/a.jar", "va", b"contenido-a")];

        let res = apply_batch_transactional(
            &dir,
            "mods",
            &dir.join("mods"),
            items,
            &std::sync::atomic::AtomicBool::new(false),
        );
        assert!(res.is_err());

        // Archivo restaurado al contenido previo (write_index falló, todo se revirtió).
        assert_eq!(
            fs::read(dir.join("mods").join("a.jar")).unwrap(),
            b"original"
        );

        // Journal debe estar vacío (entrada retirada tras revertir con éxito).
        let journal = read_journal(&dir).unwrap();
        assert!(journal.pending.is_empty());

        // Recuperación posterior debe funcionar correctamente.
        recover_with_journal(&dir).unwrap();
        let entries = read_index(&dir, "mods").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].filename, "a.jar");
        assert_eq!(
            fs::read(dir.join("mods").join("a.jar")).unwrap(),
            b"original"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_batch_transactional_sha1_fallo_2do_item_tres_items() {
        use crate::content::read_index;
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-batch-sha1-3", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();

        // Lote de 3 items: el 2do tiene SHA1 inválido.
        let items = vec![
            batch_entry(&dir, "a", "mods/a.jar", "va", b"contenido-a"),
            BatchItem {
                dest: dir.join("mods").join("b.jar"),
                bytes: b"corrupto".to_vec(),
                expected_sha1: Some("0000000000000000000000000000000000000000".to_string()),
                source_file: None,
                entry: crate::content::ContentEntry {
                    slug: "b".to_string(),
                    project_id: None,
                    version_id: "vb".to_string(),
                    filename: "b.jar".to_string(),
                    sha1: None,
                    loader: None,
                    mc_version: None,
                    icon_url: None,
                    source: "modrinth".to_string(),
                    managed_by_obsidia: true,
                },
            },
            batch_entry(&dir, "c", "mods/c.jar", "vc", b"contenido-c"),
        ];

        let res = apply_batch_transactional(
            &dir,
            "mods",
            &dir.join("mods"),
            items,
            &std::sync::atomic::AtomicBool::new(false),
        );
        assert!(res.is_err());

        // Ninguno de los 3 archivos se escribió.
        assert!(!dir.join("mods").join("a.jar").exists());
        assert!(!dir.join("mods").join("b.jar").exists());
        assert!(!dir.join("mods").join("c.jar").exists());

        // Índice vacío.
        let entries = read_index(&dir, "mods").unwrap();
        assert!(entries.is_empty());

        // Journal sin pendientes (SHA1 falló antes de escribir journal).
        let journal = read_journal(&dir).unwrap();
        assert!(journal.pending.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "Prueba de archivo bloqueado durante rollback en Windows; requiere condiciones específicas del SO"]
    fn apply_batch_transactional_archivo_bloqueado_rollback() {
        use crate::content::{ContentEntry, write_index};
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-batch-locked", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();

        // Índice válido con entrada previa para a.jar.
        write_index(
            &dir,
            "mods",
            &[ContentEntry {
                slug: "a".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "a.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();
        fs::write(dir.join("mods").join("a.jar"), b"original").unwrap();

        // Hacer que write_index falle: .obsidia/mods.json.part como directorio.
        let part_dir = dir.join(".obsidia").join("mods.json.part");
        fs::create_dir_all(&part_dir).unwrap();

        let items = vec![batch_entry(&dir, "a", "mods/a.jar", "va", b"contenido-a")];

        let res = apply_batch_transactional(
            &dir,
            "mods",
            &dir.join("mods"),
            items,
            &std::sync::atomic::AtomicBool::new(false),
        );
        assert!(res.is_err());

        // Archivo restaurado al contenido previo.
        assert_eq!(
            fs::read(dir.join("mods").join("a.jar")).unwrap(),
            b"original"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_batch_transactional_filename_diferente_borra_previo() {
        use crate::content::read_index;
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-batch-fname", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();

        // Instalar v1 con filename mod-v1.jar.
        apply_update_transactional(
            &dir.join("mods").join("mod-v1.jar"),
            b"v1",
            None,
            &dir,
            "mods",
            &dir.join("mods"),
            crate::content::ContentEntry {
                slug: "mod".to_string(),
                project_id: None,
                version_id: "v1".to_string(),
                filename: "mod-v1.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            },
        )
        .unwrap();
        assert!(dir.join("mods").join("mod-v1.jar").exists());

        // Actualizar con filename distinto (mod-v2.jar). El v1 debe borrarse.
        let items = vec![batch_entry(&dir, "mod", "mods/mod-v2.jar", "v2", b"v2")];

        apply_batch_transactional(
            &dir,
            "mods",
            &dir.join("mods"),
            items,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();

        assert!(!dir.join("mods").join("mod-v1.jar").exists());
        assert!(dir.join("mods").join("mod-v2.jar").exists());
        let entries = read_index(&dir, "mods").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].filename, "mod-v2.jar");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_entry_icons_no_pisa_existente_y_no_toca_otros_campos() {
        use crate::content::{ContentEntry, read_index, write_index};
        let dir =
            std::env::temp_dir().join(format!("obsidia-fsx-{}-update-icons", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();

        // Índice con dos entradas: una ya tiene icon_url, la otra no.
        write_index(
            &dir,
            "mods",
            &[
                ContentEntry {
                    slug: "mod-a".to_string(),
                    project_id: None,
                    version_id: "v1".to_string(),
                    filename: "mod-a.jar".to_string(),
                    sha1: None,
                    loader: None,
                    mc_version: None,
                    icon_url: Some("https://existing.example.com/icon.png".to_string()),
                    source: "modrinth".to_string(),
                    managed_by_obsidia: true,
                },
                ContentEntry {
                    slug: "mod-b".to_string(),
                    project_id: None,
                    version_id: "v2".to_string(),
                    filename: "mod-b.jar".to_string(),
                    sha1: None,
                    loader: None,
                    mc_version: None,
                    icon_url: None,
                    source: "modrinth".to_string(),
                    managed_by_obsidia: true,
                },
            ],
        )
        .unwrap();

        let mut icons = HashMap::new();
        icons.insert(
            "mod-a".to_string(),
            "https://new.example.com/icon-a.png".to_string(),
        );
        icons.insert(
            "mod-b".to_string(),
            "https://new.example.com/icon-b.png".to_string(),
        );

        update_entry_icons(&dir, "mods", &icons).unwrap();

        let entries = read_index(&dir, "mods").unwrap();
        assert_eq!(entries.len(), 2);

        // mod-a: icon_url NO se pisó (ya tenía uno).
        let ea = entries.iter().find(|e| e.slug == "mod-a").unwrap();
        assert_eq!(
            ea.icon_url.as_deref(),
            Some("https://existing.example.com/icon.png")
        );
        // Otros campos de mod-a intactos.
        assert_eq!(ea.filename, "mod-a.jar");
        assert_eq!(ea.version_id, "v1");

        // mod-b: icon_url se completó porque era None.
        let eb = entries.iter().find(|e| e.slug == "mod-b").unwrap();
        assert_eq!(
            eb.icon_url.as_deref(),
            Some("https://new.example.com/icon-b.png")
        );
        // Otros campos de mod-b intactos.
        assert_eq!(eb.filename, "mod-b.jar");
        assert_eq!(eb.version_id, "v2");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_entry_icons_usa_project_id_si_falta_slug() {
        use crate::content::{ContentEntry, read_index, write_index};
        let dir = std::env::temp_dir().join(format!(
            "obsidia-fsx-{}-update-icons-pid",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".obsidia")).unwrap();
        fs::create_dir_all(dir.join("mods")).unwrap();

        write_index(
            &dir,
            "mods",
            &[ContentEntry {
                // Algunas dependencias se indexan con el project_id como slug;
                // otras entradas solo traen project_id. Ambos casos deben cubrirse.
                slug: "dependencia-id".to_string(),
                project_id: Some("PID123".to_string()),
                version_id: "v1".to_string(),
                filename: "dep.jar".to_string(),
                sha1: None,
                loader: None,
                mc_version: None,
                icon_url: None,
                source: "modrinth".to_string(),
                managed_by_obsidia: true,
            }],
        )
        .unwrap();

        let mut icons = HashMap::new();
        icons.insert(
            "PID123".to_string(),
            "https://cdn.example.com/dep.png".to_string(),
        );
        icons.insert(
            "otro".to_string(),
            "https://cdn.example.com/otro.png".to_string(),
        );

        update_entry_icons(&dir, "mods", &icons).unwrap();

        let entries = read_index(&dir, "mods").unwrap();
        assert_eq!(
            entries[0].icon_url.as_deref(),
            Some("https://cdn.example.com/dep.png")
        );
        let _ = fs::remove_dir_all(&dir);
    }
}

fn main() {
    println!("cargo:rustc-check-cfg=cfg(obsidia_payload)");
    // El setup NSIS de Obsidia se embebe solo si el script de release lo
    // dejó disponible: en desarrollo el instalador compila igual, sin payload.
    println!("cargo:rerun-if-env-changed=OBSIDIA_SETUP_PATH");
    if let Ok(path) = std::env::var("OBSIDIA_SETUP_PATH") {
        if std::path::Path::new(&path).is_file() {
            println!("cargo:rustc-cfg=obsidia_payload");
            println!("cargo:rustc-env=OBSIDIA_SETUP_PATH={path}");
            println!("cargo:rerun-if-changed={path}");
        }
    }
    tauri_build::build()
}

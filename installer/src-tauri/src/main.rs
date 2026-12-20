// Instalador de Obsidia: interfaz propia sobre el setup NSIS real.
//
// Modo actualización: si lo invocan con /UPDATE (lo hace tauri-plugin-updater
// desde el launcher), delega esos mismos flags al setup NSIS embebido y sale,
// así el updater conserva su comportamiento in-place de siempre.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a.eq_ignore_ascii_case("/UPDATE")) {
        obsidia_installer_lib::delegate_update(&args);
        std::process::exit(0);
    }
    obsidia_installer_lib::run();
}

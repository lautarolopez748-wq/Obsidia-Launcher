fn main() {
    tauri_build::build();

    // tauri-build 2.7.x solo enlaza su manifiesto de Windows (Common Controls v6)
    // en los binarios, no en el binario de tests. Los tests importan
    // TaskDialogIndirect de comctl32, así que sin el manifiesto fallan al iniciar
    // con STATUS_ENTRYPOINT_NOT_FOUND. Reutilizamos el recurso ya compilado por
    // tauri-build y lo enlazamos también en el resto de los targets (el mismo
    // mecanismo que usa tauri-build 2.8+ con compile_for_everything).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
        for name in ["resource.lib", "libresource.a"] {
            let resource = out_dir.join(name);
            if resource.exists() {
                println!("cargo:rustc-link-arg-tests={}", resource.display());
                break;
            }
        }
    }
}

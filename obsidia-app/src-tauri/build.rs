fn main() {
    // tauri-build 2.7.x compila el manifiesto de Windows (Common Controls v6)
    // dentro de `resource.lib`, pero solo lo enlaza en los binarios
    // (`rustc-link-arg-bins`). Los tests unitarios de la lib y los tests de
    // integración también importan TaskDialogIndirect de comctl32, así que sin
    // el manifiesto fallan al iniciar con STATUS_ENTRYPOINT_NOT_FOUND.
    //
    // Compilamos el recurso de Windows sin el manifiesto y dejamos que el
    // linker lo incruste en todos los targets con `/MANIFEST:EMBED`, el mismo
    // manifiesto por defecto de Tauri.
    let attributes = tauri_build::Attributes::new().windows_attributes(
        tauri_build::WindowsAttributes::new_without_app_manifest(),
    );
    if let Err(error) = tauri_build::try_build(attributes) {
        eprintln!("{error:#}");
        std::process::exit(1);
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let manifest = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap())
            .join("obsidia-app.manifest");
        std::fs::write(
            &manifest,
            r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
        type="win32"
        name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0"
        processorArchitecture="*"
        publicKeyToken="6595b64144ccf1df"
        language="*"
      />
    </dependentAssembly>
  </dependency>
</assembly>
"#,
        )
        .expect("no se pudo escribir el manifiesto de Windows");
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }
}

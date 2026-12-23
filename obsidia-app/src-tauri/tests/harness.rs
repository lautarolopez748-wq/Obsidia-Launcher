// Target de integración mínimo.
//
// Cargo solo acepta `cargo:rustc-link-arg-tests` desde el build script cuando
// existe al menos un target de test en `tests/`. Los tests unitarios de la lib
// y este target de integración necesitan el manifiesto de Windows (Common
// Controls v6) que build.rs enlaza a todos los targets de test.
#[test]
fn harness_de_tests_inicia() {
    assert!(!std::env::consts::OS.is_empty());
}

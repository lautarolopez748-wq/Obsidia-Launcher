# Estado actual de Obsidia Launcher

## Arquitectura
- Aplicación de escritorio para Windows: Tauri 2 (Rust, edición 2024) y frontend SvelteKit + Svelte 5 con Vite 8 y adaptador estático.
- Interfaz principal en una sola ventana (`obsidia-app/src/routes/+page.svelte`) con render propio del DOM y componentes Svelte para barra lateral, selector de bloques, editor de skins y popup de actualización.
- Backend Rust en `obsidia-app/src-tauri/src`:
  - `lib.rs`: comandos Tauri y coordinación general.
  - `auth.rs`: inicio de sesión Microsoft (device code) y tokens en el Credential Manager de Windows.
  - `launcher.rs`, `loader_version.rs`, `instances.rs`, `options.rs`: lanzamiento de Minecraft, runtimes de Java, loaders, instancias y `options.txt`.
  - `content.rs`, `dependencies.rs`, `packs.rs`: catálogo Modrinth, resolución de dependencias, resource packs y shaders.
  - `mrpack.rs`, `mrpack_install.rs`, `modpack_manager.rs`, `oblab.rs`: lectura, instalación transaccional y laboratorio de modpacks.
  - `skin.rs`, `playtime.rs`, `paths.rs`, `fsx.rs`: skins offline, horas jugadas, validación de rutas y escritura atómica.
- Cada perfil usa una instancia aislada. `RunningInstances` impide lanzar dos veces la misma instancia.

## Funcionalidades implementadas
### Perfiles e instancias
- Crear, editar y eliminar perfiles con confirmación; cada uno guarda versión de Minecraft, loader (Vanilla, Fabric o Forge), RAM (2 a 32 GB), Java, pantalla completa y personalización visual.
- Selector de bloques con 25 imágenes locales para el perfil; si no hay skin o imagen, se usa un fallback dibujado por código.
- Migración de perfiles legacy y de mapas de contenido; bloqueo de ejecución simultánea por instancia.
- Lanzamiento Vanilla/Fabric/Forge con resolución automática de la versión de loader y runtime de Java de Mojang (descarga con verificación SHA1) o Java detectado compatible. Detección de Java instalados.
### Cuenta
- Inicio de sesión Microsoft por código de dispositivo; obtención del perfil Xbox/Minecraft, tokens guardados en el Credential Manager de Windows y cierre de sesión.
- Modo offline con nombre local.
### Contenido
- Catálogo Modrinth de mods, shaders, resource packs y modpacks: búsqueda con caché, filtros por versión, loader y categorías, e iconos remotos permitidos por CSP.
- Plan de dependencias con confirmación antes de instalar; descarga con progreso, verificación de integridad y cancelación.
- Listado y eliminación de contenido instalado, actualizaciones de contenido y gestión de conflictos, estado y orden de resource packs.
### Modpacks y Oblab
- Instalación de modpacks `.mrpack` con archivos, overrides y client-overrides, validación de rutas y rollback transaccional con journal en `.obsidia/`.
- Oblab: escanear e inspeccionar modpacks, importar, exportar (`.oblab`, `.mrpack`, `.zip`), actualizar y soltar archivos del Explorador en la ventana.
- Seguimiento de los mods instalados por un modpack para poder desinstalarlos; horas jugadas por instancia.
### Skins
- Editor 3D integrado (skinview3d + three) con modelo Classic/Slim, capas interior/exterior, lápiz, borrador, relleno, cuentagotas, biblioteca y vista previa.
- Hasta 4 skins locales; la skin activa se aplica a la instancia mediante resource pack offline.
### Servidores, ajustes y actualizaciones
- Servidores: alta, edición, baja, ping de disponibilidad y acceso directo para iniciar en ese servidor.
- Ajustes: RAM por defecto, Java, modo ligero y nombre de jugador.
- Updater propio con popup en Inicio: consulta GitHub Releases (`latest.json`), descarga e instala actualizaciones firmadas. La clave pública está en `tauri.conf.json`; la clave privada no se guarda en el repositorio.
- Bloqueo de menú contextual y atajos de recarga (F5, Ctrl+R, Ctrl+F) en producción.
- Escape de HTML para datos externos en Oblab, utilidades y Mi cuenta.

## Protección y seguridad
- CSP restrictiva; tokens de Microsoft en el almacén de credenciales del sistema; sin secretos en el repositorio.
- Descargas limitadas a hosts permitidos sobre HTTPS y verificadas por SHA1/SHA512 y tamaño declarado.
- Instalación de modpacks con validación de traversal, rutas reservadas `.obsidia/`, junctions/symlinks y colisiones, más journal y rollback.

## Pendientes y deuda conocida
- 3 vulnerabilidades npm restantes (`cookie` transitivo en `@sveltejs/kit` y `@sveltejs/adapter-static`): `npm audit fix` no las resuelve; `npm audit fix --force` instala SvelteKit 3 (cambio mayor). Decisión pendiente.
- 2 warnings de `svelte-check` sin efecto funcional: `-webkit-line-clamp` en `BlockPicker.svelte` y `state_referenced_locally` en `SkinEditor.svelte`.
- Warnings preexistentes de Clippy (72 en lib y 142 en lib test, con duplicados) sin errores.
- Quilt y NeoForge se reconocen al leer dependencias de modpacks y filtros, pero no son loaders instalables de instancia (solo Vanilla, Fabric y Forge).
- No hay selector manual de versión de loader: se resuelve automáticamente la más reciente compatible.
- El fallback de skin es un dibujo pixel art propio, no la textura Steve auténtica.

## Pruebas (verificadas localmente)
- `npm run check`: OK, 0 errores y 2 warnings.
- `npm run build`: OK.
- `cargo test --locked`: OK, 372 tests unitarios (371 passed, 1 ignored) y 1 test de integración. El ignored es la prueba de rollback con archivo bloqueado en `fsx.rs`, que requiere condiciones específicas de Windows.
- `cargo clippy --all-targets --locked`: OK (exit 0, solo warnings preexistentes).
- `npm audit`: 3 vulnerabilidades restantes (ver pendientes).
- CI: `.github/workflows/ci.yml` corre en Windows ante push a `master` y de forma manual: `npm ci`, `npm run check`, `npm run build`, `cargo test --locked` y `cargo clippy --all-targets --locked`, sin claves ni publicación.

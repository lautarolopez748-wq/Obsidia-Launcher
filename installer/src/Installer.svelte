<script lang="ts">
  // Instalador propio de Obsidia: 4 pasos según el diseño (Bienvenida,
  // Ubicación, Instalando, Listo). La instalación real la hace el backend
  // Rust ejecutando el setup NSIS embebido en modo silencioso.
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { onMount } from 'svelte';

  // Acceso perezoso a la ventana: en el navegador (preview) no existe y no debe romper el render.
  const win = () => {
    try {
      return getCurrentWindow();
    } catch (e) {
      return null;
    }
  };

  type Info = { version: string; payload: boolean; default_dir: string };

  let step = $state(0); // 0..3
  let dir = $state('');
  let desktopShortcut = $state(true);
  let startMenuShortcut = $state(true);
  let openWhenDone = $state(true);
  let pct = $state(0);
  let stage = $state('');
  let error = $state('');
  let launchError = $state('');

  const steps = ['Bienvenida', 'Ubicación', 'Instalando', 'Listo'];

  let unlisten: (() => void) | null = null;
  onMount(() => {
    invoke<Info>('installer_info')
      .then((info) => {
        if (!dir) dir = info.default_dir;
      })
      .catch(() => {});
    listen('installer-progress', (ev) => {
      const p = (ev.payload || {}) as { pct?: number; stage?: string };
      pct = Math.max(0, Math.min(100, Number(p.pct) || 0));
      if (p.stage) stage = p.stage;
    })
      .then((u) => {
        unlisten = u;
      })
      .catch(() => {});
    return () => {
      if (unlisten) unlisten();
    };
  });

  async function pickDir() {
    const picked = await invoke<string | null>('pick_install_dir', { current: dir || null }).catch(() => null);
    if (picked) dir = picked;
  }

  async function install() {
    if (!dir.trim()) {
      error = 'Elegí una carpeta de instalación.';
      return;
    }
    error = '';
    pct = 0;
    stage = 'Preparando instalador…';
    step = 2;
    try {
      await invoke('install_obsidia', {
        dir: dir.trim(),
        desktopShortcut,
        startMenuShortcut
      });
      pct = 100;
      stage = 'Listo';
      step = 3;
    } catch (e) {
      error = String(e);
    }
  }

  async function finish() {
    launchError = '';
    if (openWhenDone) {
      try {
        await invoke('launch_obsidia', { dir: dir.trim() });
      } catch (e) {
        launchError = String(e);
        return;
      }
    }
    const w = win();
    if (!w) return;
    await w.close().catch(() => {});
  }

  const close = () => {
    const w = win();
    if (w) w.close().catch(() => {});
  };
  const minimize = () => {
    const w = win();
    if (w) w.minimize().catch(() => {});
  };
</script>

<div class="shell">
  <div class="titlebar" data-tauri-drag-region>
    <span class="tb-brand" data-tauri-drag-region>
      <img src="/obsidia-logo.png" alt="" data-tauri-drag-region />
      Instalador de Obsidia
    </span>
    <span class="tb-controls">
      <button type="button" aria-label="Minimizar" onclick={minimize}>&#8211;</button>
      <button type="button" aria-label="Cerrar" onclick={close}>&#10005;</button>
    </span>
  </div>

  <div class="main">
    <aside class="side">
      <div class="brand">
        <div class="halo"><img src="/obsidia-logo.png" alt="Obsidia" /></div>
        <span class="bname">Obsidia</span>
        <span class="bsub">Launcher de Minecraft Java</span>
      </div>
      <div class="steps">
        {#each steps as label, i (label)}
          <div class="step" class:done={i < step} class:current={i === step}>
            <span class="dot">
              {#if i < step}
                <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="3.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 12.5l4.5 4.5L19 7.5" /></svg>
              {:else}
                <span class="num">{i + 1}</span>
              {/if}
            </span>
            {label}
          </div>
        {/each}
      </div>
    </aside>

    <section class="content">
      <span class="eyebrow">Paso {step + 1} de 4</span>

      {#if step === 0}
        <h1>Bienvenido a Obsidia</h1>
        <p class="lead">Este asistente instalará el launcher en tu equipo. Solo te llevará un momento.</p>
        <div class="grow">
          <div class="card features">
            <div class="feat"><span class="diamond"></span><div><div class="ft">Perfiles e instancias</div><div class="fd">Cada versión de Minecraft aparte y ordenada.</div></div></div>
            <div class="feat"><span class="diamond"></span><div><div class="ft">Mods, shaders y packs</div><div class="fd">Descargalos desde Modrinth sin salir del launcher.</div></div></div>
            <div class="feat"><span class="diamond"></span><div><div class="ft">Skins y Oblab</div><div class="fd">Editor de skins en 3D y modpacks listos para compartir.</div></div></div>
          </div>
        </div>
        <div class="actions">
          <button class="btn ghost" type="button" onclick={close}>Cancelar</button>
          <button class="btn primary" type="button" onclick={() => (step = 1)}>Siguiente</button>
        </div>
      {:else if step === 1}
        <h1>¿Dónde instalar Obsidia?</h1>
        <p class="lead">Elegí la carpeta de destino. Podés cambiarla más adelante reinstalando.</p>
        <div class="grow">
          <div class="card">
            <div class="field-label">Carpeta de instalación</div>
            <div class="dirrow">
              <div class="dirbox">
                <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="#a78bfa" stroke-width="2" stroke-linejoin="round" aria-hidden="true"><path d="M3 7a2 2 0 012-2h4l2 2h8a2 2 0 012 2v8a2 2 0 01-2 2H5a2 2 0 01-2-2z" /></svg>
                <span class="dirtext" title={dir}>{dir || '…'}</span>
              </div>
              <button class="btn ghost small" type="button" onclick={pickDir}>Examinar</button>
            </div>
            <div class="checks">
              <label><input type="checkbox" bind:checked={desktopShortcut} />Crear acceso directo en el escritorio</label>
              <label><input type="checkbox" bind:checked={startMenuShortcut} />Agregar al menú Inicio</label>
            </div>
          </div>
        </div>
        <div class="actions">
          <button class="btn ghost" type="button" onclick={() => (step = 0)}>Atrás</button>
          <button class="btn primary" type="button" onclick={install}>Instalar</button>
        </div>
      {:else if step === 2}
        <h1>Instalando Obsidia</h1>
        <p class="lead">Copiando archivos y preparando el launcher. No cierres esta ventana.</p>
        <div class="grow">
          <div class="card">
            {#if error}
              <div class="errbox">
                <span class="mark">!</span>
                <div>
                  <div class="ft">No se pudo instalar</div>
                  <div class="errmsg">{error}</div>
                </div>
              </div>
              <div class="actions inside">
                <button class="btn ghost" type="button" onclick={() => { error = ''; step = 1; }}>Volver</button>
                <button class="btn primary" type="button" onclick={install}>Reintentar</button>
              </div>
            {:else}
              <div class="prow">
                <span class="stage">{stage || 'Copiando archivos…'}</span>
                <span class="big">{pct}<small>%</small></span>
              </div>
              <div class="bar"><i style:width="{pct}%"></i></div>
              <div class="files">
                <div class="file" class:on={pct < 85}><i></i>obsidia-app.exe</div>
                <div class="file" class:on={pct >= 85 && pct < 97}><i></i>registro y WebView2</div>
                <div class="file" class:on={pct >= 97}><i></i>accesos directos</div>
              </div>
            {/if}
          </div>
        </div>
        {#if !error}
          <div class="actions">
            <button class="btn ghost" type="button" disabled>Cancelar</button>
            <button class="btn primary" type="button" disabled>Siguiente</button>
          </div>
        {/if}
      {:else}
        <h1>Obsidia está listo</h1>
        <p class="lead">La instalación terminó correctamente. Ya podés abrir el launcher y jugar.</p>
        <div class="grow">
          <div class="card done">
            <div class="done-row">
              <span class="check">
                <svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 12.5l4.5 4.5L19 7.5" /></svg>
              </span>
              <div>
                <div class="ft">Instalación completada</div>
                <div class="fd">{dir}</div>
              </div>
            </div>
            <label class="opencheck"><input type="checkbox" bind:checked={openWhenDone} />Abrir Obsidia al terminar</label>
            {#if launchError}<div class="launch-err">{launchError}</div>{/if}
          </div>
        </div>
        <div class="actions">
          <button class="btn primary" type="button" onclick={finish}>Finalizar</button>
        </div>
      {/if}
    </section>
  </div>
</div>

<style>
  :global(*) {
    box-sizing: border-box;
  }
  :global(html, body) {
    margin: 0;
    height: 100%;
    background: #080a14;
    overflow: hidden;
  }
  :global(#app) {
    height: 100%;
  }

  .shell {
    width: 100%;
    height: 100vh;
    display: flex;
    flex-direction: column;
    background:
      radial-gradient(420px 300px at 0% 0%, rgba(139, 92, 246, 0.3), transparent 70%),
      radial-gradient(380px 280px at 100% 100%, rgba(217, 70, 239, 0.2), transparent 70%),
      #080a14;
    font-family: Inter, 'Segoe UI', system-ui, sans-serif;
    color: #f4f5ff;
    user-select: none;
    -webkit-user-select: none;
  }

  .titlebar {
    height: 36px;
    flex: none;
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 0 14px;
    font-size: 12px;
    color: #9ba1bd;
  }
  .tb-brand {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .tb-brand img {
    width: 15px;
    height: 15px;
    object-fit: contain;
  }
  .tb-controls {
    display: flex;
    gap: 4px;
  }
  .tb-controls button {
    width: 34px;
    height: 24px;
    display: grid;
    place-items: center;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: #9ba1bd;
    font-size: 13px;
    cursor: pointer;
  }
  .tb-controls button:hover {
    background: rgba(255, 255, 255, 0.08);
    color: #f4f5ff;
  }

  .main {
    flex: 1;
    display: flex;
    min-height: 0;
  }

  .side {
    width: 240px;
    flex: none;
    padding: 18px 28px 28px;
    background: rgba(255, 255, 255, 0.02);
    border-right: 1px solid rgba(255, 255, 255, 0.07);
    display: flex;
    flex-direction: column;
  }
  .brand {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    margin-bottom: 34px;
  }
  .halo {
    width: 96px;
    height: 96px;
    display: flex;
    align-items: center;
    justify-content: center;
    background: radial-gradient(circle, rgba(168, 85, 247, 0.5), transparent 68%);
  }
  .halo img {
    width: 76px;
    height: 76px;
    object-fit: contain;
    filter: drop-shadow(0 6px 16px rgba(168, 85, 247, 0.6));
  }
  .bname {
    font: 700 22px Sora, Inter, sans-serif;
    color: #f4f5ff;
  }
  .bsub {
    font-size: 12px;
    color: #9ba1bd;
  }
  .steps {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: 22px;
  }
  .steps::before {
    content: '';
    position: absolute;
    left: 10px;
    top: 12px;
    bottom: 12px;
    width: 2px;
    background: #23273f;
  }
  .step {
    position: relative;
    display: flex;
    align-items: center;
    gap: 14px;
    font-size: 13px;
    font-weight: 500;
    color: #8a90aa;
  }
  .step.done {
    color: #c9cde2;
  }
  .step.current {
    font-weight: 600;
    color: #f4f5ff;
  }
  .dot {
    width: 22px;
    height: 22px;
    box-sizing: border-box;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    background: #0c0f1f;
    border: 2px solid #343958;
  }
  .step.done .dot {
    background: linear-gradient(135deg, #7c4dff, #c026d3);
    border: 0;
  }
  .step.current .dot {
    border: 2px solid #22d3ee;
    box-shadow: 0 0 12px rgba(34, 211, 238, 0.45);
  }
  .num {
    font: 600 11px Inter, sans-serif;
    color: #8a90aa;
  }
  .step.current .num {
    color: #22d3ee;
  }

  .content {
    flex: 1;
    min-width: 0;
    padding: 28px 36px;
    display: flex;
    flex-direction: column;
  }
  .eyebrow {
    font-size: 11px;
    letter-spacing: 0.1em;
    text-transform: uppercase;
    color: #22d3ee;
    font-weight: 600;
    margin-bottom: 10px;
  }
  h1 {
    margin: 0 0 8px;
    font: 700 26px Sora, Inter, sans-serif;
    color: #f4f5ff;
  }
  .lead {
    margin: 0 0 20px;
    font-size: 14px;
    line-height: 1.6;
    color: #9ba1bd;
  }
  .grow {
    flex: 1;
    min-height: 0;
  }
  .card {
    background: rgba(255, 255, 255, 0.04);
    border: 1px solid rgba(255, 255, 255, 0.09);
    border-radius: 14px;
    backdrop-filter: blur(12px);
    padding: 20px;
  }
  .features {
    display: flex;
    flex-direction: column;
    gap: 16px;
  }
  .feat {
    display: flex;
    gap: 14px;
  }
  .diamond {
    flex: none;
    width: 8px;
    height: 8px;
    margin-top: 5px;
    transform: rotate(45deg);
    background: linear-gradient(135deg, #8b5cf6, #d946ef);
  }
  .ft {
    font-size: 13px;
    font-weight: 600;
    color: #f4f5ff;
  }
  .fd {
    font-size: 12px;
    line-height: 1.5;
    color: #9ba1bd;
    margin-top: 2px;
    word-break: break-all;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 10px;
  }
  .actions.inside {
    margin-top: 16px;
  }
  .btn {
    height: 42px;
    padding: 0 24px;
    border-radius: 10px;
    font: 600 13px Inter, 'Segoe UI', sans-serif;
    cursor: pointer;
  }
  .btn.small {
    height: 42px;
    padding: 0 24px;
  }
  .btn.ghost {
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid rgba(255, 255, 255, 0.12);
    color: #d8dbee;
  }
  .btn.ghost:hover {
    background: rgba(255, 255, 255, 0.09);
  }
  .btn.primary {
    background: linear-gradient(135deg, #7c4dff, #c026d3);
    border: 0;
    color: #fff;
    box-shadow: 0 6px 20px rgba(139, 92, 246, 0.35);
  }
  .btn.primary:hover {
    filter: brightness(1.08);
  }
  .btn:disabled {
    opacity: 0.4;
    cursor: default;
    box-shadow: none;
  }
  .field-label {
    font-size: 11px;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: #9ba1bd;
    font-weight: 600;
    margin-bottom: 10px;
  }
  .dirrow {
    display: flex;
    gap: 10px;
  }
  .dirbox {
    flex: 1;
    min-width: 0;
    height: 42px;
    border-radius: 10px;
    background: rgba(0, 0, 0, 0.35);
    border: 1px solid rgba(139, 92, 246, 0.5);
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 0 14px;
    font-size: 13px;
    color: #f4f5ff;
  }
  .dirtext {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .checks {
    display: flex;
    flex-direction: column;
    gap: 12px;
    margin: 18px 4px 0;
  }
  .checks label,
  .opencheck {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 13px;
    color: #d8dbee;
    cursor: pointer;
  }
  .checks input,
  .opencheck input {
    width: 16px;
    height: 16px;
    accent-color: #8b5cf6;
    margin: 0;
  }
  .prow {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    margin-bottom: 12px;
  }
  .stage {
    font-size: 13px;
    color: #d8dbee;
  }
  .big {
    font: 700 28px Sora, Inter, sans-serif;
    color: #f4f5ff;
  }
  .big small {
    font-size: 16px;
    color: #22d3ee;
  }
  .bar {
    height: 10px;
    border-radius: 5px;
    background: rgba(255, 255, 255, 0.08);
    overflow: hidden;
  }
  .bar i {
    display: block;
    height: 100%;
    border-radius: 5px;
    background: linear-gradient(90deg, #7c4dff, #d946ef);
    box-shadow: 0 0 14px rgba(217, 70, 239, 0.6);
    transition: width 0.2s linear;
  }
  .files {
    margin-top: 18px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .file {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 12px;
    color: #9ba1bd;
  }
  .file i {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: #8b5cf6;
  }
  .file.on {
    color: #f4f5ff;
  }
  .file.on i {
    background: #22d3ee;
  }
  .errbox {
    display: flex;
    align-items: center;
    gap: 14px;
  }
  .mark {
    width: 36px;
    height: 36px;
    flex: none;
    border-radius: 50%;
    background: rgba(251, 113, 133, 0.12);
    border: 2px solid #fb7185;
    display: flex;
    align-items: center;
    justify-content: center;
    font: 700 16px Sora, sans-serif;
    color: #fb7185;
  }
  .errmsg {
    font-size: 12px;
    color: #9ba1bd;
    margin-top: 2px;
    word-break: break-word;
    max-height: 90px;
    overflow: auto;
  }
  .done {
    display: flex;
    flex-direction: column;
    gap: 18px;
    padding: 22px;
  }
  .done-row {
    display: flex;
    align-items: center;
    gap: 16px;
  }
  .check {
    width: 56px;
    height: 56px;
    flex: none;
    border-radius: 50%;
    background: linear-gradient(135deg, #7c4dff, #c026d3);
    box-shadow: 0 0 28px rgba(168, 85, 247, 0.55);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .launch-err {
    margin-left: 26px;
    font-size: 12px;
    color: #fb7185;
  }
</style>

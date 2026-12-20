<script lang="ts">
  // Pop-up de actualización con máquina de estados simple:
  // disponible → descargando → instalando → reiniciando, o error en cualquier punto.
  // La instalación la hace el backend (tauri-plugin-updater): en Windows lanza el
  // instalador NSIS en modo quiet con /UPDATE y /R, cierra la app y la vuelve a
  // abrir sola. Este componente solo refleja el progreso real por eventos.
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import { onMount } from 'svelte';

  let {
    info,
    onclose
  }: {
    info: { version: string; current_version: string; body?: string | null };
    onclose: () => void;
  } = $props();

  type Stage = 'disponible' | 'descargando' | 'instalando' | 'reiniciando' | 'error';
  let stage = $state<Stage>('disponible');
  let done = $state(0);
  let total = $state(0);
  let errorMsg = $state('');

  const pct = $derived(total > 0 ? Math.min(100, Math.round((done / total) * 100)) : 0);
  const mb = (n: number) => (n / (1024 * 1024)).toFixed(1);
  const v = (x: string) => (!x ? '?' : x.startsWith('v') ? x : 'v' + x);
  // Solo se puede cerrar cuando no hay una instalación en curso.
  const closable = $derived(stage === 'disponible' || stage === 'error');

  let unlisteners: Array<() => void> = [];
  onMount(() => {
    let alive = true;
    const add = (p: Promise<() => void>) =>
      p.then((u) => {
        if (alive) unlisteners.push(u);
        else u();
      }).catch(() => {});
    add(
      listen('app-update-progress', (ev) => {
        const p = (ev.payload || {}) as { done?: number; total?: number };
        done = Number(p.done) || 0;
        total = Number(p.total) || 0;
        stage = 'descargando';
      })
    );
    add(listen('app-update-installing', () => { stage = 'instalando'; }));
    add(listen('app-update-restarting', () => { stage = 'reiniciando'; }));
    add(
      listen('app-update-error', (ev) => {
        errorMsg = String(ev.payload || 'Error desconocido');
        stage = 'error';
      })
    );
    return () => {
      alive = false;
      for (const u of unlisteners) {
        try { u(); } catch (e) {}
      }
      unlisteners = [];
    };
  });

  async function startUpdate() {
    if (stage === 'descargando' || stage === 'instalando' || stage === 'reiniciando') return;
    stage = 'descargando';
    done = 0;
    total = 0;
    errorMsg = '';
    try {
      await invoke('install_app_update');
    } catch (e) {
      errorMsg = String(e);
      stage = 'error';
    }
  }

  async function cancelUpdate() {
    try { await invoke('cancel_app_update'); } catch (e) {}
    // Vuelve a la app normal: la descarga es en memoria y al abortar no queda
    // ningún archivo parcial ni estado pendiente.
    onclose();
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === 'Escape' && closable) onclose();
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="up-back">
  <div class="up-card" role="dialog" aria-modal="true" aria-label="Actualización de Obsidia">
    {#if closable}
      <button class="up-x" type="button" aria-label="Cerrar" onclick={onclose}>&#10005;</button>
    {/if}

    <div class="up-logo"><img src="/images/obsidia-logo.png" alt="Obsidia" /></div>

    {#if stage === 'disponible'}
      <span class="up-badge">Nueva versión</span>
      <h1>Hay una actualización disponible</h1>
      <p>
        Obsidia {v(info.version)} ya está lista para instalar. Podés actualizar ahora o seguir usando
        tu versión actual.
      </p>
      <div class="up-versions">
        <div class="side">
          <div class="lbl">Tu versión</div>
          <div class="val">{v(info.current_version)}</div>
        </div>
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="#9ba1bd" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 12h14M13 6l6 6-6 6" /></svg>
        <div class="side right">
          <div class="lbl new">Nueva versión</div>
          <div class="val new">{v(info.version)}</div>
        </div>
      </div>
      <div class="up-actions">
        <button class="up-btn ghost" type="button" onclick={onclose}>Seguir con esta versión</button>
        <button class="up-btn primary" type="button" onclick={startUpdate}>Actualizar ahora</button>
      </div>
    {:else if stage === 'descargando'}
      <span class="up-badge">Descargando</span>
      <h1>Descargando la actualización</h1>
      <p>Obsidia {v(info.version)} se está descargando. Podés seguir en esta ventana hasta que termine.</p>
      <div class="up-progress">
        <div class="row">
          <span>{total > 0 ? `${mb(done)} MB de ${mb(total)} MB` : `${mb(done)} MB descargados`}</span>
          <span class="pct">{pct}%</span>
        </div>
        <div class="bar"><i style:width="{pct}%"></i></div>
      </div>
      <div class="up-actions">
        <button class="up-btn ghost" type="button" onclick={cancelUpdate}>Cancelar</button>
      </div>
    {:else if stage === 'instalando'}
      <span class="up-badge">Instalando</span>
      <h1>Instalando la actualización</h1>
      <p>No cierres esta ventana. Obsidia se reiniciará sola cuando termine.</p>
      <div class="up-progress">
        <div class="row"><span>Aplicando cambios…</span><span class="pct"></span></div>
        <div class="bar"><i style:width="100%"></i></div>
      </div>
      <div class="up-actions"><div class="up-note">Este paso no se puede cancelar.</div></div>
    {:else if stage === 'reiniciando'}
      <span class="up-badge">Listo</span>
      <h1>Actualización lista</h1>
      <p>Obsidia se reiniciará en unos segundos para terminar de aplicar los cambios.</p>
      <div class="up-done">
        <span class="check">
          <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 12.5l4.5 4.5L19 7.5" /></svg>
        </span>
        <div class="txt">
          <div class="t1">{v(info.version)} instalada</div>
          <div class="t2">Todo salió bien</div>
        </div>
      </div>
      <div class="up-actions"><div class="up-note">Reiniciando…</div></div>
    {:else}
      <span class="up-badge error">Error</span>
      <h1>No se pudo actualizar</h1>
      <p>Algo falló durante la descarga. Tu versión actual sigue funcionando con normalidad.</p>
      <div class="up-error">
        <span class="mark">!</span>
        <div class="txt">
          <div class="t1">Error de conexión</div>
          <div class="t2" title={errorMsg}>{errorMsg}</div>
        </div>
      </div>
      <div class="up-actions">
        <button class="up-btn ghost" type="button" onclick={onclose}>Seguir con esta versión</button>
        <button class="up-btn primary" type="button" onclick={startUpdate}>Reintentar</button>
      </div>
    {/if}
  </div>
</div>

<style>
  .up-back {
    position: fixed;
    inset: 0;
    z-index: 120;
    display: flex;
    align-items: center;
    justify-content: center;
    background: rgba(5, 6, 12, 0.72);
    font-family: Inter, 'Segoe UI', system-ui, sans-serif;
  }
  .up-card {
    position: relative;
    width: 480px;
    height: 440px;
    box-sizing: border-box;
    padding: 28px 32px;
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    background:
      radial-gradient(360px 260px at 50% 0%, rgba(139, 92, 246, 0.32), transparent 70%),
      radial-gradient(320px 240px at 100% 100%, rgba(217, 70, 239, 0.2), transparent 70%),
      #080a14;
    border: 1px solid rgba(255, 255, 255, 0.1);
    border-radius: 16px;
    overflow: hidden;
    box-shadow: 0 30px 80px rgba(0, 0, 0, 0.6);
  }
  .up-x {
    position: absolute;
    top: 12px;
    right: 12px;
    width: 32px;
    height: 32px;
    border-radius: 8px;
    border: 0;
    background: transparent;
    color: #9ba1bd;
    font-size: 14px;
    cursor: pointer;
  }
  .up-x:hover { background: rgba(255, 255, 255, 0.07); color: #f4f5ff; }
  .up-logo {
    width: 84px;
    height: 84px;
    flex: none;
    display: flex;
    align-items: center;
    justify-content: center;
    background: radial-gradient(circle, rgba(168, 85, 247, 0.5), transparent 68%);
  }
  .up-logo img {
    width: 66px;
    height: 66px;
    object-fit: contain;
    filter: drop-shadow(0 6px 16px rgba(168, 85, 247, 0.6));
  }
  .up-badge {
    margin-top: 12px;
    height: 24px;
    padding: 0 12px;
    border-radius: 12px;
    display: inline-flex;
    align-items: center;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.1em;
    text-transform: uppercase;
    color: #22d3ee;
    background: rgba(34, 211, 238, 0.1);
    border: 1px solid rgba(34, 211, 238, 0.35);
  }
  .up-badge.error {
    color: #fb7185;
    background: rgba(251, 113, 133, 0.1);
    border-color: rgba(251, 113, 133, 0.4);
  }
  h1 {
    margin: 12px 0 8px;
    font: 700 23px Sora, Inter, sans-serif;
    color: #f4f5ff;
  }
  p {
    margin: 0;
    max-width: 380px;
    font-size: 14px;
    line-height: 1.6;
    color: #9ba1bd;
  }
  .up-versions {
    margin-top: 20px;
    width: 100%;
    height: 64px;
    box-sizing: border-box;
    padding: 0 24px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    background: rgba(255, 255, 255, 0.04);
    border: 1px solid rgba(255, 255, 255, 0.09);
    border-radius: 14px;
  }
  .up-versions .side { text-align: left; }
  .up-versions .side.right { text-align: right; }
  .up-versions .lbl {
    font-size: 11px;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: #9ba1bd;
    font-weight: 600;
  }
  .up-versions .lbl.new { color: #22d3ee; }
  .up-versions .val {
    font: 600 15px Sora, Inter, sans-serif;
    color: #d8dbee;
    margin-top: 2px;
  }
  .up-versions .val.new { color: #f4f5ff; }
  .up-actions {
    margin-top: 22px;
    width: 100%;
    display: flex;
    gap: 10px;
  }
  .up-btn {
    flex: 1;
    height: 44px;
    border-radius: 10px;
    cursor: pointer;
    font: 600 13px Inter, 'Segoe UI', sans-serif;
  }
  .up-btn.ghost {
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid rgba(255, 255, 255, 0.12);
    color: #d8dbee;
  }
  .up-btn.ghost:hover { background: rgba(255, 255, 255, 0.09); }
  .up-btn.primary {
    border: 0;
    background: linear-gradient(135deg, #7c4dff, #c026d3);
    color: #fff;
    box-shadow: 0 6px 20px rgba(139, 92, 246, 0.35);
  }
  .up-btn.primary:hover { filter: brightness(1.08); }
  .up-progress {
    display: flex;
    align-items: center;
    box-sizing: border-box;
    width: 100%;
    height: 64px;
    padding: 0 24px;
    background: rgba(255, 255, 255, 0.04);
    border: 1px solid rgba(255, 255, 255, 0.09);
    border-radius: 14px;
    margin-top: 20px;
    flex-direction: column;
    justify-content: center;
    gap: 8px;
  }
  .up-progress .row {
    width: 100%;
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    font-size: 12px;
    color: #9ba1bd;
  }
  .up-progress .pct { font: 700 14px Sora, Inter, sans-serif; color: #f4f5ff; }
  .up-progress .bar {
    width: 100%;
    height: 8px;
    border-radius: 4px;
    background: rgba(255, 255, 255, 0.08);
    overflow: hidden;
  }
  .up-progress .bar i {
    display: block;
    height: 100%;
    border-radius: 4px;
    background: linear-gradient(90deg, #7c4dff, #d946ef);
    box-shadow: 0 0 12px rgba(217, 70, 239, 0.6);
    transition: width 0.15s linear;
  }
  .up-actions .up-note {
    flex: 1;
    height: 44px;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 13px;
    color: #9ba1bd;
  }
  .up-done {
    display: flex;
    align-items: center;
    box-sizing: border-box;
    width: 100%;
    height: 64px;
    padding: 0 24px;
    background: rgba(255, 255, 255, 0.04);
    border: 1px solid rgba(255, 255, 255, 0.09);
    border-radius: 14px;
    margin-top: 20px;
    gap: 14px;
  }
  .up-done .check {
    width: 36px;
    height: 36px;
    flex: none;
    border-radius: 50%;
    background: linear-gradient(135deg, #7c4dff, #c026d3);
    box-shadow: 0 0 18px rgba(168, 85, 247, 0.5);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .up-done .txt { text-align: left; }
  .up-done .t1 { font-size: 14px; font-weight: 600; color: #f4f5ff; }
  .up-done .t2 { font-size: 12px; color: #9ba1bd; margin-top: 2px; }
  .up-error {
    display: flex;
    align-items: center;
    box-sizing: border-box;
    width: 100%;
    min-height: 64px;
    padding: 10px 24px;
    background: rgba(255, 255, 255, 0.04);
    border: 1px solid rgba(255, 255, 255, 0.09);
    border-radius: 14px;
    margin-top: 20px;
    gap: 14px;
  }
  .up-error .mark {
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
  .up-error .txt { text-align: left; min-width: 0; }
  .up-error .t1 { font-size: 14px; font-weight: 600; color: #f4f5ff; }
  .up-error .t2 {
    font-size: 12px;
    color: #9ba1bd;
    margin-top: 2px;
    max-height: 54px;
    overflow: auto;
    word-break: break-word;
  }
</style>

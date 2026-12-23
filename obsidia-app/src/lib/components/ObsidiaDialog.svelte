<script>
  // Diálogo propio de Obsidia: un solo componente para pedir texto,
  // confirmar y avisar. Lo controla `dialog.svelte.js`, que expone las
  // funciones con promesas; acá solo se dibuja y se resuelve la respuesta.
  import { dialogState, resolveDialog } from '$lib/dialog.svelte.js';

  /** @type {HTMLDivElement | null} */
  let cardEl = $state(null);
  /** @type {HTMLInputElement | null} */
  let inputEl = $state(null);
  /** @type {HTMLButtonElement | null} */
  let acceptBtn = $state(null);
  /** @type {HTMLButtonElement | null} */
  let cancelBtn = $state(null);
  let value = $state('');

  const req = $derived(dialogState.current);

  // Al abrir: foco inicial (en borrados, Cancelar) y al cerrar: devolver el
  // foco a donde estaba antes.
  $effect(() => {
    const request = req;
    if (!request) return;
    const prev = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (request.kind === 'text') {
      value = request.initialValue;
      if (inputEl) {
        // Sincroniza el DOM antes de seleccionar: el flush de estado llega después.
        inputEl.value = request.initialValue;
        inputEl.focus();
        inputEl.select();
      }
    } else if (request.kind === 'confirm' && request.danger) {
      cancelBtn?.focus();
    } else {
      acceptBtn?.focus();
    }
    return () => {
      if (prev && prev.isConnected) prev.focus();
    };
  });

  function accept() {
    const request = dialogState.current;
    if (!request) return;
    resolveDialog(request.id, request.kind === 'text' ? value : true);
  }

  function cancel() {
    const request = dialogState.current;
    if (!request) return;
    resolveDialog(request.id, request.kind === 'text' ? null : false);
  }

  /** @param {KeyboardEvent} e */
  function onKeydown(e) {
    const request = dialogState.current;
    if (!request) return;
    // Los atajos globales (por ejemplo los del editor de skins) no deben
    // actuar mientras el diálogo está abierto.
    e.stopPropagation();
    if (e.key === 'Escape') {
      e.preventDefault();
      cancel();
      return;
    }
    if (e.key === 'Enter') {
      // En un botón, Enter lo activa de forma nativa (Cancelar incluido).
      if (document.activeElement instanceof HTMLButtonElement) return;
      e.preventDefault();
      accept();
      return;
    }
    if (e.key === 'Tab') trapFocus(e);
  }

  /** @param {KeyboardEvent} e */
  function trapFocus(e) {
    if (!cardEl) return;
    const nodes = /** @type {HTMLElement[]} */ (
      Array.from(
        cardEl.querySelectorAll(
          'button, input, select, textarea, a[href], [tabindex]:not([tabindex="-1"])'
        )
      ).filter(
        (el) => el instanceof HTMLElement && !el.hasAttribute('disabled') && el.offsetParent !== null
      )
    );
    if (nodes.length === 0) return;
    const first = nodes[0];
    const last = nodes[nodes.length - 1];
    const active = document.activeElement;
    if (e.shiftKey && (active === first || !cardEl.contains(active))) {
      e.preventDefault();
      last.focus();
    } else if (!e.shiftKey && (active === last || !cardEl.contains(active))) {
      e.preventDefault();
      first.focus();
    }
  }
</script>

{#if req}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="dlg-back"
    onkeydown={onKeydown}
    onkeyup={(e) => e.stopPropagation()}
  >
    <div
      class="dlg-card"
      bind:this={cardEl}
      role="dialog"
      aria-modal="true"
      aria-labelledby="dlg-title"
    >
      <span
        class="dlg-badge"
        class:error={req.tone === 'error'}
        class:danger={req.danger && req.kind === 'confirm'}
      >
        {req.kind === 'text'
          ? 'Nombre'
          : req.danger
            ? 'Eliminar'
            : req.tone === 'error'
              ? 'Error'
              : 'Confirmar'}
      </span>
      <h1 id="dlg-title">{req.title}</h1>
      {#if req.message}
        <p class="dlg-msg">{req.message}</p>
      {/if}
      {#if req.kind === 'text'}
        <input
          bind:this={inputEl}
          bind:value
          class="dlg-input"
          type="text"
          placeholder={req.placeholder}
        />
      {/if}
      <div class="dlg-actions">
        {#if req.kind !== 'notice'}
          <button bind:this={cancelBtn} class="dlg-btn ghost" type="button" onclick={cancel}>
            {req.cancelLabel}
          </button>
        {/if}
        <button
          bind:this={acceptBtn}
          class="dlg-btn primary"
          class:danger={req.danger}
          type="button"
          onclick={accept}
        >
          {req.acceptLabel}
        </button>
      </div>
    </div>
  </div>
{/if}

{#if dialogState.toast}
  <div class="dlg-toast" role="status" aria-live="polite">
    <span class="check" aria-hidden="true">
      <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3.5" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12.5l4.5 4.5L19 7.5" /></svg>
    </span>
    <span>{dialogState.toast.message}</span>
  </div>
{/if}

<style>
  .dlg-back {
    position: fixed;
    inset: 0;
    z-index: 300;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    background: rgba(5, 6, 12, 0.72);
    font-family: Inter, 'Segoe UI', system-ui, sans-serif;
  }
  .dlg-card {
    position: relative;
    width: 460px;
    max-width: 100%;
    box-sizing: border-box;
    padding: 26px 30px 24px;
    display: flex;
    flex-direction: column;
    gap: 12px;
    background:
      radial-gradient(360px 260px at 50% 0%, rgba(139, 92, 246, 0.3), transparent 70%),
      radial-gradient(320px 240px at 100% 100%, rgba(217, 70, 239, 0.18), transparent 70%),
      #080a14;
    border: 1px solid rgba(255, 255, 255, 0.1);
    border-radius: 16px;
    box-shadow: 0 30px 80px rgba(0, 0, 0, 0.6);
  }
  .dlg-badge {
    align-self: flex-start;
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
  .dlg-badge.danger,
  .dlg-badge.error {
    color: #fb7185;
    background: rgba(251, 113, 133, 0.1);
    border-color: rgba(251, 113, 133, 0.4);
  }
  h1 {
    margin: 0;
    font: 700 21px Sora, Inter, sans-serif;
    color: #f4f5ff;
  }
  .dlg-msg {
    margin: 0;
    font-size: 14px;
    line-height: 1.6;
    color: #9ba1bd;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: 40vh;
    overflow: auto;
  }
  .dlg-input {
    width: 100%;
    height: 46px;
    box-sizing: border-box;
    padding: 0 15px;
    border-radius: 12px;
    border: 1px solid rgba(255, 255, 255, 0.12);
    background: rgba(255, 255, 255, 0.045);
    color: #f4f5ff;
    font: inherit;
    font-size: 14.5px;
    outline: none;
    transition: border-color 0.15s, box-shadow 0.15s;
  }
  .dlg-input:focus {
    border-color: rgba(34, 211, 238, 0.55);
    box-shadow: 0 0 0 3px rgba(34, 211, 238, 0.12);
  }
  .dlg-actions {
    margin-top: 8px;
    display: flex;
    gap: 10px;
    justify-content: flex-end;
  }
  .dlg-btn {
    height: 42px;
    padding: 0 20px;
    border-radius: 10px;
    cursor: pointer;
    font: 600 13px Inter, 'Segoe UI', sans-serif;
  }
  .dlg-btn.ghost {
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid rgba(255, 255, 255, 0.12);
    color: #d8dbee;
  }
  .dlg-btn.ghost:hover {
    background: rgba(255, 255, 255, 0.09);
  }
  .dlg-btn.primary {
    border: 0;
    background: linear-gradient(135deg, #7c4dff, #c026d3);
    color: #fff;
    box-shadow: 0 6px 20px rgba(139, 92, 246, 0.35);
  }
  .dlg-btn.primary:hover {
    filter: brightness(1.08);
  }
  .dlg-btn.primary.danger {
    background: linear-gradient(135deg, #f43f5e, #be123c);
    box-shadow: 0 6px 20px rgba(244, 63, 94, 0.32);
  }
  .dlg-toast {
    position: fixed;
    right: 24px;
    bottom: 24px;
    z-index: 320;
    max-width: 420px;
    box-sizing: border-box;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 12px 16px;
    border-radius: 14px;
    border: 1px solid rgba(52, 211, 153, 0.5);
    background: #14122a;
    color: #edebf7;
    font: 500 13.5px Inter, 'Segoe UI', system-ui, sans-serif;
    box-shadow: 0 18px 50px rgba(0, 0, 0, 0.5);
    animation: dlg-toast-in 0.18s ease-out;
  }
  .dlg-toast .check {
    width: 20px;
    height: 20px;
    flex: none;
    border-radius: 50%;
    background: rgba(52, 211, 153, 0.16);
    color: #6ee7b7;
    display: grid;
    place-items: center;
  }
  @keyframes dlg-toast-in {
    from {
      opacity: 0;
      transform: translateY(8px);
    }
    to {
      opacity: 1;
      transform: none;
    }
  }
</style>

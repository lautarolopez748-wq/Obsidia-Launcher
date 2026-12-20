<script lang="ts">
  // Selector de bloques propio (listbox accesible) para el modal de instancia.
  // Reemplaza al <select> nativo: muestra la textura real de cada bloque
  // (static/images/blocks) y permite buscar. El valor que entrega es el
  // mismo id que guardaba el select (ej. "Oak_Log" o "" para Predeterminado).
  import { onMount } from 'svelte';

  let {
    value = '',
    options = [],
    onchange = () => {}
  }: {
    value?: string;
    options?: string[];
    onchange?: (value: string) => void;
  } = $props();

  let open = $state(false);
  let query = $state('');
  let active = $state(0);
  let root: HTMLDivElement;
  let searchEl: HTMLInputElement | null = $state(null);

  const label = (id: string) => (id ? id.replace(/_/g, ' ') : 'Predeterminado');
  const entries = $derived(['', ...options]);
  const filtered = $derived(
    entries.filter((id) => label(id).toLowerCase().includes(query.trim().toLowerCase()))
  );
  const selectedLabel = $derived(label(value));

  function toggle() {
    open = !open;
    if (open) query = '';
  }

  function pick(id: string) {
    onchange(id);
    open = false;
  }

  function onKeydown(e: KeyboardEvent) {
    if (!open) {
      if (e.key === 'ArrowDown' || e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        toggle();
      }
      return;
    }
    if (e.key === 'Escape') {
      e.preventDefault();
      open = false;
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      active = Math.min(filtered.length - 1, active + 1);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      active = Math.max(0, active - 1);
    } else if (e.key === 'Enter') {
      e.preventDefault();
      if (filtered[active] !== undefined) pick(filtered[active]);
    }
  }

  function onDocPointer(e: PointerEvent) {
    if (open && root && !root.contains(e.target as Node)) open = false;
  }

  onMount(() => {
    document.addEventListener('pointerdown', onDocPointer);
    return () => document.removeEventListener('pointerdown', onDocPointer);
  });

  // Al abrir o filtrar: el índice activo sigue a la selección actual.
  $effect(() => {
    if (!open) return;
    const idx = filtered.indexOf(value);
    active = idx >= 0 ? idx : 0;
  });

  $effect(() => {
    if (open && searchEl) searchEl.focus();
  });
</script>

<div class="bp" bind:this={root}>
  <button
    type="button"
    class="bp-field"
    class:open
    aria-haspopup="listbox"
    aria-expanded={open}
    aria-controls="bp-listbox"
    onclick={toggle}
    onkeydown={onKeydown}
  >
    {#if value}
      <img class="bp-face" src={`/images/blocks/${value}.png`} alt="" draggable="false" />
    {:else}
      <svg class="bp-face bp-none" width="18" height="19" viewBox="0 0 56 60" fill="none" stroke="currentColor" stroke-width="3" stroke-dasharray="5 4" stroke-linejoin="round" aria-hidden="true"><path d="M28 2l25 14v28L28 58 3 44V16z" /><path d="M3 16l25 14 25-14M28 30v28" /></svg>
    {/if}
    <span class="bp-name">{selectedLabel}</span>
    <svg class="bp-chev" class:up={open} width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M6 9l6 6 6-6" /></svg>
  </button>

  {#if open}
    <div class="bp-panel">
      <div class="bp-search">
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="#8a90aa" stroke-width="2" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="7" /><path d="M20 20l-4-4" /></svg>
        <input
          bind:this={searchEl}
          bind:value={query}
          placeholder="Buscar bloque…"
          aria-label="Buscar bloque"
          onkeydown={onKeydown}
          aria-activedescendant={filtered[active] !== undefined ? `bp-opt-${active}` : undefined}
        />
      </div>
      <div class="bp-grid" id="bp-listbox" role="listbox" aria-label="Bloques disponibles">
        {#each filtered as id, i (id)}
          <button
            type="button"
            role="option"
            id={`bp-opt-${i}`}
            aria-selected={id === value}
            class="bp-card"
            class:sel={id === value}
            class:active={i === active}
            tabindex="-1"
            title={label(id)}
            onclick={() => pick(id)}
            onpointerenter={() => (active = i)}
          >
            {#if id === ''}
              <svg class="bp-cube" width="44" height="47" viewBox="0 0 56 60" fill="none" stroke="#7a7fa0" stroke-width="2" stroke-dasharray="4 3" stroke-linejoin="round" aria-hidden="true"><path d="M28 2l25 14v28L28 58 3 44V16z" /><path d="M3 16l25 14 25-14M28 30v28" /></svg>
            {:else}
              <img src={`/images/blocks/${id}.png`} alt="" loading="lazy" draggable="false" />
            {/if}
            <span>{label(id)}</span>
            {#if id === value}
              <span class="bp-check">
                <svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 12.5l4.5 4.5L19 7.5" /></svg>
              </span>
            {/if}
          </button>
        {/each}
        {#if !filtered.length}
          <div class="bp-empty">No hay bloques con ese nombre.</div>
        {/if}
      </div>
    </div>
  {/if}
</div>

<style>
  .bp {
    position: relative;
    width: 100%;
  }
  .bp-field {
    width: 100%;
    height: 48px;
    padding: 0 16px;
    display: flex;
    align-items: center;
    gap: 10px;
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 12px;
    background: rgba(255, 255, 255, 0.045);
    color: #f2f0f7;
    font: 400 14.5px Inter, 'Segoe UI', system-ui, sans-serif;
    cursor: pointer;
    transition: border-color 0.15s, box-shadow 0.15s;
  }
  .bp-field:hover {
    border-color: rgba(255, 255, 255, 0.2);
  }
  .bp-field.open {
    border-color: rgba(34, 211, 238, 0.55);
    box-shadow: 0 0 0 3px rgba(34, 211, 238, 0.12);
  }
  .bp-field:focus-visible {
    outline: 2px solid rgba(34, 211, 238, 0.6);
    outline-offset: 2px;
  }
  .bp-face {
    width: 20px;
    height: 20px;
    flex: none;
    object-fit: contain;
    image-rendering: pixelated;
  }
  .bp-face.bp-none {
    color: #8a90aa;
  }
  .bp-name {
    flex: 1;
    min-width: 0;
    text-align: left;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .bp-chev {
    flex: none;
    color: #8e8ca6;
    transition: transform 0.15s;
  }
  .bp-chev.up {
    transform: rotate(180deg);
    color: #22d3ee;
  }
  .bp-panel {
    position: absolute;
    left: 0;
    right: 0;
    bottom: calc(100% + 8px);
    z-index: 30;
    box-sizing: border-box;
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    background: #17162b;
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 14px;
    box-shadow: 0 24px 60px rgba(0, 0, 0, 0.55);
  }
  .bp-search {
    height: 40px;
    flex: none;
    padding: 0 14px;
    display: flex;
    align-items: center;
    gap: 10px;
    background: #14132a;
    border: 1px solid #2b2a40;
    border-radius: 12px;
    color: #8a90aa;
    font: 400 13px Inter, 'Segoe UI', system-ui, sans-serif;
  }
  .bp-search input {
    flex: 1;
    min-width: 0;
    height: 100%;
    border: 0;
    outline: none;
    background: transparent;
    color: #d8dbee;
    font: inherit;
  }
  .bp-search input::placeholder {
    color: #8a90aa;
  }
  .bp-grid {
    display: grid;
    grid-template-columns: repeat(5, minmax(0, 1fr));
    gap: 8px;
    max-height: 220px;
    overflow-y: auto;
    padding-right: 2px;
  }
  .bp-card {
    position: relative;
    height: 98px;
    box-sizing: border-box;
    padding: 10px 4px 6px;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    background: rgba(255, 255, 255, 0.03);
    border: 1px solid rgba(255, 255, 255, 0.07);
    border-radius: 12px;
    color: #b4b9d2;
    font: 500 11px/14px Inter, 'Segoe UI', system-ui, sans-serif;
    cursor: pointer;
  }
  .bp-card:hover {
    border-color: rgba(255, 255, 255, 0.16);
  }
  .bp-card.active {
    border-color: rgba(167, 139, 250, 0.55);
  }
  .bp-card.sel {
    background: rgba(124, 58, 237, 0.2);
    border: 1.5px solid #8b5cf6;
    box-shadow: 0 0 16px rgba(139, 92, 246, 0.35);
    color: #fff;
  }
  .bp-card img {
    width: 44px;
    height: 44px;
    flex: none;
    object-fit: contain;
    image-rendering: pixelated;
  }
  .bp-card .bp-cube {
    flex: none;
  }
  .bp-card > span {
    height: 28px;
    overflow: hidden;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    -webkit-box-orient: vertical;
    text-align: center;
    word-break: break-word;
  }
  .bp-check {
    position: absolute;
    top: 6px;
    right: 6px;
    width: 16px;
    height: 16px;
    border-radius: 50%;
    background: #7c3aed;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .bp-empty {
    grid-column: 1 / -1;
    padding: 14px 4px;
    text-align: center;
    font-size: 12px;
    color: #8a90aa;
  }
</style>

// Estado compartido y API con promesas para los diálogos propios de Obsidia.
// Un único <ObsidiaDialog /> montado en +page.svelte los dibuja; cualquier
// módulo (incluido el editor de skins) los abre con estas funciones.

/**
 * @typedef {'text' | 'confirm' | 'notice'} DialogKind
 * @typedef {'info' | 'error'} DialogTone
 *
 * @typedef {Object} DialogOptions
 * @property {string} [title]
 * @property {string} [message]
 * @property {string} [acceptLabel]
 * @property {string} [cancelLabel]
 * @property {boolean} [danger]
 *
 * @typedef {Required<DialogOptions> & {
 *   id: number,
 *   kind: DialogKind,
 *   tone: DialogTone,
 *   initialValue: string,
 *   placeholder: string,
 *   resolve: (value: any) => void
 * }} DialogRequest
 *
 * @typedef {Object} DialogState
 * @property {DialogRequest | null} current
 * @property {{ id: number, message: string } | null} toast
 */

/** @type {DialogState} */
export const dialogState = $state({ current: null, toast: null });

/** @type {DialogRequest[]} */
const queue = [];
let seq = 0;
/** @type {ReturnType<typeof setTimeout> | null} */
let toastTimer = null;

function pump() {
  if (dialogState.current || queue.length === 0) return;
  dialogState.current = queue.shift() ?? null;
}

/**
 * Encola un diálogo y devuelve su promesa de respuesta.
 * @param {DialogKind} kind
 * @param {DialogOptions & { initialValue?: string, placeholder?: string, tone?: DialogTone }} [opts]
 * @returns {Promise<any>}
 */
function enqueue(kind, opts = {}) {
  return new Promise((resolve) => {
    queue.push({
      id: ++seq,
      kind,
      tone: opts.tone ?? 'info',
      title: opts.title ?? '',
      message: opts.message ?? '',
      acceptLabel: opts.acceptLabel ?? (kind === 'notice' ? 'Cerrar' : 'Aceptar'),
      cancelLabel: opts.cancelLabel ?? 'Cancelar',
      danger: opts.danger ?? false,
      initialValue: opts.initialValue ?? '',
      placeholder: opts.placeholder ?? '',
      resolve
    });
    pump();
  });
}

/**
 * Cierra el diálogo abierto con una respuesta.
 * @param {number} id
 * @param {any} result
 */
export function resolveDialog(id, result) {
  const current = dialogState.current;
  if (!current || current.id !== id) return;
  dialogState.current = null;
  current.resolve(result);
  pump();
}

/**
 * Pide un texto. Resuelve con el texto aceptado o null si se cancela.
 * @param {DialogOptions & { initialValue?: string, placeholder?: string }} [opts]
 * @returns {Promise<string | null>}
 */
export function askText(opts = {}) {
  return enqueue('text', opts);
}

/**
 * Pide confirmación. Resuelve true al aceptar y false al cancelar.
 * @param {DialogOptions} [opts]
 * @returns {Promise<boolean>}
 */
export function askConfirm(opts = {}) {
  return enqueue('confirm', opts);
}

/**
 * Muestra un aviso que queda visible hasta que el usuario lo cierre.
 * @param {string} message
 * @param {DialogOptions} [opts]
 * @returns {Promise<void>}
 */
export async function notifyError(message, opts = {}) {
  await enqueue('notice', { ...opts, message, tone: 'error' });
}

/**
 * Aviso chico de éxito: aparece en una esquina y se cierra solo, sin botón.
 * @param {string} message
 */
export function showToast(message) {
  dialogState.toast = { id: ++seq, message };
  if (toastTimer) clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    dialogState.toast = null;
    toastTimer = null;
  }, 3200);
}

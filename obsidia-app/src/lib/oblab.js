import { safeImageUrl } from './utils.js';

/**
 * @typedef {Object} OblabScanEntry
 * @property {string} id
 * @property {string} name
 * @property {string} [mc_version]
 * @property {string} [loader]
 * @property {number} [mods]
 * @property {boolean} [is_modpack]
 * @property {string | null} [icon]
 * @property {string | null} [block]
 */
/**
 * @typedef {Object} OblabMod
 * @property {string} filename
 * @property {string} [name]
 * @property {string} [slug]
 * @property {string | null} [icon_url]
 */
/**
 * @typedef {Object} OblabCard
 * @property {string} id
 * @property {string} n
 * @property {string} [v]
 * @property {string} loader
 * @property {number} c
 * @property {number} g
 * @property {string | null} img
 * @property {string | null} [block]
 */
/**
 * @typedef {Object} OblabPlanTarget
 * @property {string} [version_number]
 * @property {string} [version_id]
 * @property {string} [version_type]
 */
/**
 * @typedef {Object} OblabPlanItem
 * @property {string} filename
 * @property {string} [name]
 * @property {string | null} [icon_url]
 * @property {string | null} [current_version_id]
 * @property {string} [status]
 * @property {string} [reason]
 * @property {OblabPlanTarget} [target]
 */
/**
 * @typedef {Object} OblabUpdateItem
 * @property {string} n
 * @property {string} filename
 * @property {string | null} icon_url
 * @property {string} [slug]
 * @property {string} from
 * @property {string} to
 * @property {'ok' | 'wa' | 'err'} st
 * @property {boolean} inc
 * @property {OblabPlanItem} raw
 */
/**
 * @typedef {Object} OblabImportInfo
 * @property {string} [name]
 * @property {string} [minecraft]
 * @property {string} [loader]
 * @property {number} [mods]
 * @property {number} [size]
 * @property {string | null} [icon]
 */
/**
 * @typedef {Object} OblabState
 * @property {string} sec
 * @property {string} fmt
 * @property {string} inst
 * @property {OblabScanEntry[]} scan
 * @property {OblabMod[]} mods
 * @property {Record<string, boolean>} sel
 * @property {string | null} img
 * @property {string} name
 * @property {string} src
 * @property {string} ver
 * @property {string} load
 * @property {OblabUpdateItem[] | null} res
 * @property {OblabImportInfo | null} imp
 * @property {string} importPath
 * @property {string} importName
 * @property {boolean} busy
 * @property {boolean} scanning
 * @property {string} msg
 * @property {string} err
 * @property {OblabCard[]} packs
 * @property {OblabCard[]} instances
 * @property {Record<string, string>} icons
 * @property {string} [mode]
 * @property {string} [version]
 * @property {string} [summary]
 * @property {string} [targetMc]
 * @property {string} [newName]
 */
/**
 * @typedef {Object} OblabCtx
 * @property {() => any[]} P
 * @property {() => { p: number, oblab: OblabState }} S
 * @property {(cmd: string, args?: any) => Promise<any>} invoke
 * @property {(sel: string) => any} Q
 * @property {() => void} render
 * @property {() => string[]} versions
 * @property {(id?: any) => Promise<any>} loadProfiles
 * @property {(msg: string, opts?: { title?: string, danger?: boolean }) => Promise<boolean>} confirm
 * @property {() => string} inst
 */

/** @returns {OblabState} */
export function defaultOblabState() {
  return {
    sec: 'packs',
    fmt: 'oblab',
    inst: '',
    scan: [],
    mods: [],
    sel: {},
    img: null,
    name: '',
    src: 'cur',
    ver: '',
    load: 'Fabric',

    res: null,
    imp: null,
    importPath: '',
    importName: '',
    busy: false,
    scanning: false,
    msg: '',
    err: '',
    packs: [],
    instances: [],
    icons: {},
  };
}

const G = ['linear-gradient(135deg,#8B5CF6,#C026D3)','linear-gradient(135deg,#22D3EE,#8B5CF6)','linear-gradient(135deg,#C026D3,#1E1B4B)','linear-gradient(135deg,#6366F1,#22D3EE)','linear-gradient(135deg,#34D399,#22D3EE)'];
const CHEV = '<span class="ico"><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M6 9l6 6 6-6"/></svg></span>';
const INFO = '<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="9"/><path d="M12 11v6M12 7.5v.5"/></svg>';
const TRASH = '<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M3 6h18M8 6V4h8v2M6 6l1 14h10l1-14M10 11v6M14 11v6"/></svg>';

/** @param {unknown} n */
const fmtBytes = (n) => { const v=Number(n||0); if(v<1024) return v+' B'; if(v<1024*1024) return (v/1024).toFixed(1)+' KB'; if(v<1024*1024*1024) return (v/(1024*1024)).toFixed(1)+' MB'; return (v/(1024*1024*1024)).toFixed(2)+' GB'; };
const PNG_DATA_URL = /^data:image\/png;base64,[A-Za-z0-9+/=]+$/;
// Acepta solo PNG en data URL (íconos que devuelve el backend) o URLs https validadas.
/** @param {unknown} src */
function safePackIcon(src){ const s = String(src ?? '').trim(); return PNG_DATA_URL.test(s) ? s : safeImageUrl(s); }
/** @param {{ name?: string, filename?: string, icon_url?: string | null }} m @param {number} i */
function modIcon(m, i){
  const url = safeImageUrl(m.icon_url);
  const label = esc((m.name||m.filename||'?')[0].toUpperCase());
  return url ? `<img src="${url}" alt="" style="width:44px;height:44px;border-radius:12px;object-fit:contain;flex:none">` : `<div class="mi" style="background:${G[i%5]}">${label}</div>`;
}
/** @type {Record<string, string>} */
const ESC_MAP = { '&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;' };
/** @param {unknown} s */
function esc(s){ return String(s ?? '').replace(/[&<>"']/g, c => ESC_MAP[c] ?? c); }
/** @param {boolean} on @param {string} act @param {string} file */
function sw(on,act,file){ return `<button class="sw" role="switch" aria-checked="${on?'true':'false'}" data-act="${act}" data-file="${esc(file)}"></button>`; }
/** @param {[string, string][]} items @param {string} cur @param {string} act */
function seg(items,cur,act){ return `<div class="seg">${items.map(([k,l])=>`<button class="${cur===k?'on':''}" data-act="${act}" data-v="${k}">${esc(l)}</button>`).join('')}</div>`; }
/** @param {OblabCtx} ctx */
function currentInstance(ctx){ const P=ctx.P(); const S=ctx.S(); return P[S.p]||null; }
/** @param {OblabCtx} ctx */
function currentInstanceId(ctx){ const p=currentInstance(ctx); return (p&&p.id)||'legacy'; }

/** @param {OblabCtx} ctx @param {{ silent?: boolean }} [opts] */
export async function oblabScan(ctx, opts={}){
  const O = ctx.S().oblab;
  O.err=''; if(!opts.silent) O.msg='';
  O.scanning = true;
  try {
    O.scan = await ctx.invoke('oblab_scan');
    O.packs = (O.scan || []).filter(it => it.is_modpack).map((it, idx) => ({
      id: it.id, n: it.name, v: it.mc_version, loader: it.loader || 'Vanilla',
      c: it.mods || 0, g: idx % 5, img: it.icon || null, block: it.block || null,
    }));
    O.instances = (O.scan || []).filter(it => !it.is_modpack).map((it, idx) => ({
      id: it.id, n: it.name, v: it.mc_version, loader: it.loader || 'Vanilla',
      c: it.mods || 0, g: idx % 5, block: it.block || 'Crafting_Table', img: it.icon || null,
    }));
    if (!O.inst) O.inst = currentInstanceId(ctx);
    if (O.inst && !O.scan.find(x=>x.id===O.inst) && O.scan.length) O.inst = O.scan[0].id;
    const cur = O.scan.find(x=>x.id===O.inst) || O.scan[0];
    if (cur){ if(!O.ver) O.ver = cur.mc_version||''; if(!O.load || O.load==='Vanilla') O.load = cur.loader||'Fabric'; if(!O.name) O.name = (cur.name||'Mi pack') + ' Pack'; }
  } catch(e){ O.err = String(e); }
  O.scanning = false;
}

/** @param {OblabCtx} ctx @param {string} [id] */
export async function oblabLoadMods(ctx, id){
  const O = ctx.S().oblab;
  const target = id || O.inst || currentInstanceId(ctx);
  O.inst = target; O.err='';
  try {
    O.mods = await ctx.invoke('oblab_list_mods', { instance: target });
    /** @type {Record<string, boolean>} */
    const next={}; for(const m of O.mods) next[m.filename]=true; O.sel = next;
    // Traer iconos de Modrinth para los mods que no los traen en el indice.
    const need = O.mods.filter(m=>!m.icon_url && m.slug).map(m=>m.slug);
    if (need.length) {
      try {
        const icons = await ctx.invoke('oblab_mod_icons', { slugs: need });
        O.icons = Object.assign({}, O.icons, icons);
        for (const m of O.mods) if (!m.icon_url && m.slug && O.icons[m.slug]) m.icon_url = O.icons[m.slug];
      } catch(e) { /* opcional: no bloquear */ }
    }
    const cur = (O.scan||[]).find(x=>x.id===target);
    if (cur){ if(!O.name || / Pack$/.test(O.name)) O.name = cur.name + ' Pack'; if(!O.ver) O.ver = cur.mc_version||O.ver; if(!O.load) O.load = cur.loader||'Fabric'; }
  } catch(e){ O.err = String(e); O.mods=[]; }
}

/** @param {OblabCtx} ctx */
function readForm(ctx){
  const O = ctx.S().oblab;
  /** @type {(id: string) => any} */
  const g = (id) => ctx.Q('#'+id);
  const name=g('oblab-pname'); if(name) O.name=name.value;
  const ver=g('oblab-ver'); if(ver) O.ver=ver.value;
  const load=g('oblab-load'); if(load) O.load=load.value;
  const src=g('oblab-src'); if(src) O.src=src.value;
  const iname=g('oblab-import-name'); if(iname) O.importName=iname.value;
}

/** @param {OblabCard} p @param {number} i @param {boolean} isPack */
function cardView(p, i, isPack){
  const block = String(p.block || 'Crafting_Table').replace(/[^A-Za-z0-9_]/g, '') || 'Crafting_Table';
  const icon = safePackIcon(p.img);
  const style = isPack && icon
    ? `background-image:url('${icon}');background-size:cover;background-position:center`
    : `background-image:url('/images/blocks/${block}.png')`;
  return `<article class="card"><div class="thumb" style="${style}"><div><b>${esc(p.n)}</b></div></div><div class="meta"><span class="tag">${esc(p.v||'?')}</span><span class="tag">${esc(p.loader||'Vanilla')}</span><span class="tag">${p.c||0} mods</span></div><div class="foot"><button class="ib" data-act="olabexp" data-i="${i}" data-pack="${isPack?'1':'0'}">Exportar</button><button class="btn" data-act="olabupd" data-i="${i}" data-pack="${isPack?'1':'0'}">Actualizar</button>${isPack?`<button class="mb" data-act="olabdel" data-i="${i}" aria-label="Eliminar modpack">${TRASH}</button>`:''}</div></article>`;
}
/** @param {OblabCtx} ctx */
function packsView(ctx){
  const O = ctx.S().oblab;
  const packs = (O.packs||[]).map((p,i)=>cardView(p,i,true)).join('');
  const insts = (O.instances||[]).map((p,i)=>cardView(p,i,false)).join('');
  return `<div class="head"><h3>Tus modpacks</h3><span>${(O.packs||[]).length} modpacks</span></div>
  <div class="cgrid">${packs}
  <button class="drop" style="min-height:230px" data-act="olabtab" data-v="crear"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"><path d="M12 5v14M5 12h14"/></svg>Exportar con mis mods</button></div>
  <div class="head" style="margin-top:24px"><h3>Tus instancias</h3><span>${(O.instances||[]).length} instancias</span></div>
  <div class="cgrid">${insts || '<div class="mu">No hay instancias propias detectadas.</div>'}</div>`;
}

/** @param {OblabCtx} ctx */
function crearView(ctx){
  const O = ctx.S().oblab;
  const mods = O.mods || [];
  const n = mods.filter(m=>O.sel[m.filename]).length;
  const img = safePackIcon(O.img);
  return `<div class="cols"><div class="panel">
    <div class="field"><label>Imagen del modpack</label><div class="drop imgbox" data-act="olabpickimg" style="${img?`background-image:url('${img}');background-size:cover;background-position:center;border-style:solid`:''}">${img?'':'<b>Elegir imagen</b>PNG · o soltá una acá'}</div></div>
    <div class="field"><label>Formato</label>${seg([["oblab",".oblab"],["mrpack",".mrpack"],["zip",".zip"]],O.fmt,"olabfmt")}</div>
    <div class="field"><label for="oblab-pname">Nombre</label><input id="oblab-pname" class="np-in" maxlength="32" autocomplete="off" placeholder="Ej: Mi pack de aventura" value="${esc(O.name)}"></div>
    <button class="ib" style="width:100%" data-act="olabmk" ${O.busy?'disabled':''}>${O.busy?'Exportando...':'Exportar modpack'}</button></div>
  <div class="panel"><div class="head"><h3>Mods de esta instancia</h3><span>${n} de ${mods.length} seleccionados</span></div>
    <div style="display:flex;gap:8px;margin-bottom:12px"><button class="chip" data-act="olaball">Todos</button><button class="chip" data-act="olabnone">Ninguno</button></div>
    <div class="list" data-scroll="oblab-mods">${mods.map((m,i)=>`<div class="rowi">${modIcon(m,i)}<span class="n">${esc(m.name||m.filename)}<small>${esc(m.filename)}</small></span>${sw(!!O.sel[m.filename],'olabtm',m.filename)}</div>`).join('') || '<div class="mu" style="padding:8px 0">No se detectaron mods en la instancia activa.</div>'}</div></div></div>`;
}

/** @param {OblabCtx} ctx */
function importarView(ctx){
  const O = ctx.S().oblab;
  const imp = O.imp;
  const icon = safePackIcon(imp && imp.icon);
  return `<div class="panel"><div class="drop" style="min-height:170px" data-act="olabimpick"><b>Soltá un modpack acá</b>Acepta .oblab, .mrpack (Modrinth) y .zip. O hacé clic para elegirlo.</div>
  ${imp?`<div class="pcard" style="margin-top:16px"><div class="slot" style="${icon?`background-image:url('${icon}');background-size:cover;background-position:center`:`background:${G[4]}`}"></div><div class="pinfo"><b>${esc(imp.name||'Modpack')}</b><span>${esc(imp.minecraft||'?')} · ${esc(imp.loader||'Vanilla')} · ${imp.mods||0} mods · ${esc(fmtBytes(imp.size||0))}</span></div><button class="ib" data-act="olabdoimp" ${O.busy?'disabled':''}>${O.busy?'Importando...':'Importar'}</button></div><div class="field" style="margin-top:12px"><label for="oblab-import-name">Nombre de la instancia</label><input id="oblab-import-name" class="np-in" maxlength="48" autocomplete="off" placeholder="Ej: Aventura de Lucas" value="${esc(O.importName||imp.name||'')}"></div><div class="note" style="margin-top:12px">${INFO}<span>Se crea una instancia nueva con los mods del archivo. Podés jugarla apenas termine.</span></div>`:''}</div>`;
}

/** @param {OblabCtx} ctx */
function resultsView(ctx){
  const O = ctx.S().oblab;
  const res = O.res || [];
  /** @param {OblabUpdateItem} r */
  const applyIcons = (r) => { if (!r.icon_url && r.slug && O.icons[r.slug]) r.icon_url = O.icons[r.slug]; return r; };
  const bad = res.filter(r=>r.st!=='ok').length;
  const ok = res.length - bad;
  const inc = res.filter(r=>r.st!=='ok' && r.inc).length;
  return `<div style="display:flex;flex-direction:column;gap:14px;margin-top:2px">
  ${bad?`<div class="gl alert"><div><b>${bad} mods no tienen versión estable para ${esc(O.ver)} con ${esc(O.load)}</b><div class="mu">Vos decidís si se incluyen o se dejan afuera.</div></div></div>`:''}
  <div class="strip"><div class="stat"><b>${ok}</b><small>listos para actualizar</small></div><div class="stat"><b>${inc}</b><small>incluidos por tu decisión</small></div><div class="stat"><b>${bad-inc}</b><small>quedan afuera</small></div></div>
  <div class="panel" style="padding:16px"><div class="list" data-scroll="oblab-results">${res.map((r,i)=>`<div class="rowi">${modIcon({name:r.n, icon_url:applyIcons(r).icon_url},i)}<span class="n">${esc(r.n)}<small>${r.st==='err'?`Sin versión para ${esc(O.ver)}`:`${esc(r.from)} → ${esc(r.to)}`}</small></span><span class="pf" style="color:${r.st==='ok'?'#6EE7B7':r.st==='wa'?'#FBBF24':'#F87171'}">${r.st==='ok'?'Se puede actualizar':r.st==='wa'?'Sólo beta':'No disponible'}</span>${r.st==='ok'?'':`<span class="mu" style="font-size:12px">${r.st==='err'?'Mantener igual':'Incluir beta'}</span>${sw(r.inc,'olabdec',r.filename)}`}</div>`).join('')}</div></div>
  <div style="display:flex;gap:10px"><button class="ib" data-act="olabapply" ${O.busy?'disabled':''}>${O.busy?'Aplicando...':'Aplicar actualización'}</button><button class="btn" data-act="olabcancel">Cancelar</button></div></div>`;
}

/** @param {OblabCtx} ctx */
function actualizarView(ctx){
  const O = ctx.S().oblab;
  const cur = currentInstance(ctx);
  const instName = cur ? cur.name : 'Sin instancia';
  const instMeta = cur ? (cur.loader||'Vanilla') : '';
  const instOpts = (O.scan||[]).map(it=>`<option value="inst:${esc(it.id)}" ${O.src===`inst:${it.id}`?'selected':''}>${esc(it.name)}</option>`).join('');
  const packOpts = (O.packs||[]).map(p=>`<option value="pack:${esc(p.id)}" ${O.src===`pack:${p.id}`?'selected':''}>${esc(p.n)}</option>`).join('');
  const versions = ctx.versions();
  const verOpts = [O.ver, ...versions].filter(Boolean).filter((v,i,a)=>a.indexOf(v)===i).slice(0,120).map(v=>`<option ${v===O.ver?'selected':''}>${esc(v)}</option>`).join('');
  const loads = ['Fabric','Forge','NeoForge','Quilt'];
  return `<div class="panel"><div class="grid4">
    <div class="field"><label>Qué querés actualizar</label><div class="selw"><select id="oblab-src" class="np-in"><option value="cur" ${O.src==='cur'?'selected':''}>Mi lista actual de mods (${(O.mods||[]).length})</option><optgroup label="Instancias">${instOpts}</optgroup><optgroup label="Modpacks">${packOpts}</optgroup></select>${CHEV}</div></div>
    <div class="field"><label>Versión de Minecraft</label><div class="selw"><select id="oblab-ver" class="np-in">${verOpts || `<option>${esc(O.ver||'1.20.1')}</option>`}</select>${CHEV}</div></div>
    <div class="field"><label>Cargador</label><div class="selw"><select id="oblab-load" class="np-in">${loads.map(v=>`<option ${v===O.load?'selected':''}>${v}</option>`).join('')}</select>${CHEV}</div></div>
</div>
    <div class="drop" style="margin-top:18px;padding:14px" data-act="olabdropu">${O.importPath?`<b>${esc((O.importPath.split(/[/\\\\]/).pop())||'modpack')}</b>cargado para actualizar sin importarlo`:'O arrastrá acá un modpack (.oblab, .mrpack o .zip) para actualizarlo sin importarlo'}</div>
    <div style="margin-top:18px;display:flex;gap:10px;align-items:center"><button class="ib" data-act="olabchk" ${O.busy?'disabled':''}>${O.busy?'Buscando...':'Buscar actualizaciones'}</button><span class="mu">Origen activo: ${esc(instName)}${instMeta?` · ${esc(instMeta)}`:''}</span></div></div>
    ${O.res?resultsView(ctx):''}`;
}

/** @type {Record<string, (ctx: OblabCtx) => string>} */
const OBLAB_VIEWS = { packs: packsView, crear: crearView, importar: importarView, actualizar: actualizarView };

/** @param {OblabCtx} ctx */
export function oblabView(ctx){
  const S = ctx.S(); const O = S.oblab;
  const cur = currentInstance(ctx);
  const instName = cur ? cur.name : 'Sin instancia';
  const instMeta = cur ? (cur.loader||'Vanilla') : '';
  const mc = cur ? (cur.version||'?') : '?';
  const body = (OBLAB_VIEWS[O.sec] || packsView)(ctx);
  const msg = O.msg ? `<div class="oblab-msg ok">${esc(O.msg)}</div>` : '';
  const err = O.err ? `<div class="oblab-msg bad">${esc(O.err)}</div>` : '';
  return `<div class="oblab-page">
  <header class="topbar"><div><div class="hello">Laboratorio</div><h1>Oblab</h1></div><div style="display:flex;gap:10px;align-items:center;flex-wrap:wrap"><span class="inst"><i></i>Instancia: <b style="font-weight:600">${esc(instName)}</b> · ${esc(mc)} ${esc(instMeta)}</span><button class="btn" data-act="olabscan" ${O.scanning?'disabled':''}>${O.scanning?'Buscando...':'🔎 Detectar mods'}</button></div></header>
  <div class="bar2">${seg([["packs","Mis modpacks"],["crear","Exportar"],["importar","Importar"],["actualizar","Actualizar"]],O.sec,"olabtab")}${O.sec==='packs'?`<div style="display:flex;align-items:center;gap:10px"><span class="mu">Exportar como</span>${seg([["oblab",".oblab"],["mrpack",".mrpack"],["zip",".zip"]],O.fmt,"olabfmt")}</div>`:''}</div>
  ${msg}${err}
  ${body}
</div>`;
}


/// Archivos soltados sobre la ventana (arrastrar y soltar nativo de Tauri).
/// Se enrutan según la sección de Oblab abierta:
/// - Exportar: una imagen PNG se usa como ícono del modpack.
/// - Importar / Actualizar: un .oblab/.mrpack/.zip se carga como paquete.
/** @param {OblabCtx} ctx @param {string[]} paths */
export async function oblabHandleDrop(ctx, paths){
  const S = ctx.S(); const O = S.oblab;
  const R = () => ctx.render();
  const path = (paths||[])[0];
  if (!path) return;
  const isImage = /\.(png|jpg|jpeg)$/i.test(path);
  const isPack = /\.(oblab|mrpack|zip)$/i.test(path);
  O.err=''; O.msg='';
  if (O.sec === 'crear'){
    if (!isImage){ O.err='En Exportar soltá una imagen PNG para el ícono.'; R(); return; }
    try { O.img = await ctx.invoke('oblab_icon_from_path', { path }); O.msg='Imagen cargada.'; }
    catch(e){ O.err = String(e); }
    R(); return;
  }
  if (O.sec === 'importar' || O.sec === 'actualizar'){
    if (!isPack){ O.err='Soltá un modpack .oblab, .mrpack o .zip.'; R(); return; }
    O.importPath = path;
    const info = await ctx.invoke('oblab_inspect_pack', { path }).catch(()=>null);
    if (O.sec === 'importar'){
      if (info){ O.imp = info; O.importName = info.name || ''; O.msg='Paquete cargado.'; }
      else { O.err='No se pudo leer el modpack.'; }
    } else {
      O.msg = info ? ('Modpack cargado: ' + (info.name||path)) : 'Archivo cargado.';
    }
    R(); return;
  }
  O.err = 'Soltá el archivo en las secciones Exportar, Importar o Actualizar.';
  R();
}

/** @param {OblabCtx} ctx @param {Event} e */
export async function oblabHandleChange(ctx, e){
  const O = ctx.S().oblab;
  const t = /** @type {HTMLInputElement} */ (e.target);
  const id = t && t.id;
  if (id === 'oblab-pname') { O.name = t.value; return; }
  if (id === 'oblab-src') { O.src = t.value; O.res = null; ctx.render(); return; }
  if (id === 'oblab-ver') { O.ver = t.value; O.res = null; return; }
  if (id === 'oblab-load') { O.load = t.value; O.res = null; return; }
  if (id === 'oblab-import-name') { O.importName = t.value; return; }
  const act = t && t.dataset && t.dataset.act;
  if (act === 'olabtm') {
    const f = t.dataset.file; if (f) { O.sel[f] = !!t.checked; ctx.render(); }
  }
  if (act === 'olabdec') {
    const f = t.dataset.file;
    if (O.res && f) { const r = O.res.find(x=>x.filename===f); if (r) { r.inc = !!t.checked; ctx.render(); } }
  }
}

/** @param {OblabCtx} ctx @param {string} a @param {Record<string, string | undefined>} d @param {any} [e] @param {any} [b] */
export async function oblabHandleAction(ctx, a, d, e, b){
  const S = ctx.S(); const O = S.oblab;
  const R = () => ctx.render();
  /** @param {unknown} x */
  const err = (x) => { O.err = String(x); O.busy=false; O.scanning=false; R(); };
  try {
    if (a==='olabtm'){ const f=d.file; if(f){ O.sel[f]=!O.sel[f]; R(); } }
    else if (a==='olabdec'){ const f=d.file; if(O.res&&f){ const r=O.res.find(x=>x.filename===f); if(r){ r.inc=!r.inc; R(); } } }
    if (a==='olabtab'){ readForm(ctx); O.sec = d.v || 'packs'; O.err=''; O.msg=''; R(); }
    else if (a==='olabfmt'){ O.fmt = d.v || 'oblab'; R(); }
    else if (a==='olabmode'){ O.mode = d.v || 'copy'; R(); }
    else if (a==='olabscan'){
      O.scanning=true; O.err=''; O.msg=''; R();
      await oblabScan(ctx);
      await oblabLoadMods(ctx, O.inst || ctx.inst());
      O.scanning=false; O.msg = (O.mods||[]).length + ' mods y ' + (O.packs||[]).length + ' instancias detectadas'; R();
    }
    else if (a==='olaball'){
      /** @type {Record<string, boolean>} */
      const next={};
      for(const m of (O.mods||[])) next[m.filename]=true;
      O.sel=next; R();
    }
    else if (a==='olabnone'){ O.sel={}; R(); }
    else if (a==='olabpickimg'){
      readForm(ctx);
      try {
        const picked = await ctx.invoke('oblab_pick_icon');
        O.img = picked; O.err=''; O.msg='Imagen cargada.'; R();
      } catch(err){ O.err = String(err); R(); }
    }
    else if (a==='olabmk'){
      readForm(ctx); O.err=''; O.msg='';
      if (!O.name.trim()) { O.err='Poné un nombre al modpack.'; R(); return; }
      const selected = (O.mods||[]).filter(m=>O.sel[m.filename]).map(m=>m.filename);
      if (!selected.length) { O.err='Elegí al menos un mod.'; R(); return; }
      const inst = O.inst || ctx.inst();
      const fmt = O.fmt || 'oblab';
      O.busy=true; R();
      const dest = await ctx.invoke('oblab_pick_export_dest', { name: O.name.trim(), format: fmt });
      if (!dest) { O.busy=false; R(); return; }
      const res = await ctx.invoke('oblab_export', { instance: inst, name: O.name.trim(), version: null, summary: null, iconDataUrl: O.img||null, selected, format: fmt, destPath: dest });
      O.msg = 'Modpack exportado: ' + res.path;
      O.busy=false;
      await oblabScan(ctx, {silent:true});
      O.sec='packs'; R();
    }
    else if (a==='olabexp'){
      const p = (d.pack==='1' ? (O.packs||[]) : (O.instances||[]))[Number(d.i)]; if (!p) return;
      O.err=''; O.msg=''; O.busy=true; R();
      const mods = /** @type {OblabMod[]} */ (await ctx.invoke('oblab_list_mods', { instance: p.id }));
      const selected = mods.map(m=>m.filename);
      const dest = await ctx.invoke('oblab_pick_export_dest', { name: p.n, format: O.fmt || 'oblab' });
      if (!dest) { O.busy=false; R(); return; }
      const res = await ctx.invoke('oblab_export', { instance: p.id, name: p.n, version: null, summary: null, iconDataUrl: p.img||null, selected, format: O.fmt||'oblab', destPath: dest });
      O.msg = 'Exportado: ' + res.path;
      O.busy=false; R();
    }
    else if (a==='olabdel'){
      const p = (O.packs||[])[Number(d.i)]; if (!p) return;
      if (!(await ctx.confirm('¿Eliminar la instancia "' + p.n + '"? Se va a borrar la instancia y sus archivos.', { title: 'Eliminar instancia', danger: true }))) return;
      O.busy=true; O.err=''; O.msg=''; R();
      await ctx.invoke('delete_instance', { id: p.id });
      await ctx.loadProfiles(ctx.inst());
      await oblabScan(ctx, {silent:true});
      O.msg = 'Instancia eliminada.'; O.busy=false; R();
    }
    else if (a==='olabupd'){
      const p = (d.pack==='1' ? (O.packs||[]) : (O.instances||[]))[Number(d.i)]; if (!p) return;
      O.inst = p.id; O.src = 'inst:' + p.id; O.sec = 'actualizar'; O.err=''; O.msg='';
      await oblabLoadMods(ctx, p.id);
      O.ver = p.v || O.ver; O.load = p.loader || O.load || 'Fabric';
      R();
    }
    else if (a==='olabimpick'){
      readForm(ctx); O.err=''; O.msg='';
      const path = await ctx.invoke('oblab_pick_pack');
      if (!path) return;
      const info = await ctx.invoke('oblab_inspect_pack', { path });
      O.importPath = path; O.imp = info; O.importName = info.name || '';
      O.msg = 'Paquete cargado.'; R();
    }
    else if (a==='olabdoimp'){
      readForm(ctx); O.err=''; O.msg='';
      if (!O.importPath) { O.err='Primero elegí un archivo.'; R(); return; }
      if (!O.importName.trim()) { O.err='Poné un nombre para la instancia.'; R(); return; }
      O.busy=true; R();
      const id = await ctx.invoke('oblab_import', { path: O.importPath, instanceName: O.importName.trim() });
      await ctx.loadProfiles(id);
      await oblabScan(ctx, {silent:true});
      O.imp=null; O.importPath=''; O.importName=''; O.sec='packs';
      O.msg='Modpack importado como instancia nueva.'; O.busy=false; R();
    }
    else if (a==='olabdropu'){
      const path = await ctx.invoke('oblab_pick_pack');
      if (!path) return;
      O.importPath = path;
      const info = await ctx.invoke('oblab_inspect_pack', { path }).catch(()=>null);
      O.msg = info ? ('Modpack cargado: ' + (info.name||path)) : ('Archivo cargado.');
      R();
    }
    else if (a==='olabchk'){
      readForm(ctx); O.err=''; O.msg=''; O.res=null;
      const targetId = O.src && O.src.startsWith('inst:') ? O.src.slice(5) : (O.inst || ctx.inst());
      if (!O.ver) { O.err='Elegí la versión de Minecraft destino.'; R(); return; }
      O.busy=true; R();
      const plan = /** @type {{ items?: OblabPlanItem[] }} */ (await ctx.invoke('oblab_check_updates', { instance: targetId, targetMc: O.ver, targetLoader: O.load || 'Vanilla' }));
      O.res = (plan.items||[]).map(it => ({
        n: it.name || it.filename,
        filename: it.filename,
        icon_url: it.icon_url || null,
        from: it.current_version_id ? it.current_version_id.slice(0,8) : 'instalado',
        to: it.target ? (it.target.version_number || it.target.version_id || 'nueva versión') : (it.reason || 'sin versión'),
        st: it.status==='update' ? 'ok' : (it.status==='up_to_date' ? 'ok' : (it.status==='unavailable' ? 'err' : (it.status==='local' ? 'err' : 'err'))),
        inc: (it.status==='update' || it.status==='up_to_date'),
        raw: it,
      }));
      for (const r of O.res) { if (r.raw && r.raw.target && r.raw.target.version_type && r.raw.target.version_type !== 'release' && r.raw.status==='update') { r.st='wa'; r.inc=false; r.to = 'sólo beta ' + (r.raw.target.version_number||''); } if (r.raw && r.raw.status==='up_to_date') { r.to = 'ya compatible'; } }
      O.msg = 'Análisis listo.'; O.busy=false; R();
    }
    else if (a==='olabcancel'){ O.res=null; R(); }
    else if (a==='olabapply'){
      readForm(ctx); O.err=''; O.msg='';
      if (!O.res) { O.err='Primero buscá actualizaciones.'; R(); return; }
      const targetId = O.src && O.src.startsWith('inst:') ? O.src.slice(5) : (O.inst || ctx.inst());
      const selected = O.res.filter(r=>r.inc).map(r=>r.filename);
      if (!selected.length) { O.err='No hay mods seleccionados para aplicar.'; R(); return; }
      const bad = O.res.filter(r=>r.st!=='ok' && r.inc).length;
      if (bad && !(await ctx.confirm('Hay ' + bad + ' mod(s) sin versión estable incluidos por tu decisión. Pueden no funcionar en ' + O.ver + '.\n\n¿Querés continuar igual?', { title: 'Incluir mods sin versión estable' }))) return;
      O.busy=true; R();
      const mode = O.mode === 'copy' ? 'new' : 'inplace';
      const cur = (O.scan||[]).find(x=>x.id===targetId);
      const newName = mode==='new' ? ((cur?cur.name:'Instancia') + ' ' + O.ver) : null;
      const id = await ctx.invoke('oblab_apply_update', { instance: targetId, targetMc: O.ver, targetLoader: O.load || 'Vanilla', selected, mode, newName, iconDataUrl: O.img||null });
      await ctx.loadProfiles(id);
      await oblabScan(ctx, {silent:true});
      O.msg = 'Mods actualizados en la misma instancia (' + id + ').';
      O.res=null; O.busy=false; R();
    }
  } catch (ex) { err(ex); }
}

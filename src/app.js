const { invoke } = window.__TAURI__.core;

// ── Estado global ─────────────────────────────────────────────
let config = {
  channels: [],
  videos_per_channel: 5,
};

// ── Referencias DOM ───────────────────────────────────────────
const main            = document.getElementById("main");
const statusBar       = document.getElementById("status-bar");
const statusText      = document.getElementById("status-text");
const btnRefresh      = document.getElementById("btn-refresh");
const btnSettings     = document.getElementById("btn-settings");
const overlay         = document.getElementById("settings-overlay");
const btnClose        = document.getElementById("btn-close-settings");
const btnSave         = document.getElementById("btn-save-settings");
const inputLimit      = document.getElementById("input-limit");
const inputAddChannel = document.getElementById("input-add-channel");
const btnAddChannel   = document.getElementById("btn-add-channel");
const addStatus       = document.getElementById("add-channel-status");
const channelList     = document.getElementById("channel-list");
const channelCount    = document.getElementById("channel-count");
const csvDrop         = document.getElementById("csv-drop");
const csvInput        = document.getElementById("csv-file-input");
const csvStatus       = document.getElementById("csv-status");
const btnImportHandles = document.getElementById("btn-import-handles");
const handlesFileInput = document.getElementById("handles-file-input");
const handlesProgress = document.getElementById("handles-progress");
const handlesProgressCount = document.getElementById("handles-progress-count");
const handlesProgressBar = document.getElementById("handles-progress-bar");
const handlesStatus   = document.getElementById("handles-status");
const handlesFailures = document.getElementById("handles-failures");
const ytdlpInfo       = document.getElementById("ytdlp-info");
const btnUpdateYtdlp  = document.getElementById("btn-update-ytdlp");
const ytdlpStatusEl   = document.getElementById("ytdlp-status");
const searchInput     = document.getElementById("search");
const inputQuality    = document.getElementById("input-quality");
const inputSubs       = document.getElementById("input-subs");
const inputAuto       = document.getElementById("input-auto");
const inputNotify     = document.getElementById("input-notify");
const tabVideos       = document.getElementById("tab-videos");
const tabShorts       = document.getElementById("tab-shorts");
const shortsCountEl   = document.getElementById("shorts-count");
const btnLive         = document.getElementById("btn-live");
const liveCountEl     = document.getElementById("live-count");
const btnAdd          = document.getElementById("btn-add");
const addOverlay      = document.getElementById("add-overlay");
const btnAddClose     = document.getElementById("btn-add-close");
const quickInput      = document.getElementById("quick-add-input");
const quickStatus     = document.getElementById("quick-add-status");
const btnQuickAdd     = document.getElementById("btn-quick-add");
const tabFavorites    = document.getElementById("tab-favorites");
const favBar          = document.getElementById("fav-bar");
const favInput        = document.getElementById("fav-input");
const btnFavAdd       = document.getElementById("btn-fav-add");
const favStatus       = document.getElementById("fav-status");
const groupBar        = document.getElementById("group-bar");

const HANDLE_BATCH = 5;
const HANDLE_BATCH_PAUSE_MS = 400;
let handlesParseIssues = [];

// Galería en memoria
let currentData = [];          // últimos canales mostrados
let searchQuery = "";
let baselineVisit = 0;         // última visita anterior: lo publicado después es "nuevo"
let knownIds = new Set();      // videos ya vistos en la galería (para avisar de los nuevos)
let refreshing = false;
let autoTimer = 0;
const metaCache = {};          // id -> { duration, live, upcoming }
const metaTried = new Set();
let metaLoading = false;
let metaPending = false;       // pidieron metadatos mientras había una carga en curso
let liveMode = false;          // vista "Directos"
let shortsMode = false;        // pestaña "Shorts"
const extraLive = new Map();   // directos hallados en la página /live de cada canal
const liveScan = { running: false, done: 0, total: 0, last: 0 };
const LIVE_SCAN_COOLDOWN_MS = 5 * 60 * 1000;
let handlesBusy = false;
let favoritesMode = false;     // pestaña "Favoritos"
let favPlaylists = [];         // listas de Favoritos con sus videos recientes (último fetch)
let activeGroup = null;        // tema elegido (null = todos, "" = sin tema)

// ── Inicialización ────────────────────────────────────────────
async function init() {
  config = await invoke("load_config");
  baselineVisit = config.last_visit || 0;
  config.last_visit = Math.floor(Date.now() / 1000);
  invoke("save_config", { config }).catch(() => {});
  inputLimit.value = config.videos_per_channel;

  if (config.channels.length === 0 && config.favorites.length === 0) {
    renderEmpty();
  } else {
    // Primero lo guardado la última vez (abre al instante); después se actualiza.
    let cached = null;
    try { cached = await invoke("load_cache"); } catch (_) { /* sin caché */ }
    if (cached && cached.length > 0) {
      currentData = orderForConfig(cached);
      knownIds = idsOf(currentData);
      renderGallery();
      loadMeta();
    }
    await refresh();
  }
  setupAutoRefresh();
  ensureYtDlp();   // en segundo plano: no frena la galería
}

// Solo canales que siguen en la lista, con el favorito actual y favoritos primero.
function orderForConfig(data) {
  const byId = new Map(config.channels.map(c => [c.id, c]));
  return data
    .filter(ch => byId.has(ch.id))
    .map(ch => ({ ...ch, favorite: byId.get(ch.id).favorite }))
    .sort((a, b) => (b.favorite ? 1 : 0) - (a.favorite ? 1 : 0));
}

// Todos los ids conocidos (videos y shorts), para detectar lo nuevo.
function idsOf(data) {
  return new Set(data.flatMap(ch => [...ch.videos, ...(ch.shorts || [])].map(v => v.id)));
}

// Solo videos: la duración y el "en vivo" no se piden para los shorts.
function videoIdsOf(data) {
  return new Set(data.flatMap(ch => ch.videos.map(v => v.id)));
}

// ── yt-dlp: la app mantiene su propia copia para que los videos reproduzcan ──
function renderYtdlpInfo(st) {
  if (st.managed) {
    ytdlpInfo.textContent = `yt-dlp ${st.version} instalado. Si un video deja de reproducir, actualizalo.`;
  } else if (st.installed) {
    ytdlpInfo.textContent = `Se usa el yt-dlp del sistema (${st.version}), que puede estar desactualizado. Tocá "Actualizar" para instalar uno propio.`;
  } else {
    ytdlpInfo.textContent = 'yt-dlp no está instalado. Tocá "Actualizar" para descargarlo.';
  }
}

async function refreshYtdlpInfo() {
  try {
    renderYtdlpInfo(await invoke("ytdlp_status"));
  } catch (err) {
    ytdlpInfo.textContent = `No se pudo comprobar yt-dlp: ${err}`;
  }
}

async function installYtdlp(primeraVez) {
  btnUpdateYtdlp.disabled = true;
  ytdlpStatusEl.className = "csv-status";
  ytdlpStatusEl.textContent = "Descargando yt-dlp…";
  showMessage(
    primeraVez
      ? "Primera vez: descargando yt-dlp para poder reproducir videos…"
      : "Actualizando yt-dlp…",
    false
  );
  try {
    const st = await invoke("ytdlp_install");
    renderYtdlpInfo(st);
    ytdlpStatusEl.textContent = `✓ yt-dlp ${st.version} listo.`;
    ytdlpStatusEl.className = "csv-status ok";
    showMessage(`✓ yt-dlp ${st.version} listo.`, false);
  } catch (err) {
    ytdlpStatusEl.textContent = `Error: ${err}`;
    ytdlpStatusEl.className = "csv-status err";
    showMessage(`No se pudo instalar yt-dlp: ${err}`, true);
  } finally {
    btnUpdateYtdlp.disabled = false;
  }
}

async function ensureYtDlp() {
  try {
    const st = await invoke("ytdlp_status");
    renderYtdlpInfo(st);
    if (!st.managed) await installYtdlp(true);
  } catch (err) {
    ytdlpInfo.textContent = `No se pudo comprobar yt-dlp: ${err}`;
  }
}

// ── Render: estado vacío ──────────────────────────────────────
function renderEmpty() {
  groupBar.classList.add("hidden");
  main.innerHTML = `
    <div class="empty-state">
      <div style="font-size:3rem">▶</div>
      <h2>Sin canales configurados</h2>
      <p>Abrí la configuración (⚙) y agregá tus canales favoritos de YouTube.</p>
      <button class="btn btn-primary" id="btn-open-settings-empty">Abrir configuración</button>
    </div>`;
  document.getElementById("btn-open-settings-empty")
    ?.addEventListener("click", openSettings);
}

// ── Render: galería ───────────────────────────────────────────
function normalizeText(str) {
  return String(str ?? "").toLowerCase().normalize("NFD").replace(/[\u0300-\u036f]/g, "");
}

// ── Temas: agrupar canales ───────────────────────────────────
function groupOf(channelId) {
  return config.channels.find(c => c.id === channelId)?.group || "";
}

function groupNames() {
  return [...new Set(config.channels.map(c => c.group).filter(Boolean))]
    .sort((a, b) => a.localeCompare(b, "es", { sensitivity: "base" }));
}

function groupChannels() {
  if (activeGroup === null) return currentData;
  return currentData.filter(ch => groupOf(ch.id) === activeGroup);
}

// Botones de tema, solo en Videos y Shorts y si hay al menos un tema.
function renderGroupBar() {
  const names = groupNames();
  const untagged = config.channels.some(c => !c.group);
  if (activeGroup !== null && !(activeGroup === "" ? untagged && names.length : names.includes(activeGroup))) {
    activeGroup = null;
  }
  groupBar.classList.toggle("hidden", names.length === 0 || favoritesMode || liveMode);
  const chip = (label, value) => `<button type="button" class="tab ${activeGroup === value ? "active" : ""}"
    ${value === null ? "data-group-all" : `data-group="${esc(value)}"`}>${esc(label)}</button>`;
  groupBar.innerHTML = [
    chip("Todos", null),
    ...names.map(n => chip(n, n)),
    untagged ? chip("Sin tema", "") : "",
  ].join("");
}

// Guarda el tema de un canal. Reusa la escritura de un tema que ya exista ("musica" → "Música").
async function setChannelGroup(input) {
  const ch = config.channels.find(c => c.id === input.dataset.id);
  if (!ch) return;
  const typed = input.value.trim();
  const same = config.channels.find(c => c !== ch && c.group && normalizeText(c.group) === normalizeText(typed));
  ch.group = same ? same.group : typed;
  input.value = ch.group;
  renderGroupOptions();
  if (currentData.length > 0) renderGallery();
  try {
    await invoke("save_config", { config });
  } catch (err) {
    showMessage(`No se pudo guardar: ${err}`, true);
  }
}

function renderGroupOptions() {
  document.getElementById("group-options").innerHTML =
    groupNames().map(n => `<option value="${esc(n)}"></option>`).join("");
}

function filteredChannels() {
  const q = normalizeText(searchQuery.trim());
  if (!q) return groupChannels();
  return groupChannels()
    .map(ch => {
      if (normalizeText(ch.name).includes(q)) return ch;
      const videos = ch.videos.filter(v => normalizeText(v.title).includes(q));
      return videos.length ? { ...ch, videos } : null;
    })
    .filter(Boolean);
}

function renderGallery() {
  const scrollY = window.scrollY;
  updateShortsTab();
  renderGroupBar();
  if (favoritesMode) {
    main.innerHTML = renderFavoritesView();
    applyMeta();
    window.scrollTo(0, scrollY);
    return;
  }
  if (!currentData || currentData.length === 0) {
    main.innerHTML = config.channels.length === 0
      ? `<div class="empty-state"><h2>Sin canales</h2><p>Agregá canales con ＋ Canal, o guardá videos y listas en ★ Favoritos.</p></div>`
      : `<div class="empty-state"><h2>No se pudo obtener ningún canal.</h2><p>Revisá tu conexión y volvé a actualizar.</p></div>`;
    return;
  }
  if (shortsMode) {
    main.innerHTML = renderShortsView();
    window.scrollTo(0, scrollY);
    return;
  }
  if (liveMode) {
    main.innerHTML = renderLiveView();
    applyMeta();
    window.scrollTo(0, scrollY);
    return;
  }
  const list = filteredChannels();
  if (list.length === 0) {
    const text = searchQuery.trim()
      ? `No hay canales ni videos que coincidan con "${esc(searchQuery)}".`
      : "Todavía no hay videos cargados en este tema. Tocá ↻ Actualizar.";
    main.innerHTML = `<div class="empty-state"><h2>Sin resultados</h2><p>${text}</p></div>`;
    return;
  }
  main.innerHTML = list.map(ch => renderChannel(ch)).join("");
  applyMeta();
  window.scrollTo(0, scrollY);
}

// Directos y estrenos programados: los de la galería (RSS) y los hallados en /live.
function liveItems() {
  const live = [];
  const upcoming = [];
  const seen = new Set();
  const add = (ch, v, m) => {
    if (!m || seen.has(v.id)) return;
    if (m.live) { live.push({ ch, v }); seen.add(v.id); }
    else if (m.upcoming) { upcoming.push({ ch, v }); seen.add(v.id); }
  };
  for (const found of extraLive.values()) add(found.ch, found.v, found.meta);
  for (const ch of currentData) {
    for (const v of ch.videos) add(ch, v, metaCache[v.id]);
  }
  return [...live, ...upcoming];
}

// Pregunta canal por canal si está transmitiendo (el RSS suele no listar los directos).
async function scanLive(force = false) {
  if (liveScan.running) return;
  if (!force && Date.now() - liveScan.last < LIVE_SCAN_COOLDOWN_MS) return;
  const channels = config.channels;
  if (channels.length === 0) return;
  liveScan.running = true;
  liveScan.done = 0;
  liveScan.total = channels.length;
  extraLive.clear();
  try {
    for (let i = 0; i < channels.length; i += 8) {
      const chunk = channels.slice(i, i + 8);
      const found = await invoke("find_live", { channelIds: chunk.map(c => c.id) });
      for (const f of found) {
        const ch = channels.find(c => c.id === f.channel_id);
        const meta = { duration: 0, live: f.live, upcoming: f.upcoming };
        extraLive.set(f.video_id, {
          ch: { id: f.channel_id, name: ch ? ch.name : f.channel_id },
          v: {
            id: f.video_id,
            title: f.title || "Directo",
            thumbnail: `https://i.ytimg.com/vi/${f.video_id}/hqdefault.jpg`,
            published: "",
            published_ts: 0,
          },
          meta,
        });
        metaCache[f.video_id] = meta;
      }
      liveScan.done += chunk.length;
      updateLiveButton();
      if (liveMode) renderGallery();
    }
    liveScan.last = Date.now();
  } catch (_) {
    /* si falla, quedan los directos que ya se habían encontrado */
  } finally {
    liveScan.running = false;
    updateLiveButton();
    if (liveMode) renderGallery();
  }
}

function updateLiveButton() {
  const n = liveItems().filter(({ v }) => metaCache[v.id]?.live).length;
  liveCountEl.textContent = String(n);
  liveCountEl.classList.toggle("hidden", n === 0);
}

function renderLiveView() {
  const items = liveItems();
  if (items.length === 0) {
    if (liveScan.running) {
      return `<div class="empty-state"><h2>Buscando directos…</h2>
        <p>Preguntando a tus canales: ${liveScan.done}/${liveScan.total}</p></div>`;
    }
    return `<div class="empty-state"><h2>No hay directos ahora</h2>
      <p>Ninguno de tus canales está transmitiendo ni tiene un estreno programado.</p></div>`;
  }
  const cards = items.map(({ ch, v }) => renderVideoCard(v, ch.name)).join("");
  return `<section class="channel-section">
    <div class="channel-header">
      <div class="channel-info"><div class="channel-name">🔴 Directos</div></div>
      <span class="channel-count">${liveScan.running ? `Buscando… ${liveScan.done}/${liveScan.total} · ` : ""}${items.length} ${items.length === 1 ? "video" : "videos"}</span>
    </div>
    <div class="videos-grid">${cards}</div>
  </section>`;
}

function setLiveMode(on) {
  showTab(on ? "live" : "videos");
}

// Shorts de todos los canales en una sola lista, los más nuevos primero.
function shortsItems() {
  const q = normalizeText(searchQuery.trim());
  const items = [];
  for (const ch of groupChannels()) {
    const chMatch = q && normalizeText(ch.name).includes(q);
    for (const v of ch.shorts || []) {
      if (!q || chMatch || normalizeText(v.title).includes(q)) items.push({ ch, v });
    }
  }
  return items.sort((a, b) => (b.v.published_ts || 0) - (a.v.published_ts || 0));
}

function isFavVideo(id) {
  return config.favorites.some(f => f.kind === "video" && f.id === id);
}

// Va al lado de la tarjeta (un botón no puede ir dentro de otro).
function starButton(v, short) {
  const on = isFavVideo(v.id);
  return `<button type="button" class="card-star ${on ? "active" : ""}" data-star-video="${esc(v.id)}"
    data-star-name="${esc(v.title)}" data-star-short="${short ? "1" : ""}"
    title="${on ? "Quitar de favoritos" : "Guardar en favoritos"}">${on ? "★" : "☆"}</button>`;
}

async function toggleVideoFavorite(btn) {
  const id = btn.dataset.starVideo;
  const name = btn.dataset.starName;
  const was = isFavVideo(id);
  config.favorites = was
    ? config.favorites.filter(f => !(f.kind === "video" && f.id === id))
    : [...config.favorites, { kind: "video", id, name, short: btn.dataset.starShort === "1" }];
  if (favoritesMode) {
    renderGallery();
  } else {
    // Sin redibujar todo: no se pierde el lugar en la página.
    main.querySelectorAll(".card-star").forEach(star => {
      if (star.dataset.starVideo !== id) return;
      star.classList.toggle("active", !was);
      star.textContent = was ? "☆" : "★";
      star.title = was ? "Guardar en favoritos" : "Quitar de favoritos";
    });
  }
  try {
    await invoke("save_config", { config });
    showMessage(was ? `Quitado de favoritos: ${name}` : `★ Guardado en favoritos: ${name}`, false);
  } catch (err) {
    showMessage(`No se pudo guardar: ${err}`, true);
  }
}

function renderShortCard(v, channelName) {
  return `
  <div class="card-wrap">
  <button type="button" class="video-card short-card" data-video-id="${esc(v.id)}" data-short="1" title="${esc(v.title)}">
    <div class="thumb-wrap">
      <img src="${esc(v.thumbnail)}" alt="${esc(v.title)}" loading="lazy" />
      ${isNew(v) ? `<span class="new-tag">NUEVO</span>` : ""}
      <div class="play-overlay"><div class="play-btn">▶</div></div>
    </div>
    <div class="video-info">
      <div class="video-title">${esc(v.title)}</div>
      <div class="video-date">${esc(channelName)} · ${esc(v.published)}</div>
    </div>
  </button>
  ${starButton(v, true)}
  </div>`;
}

function renderShortsView() {
  const items = shortsItems();
  if (items.length === 0) {
    const text = searchQuery.trim()
      ? `No hay shorts que coincidan con "${esc(searchQuery)}".`
      : "No hay shorts recientes en tus canales.";
    return `<div class="empty-state"><h2>Sin shorts</h2><p>${text}</p></div>`;
  }
  const nuevos = items.filter(({ v }) => isNew(v)).length;
  const badge = nuevos > 0
    ? `<span class="new-badge">${nuevos} ${nuevos === 1 ? "nuevo" : "nuevos"}</span>`
    : "";
  return `<section class="channel-section">
    <div class="channel-header">
      <div class="channel-info"><div class="channel-name">Shorts</div></div>
      ${badge}
      <span class="channel-count">${items.length} ${items.length === 1 ? "short" : "shorts"}</span>
    </div>
    <div class="shorts-grid">${items.map(({ ch, v }) => renderShortCard(v, ch.name)).join("")}</div>
  </section>`;
}

function updateShortsTab() {
  const n = currentData.reduce((sum, ch) => sum + (ch.shorts || []).filter(isNew).length, 0);
  shortsCountEl.textContent = String(n);
  shortsCountEl.classList.toggle("hidden", n === 0);
}

// ── Favoritos: videos y listas de reproducción pegados a mano ─
// Los videos sueltos se muestran con su título guardado; las listas traen sus videos recientes.
function favoriteSections() {
  const singles = [];
  const playlists = [];
  for (const f of config.favorites || []) {
    if (f.kind === "video") {
      singles.push({
        id: f.id,
        title: f.name || f.id,
        thumbnail: `https://i.ytimg.com/vi/${f.id}/hqdefault.jpg`,
        published: "",
        published_ts: 0,
        short: !!f.short,
      });
    } else {
      const data = favPlaylists.find(p => p.id === f.id);
      playlists.push({ id: f.id, name: data?.name || f.name, videos: data ? data.videos : null });
    }
  }
  return { singles, playlists };
}

function favoriteVideoIds() {
  const { singles, playlists } = favoriteSections();
  return [
    ...singles.map(v => v.id),
    ...playlists.flatMap(p => (p.videos || []).map(v => v.id)),
  ];
}

function renderFavoritesView() {
  const { singles, playlists } = favoriteSections();
  if (singles.length === 0 && playlists.length === 0) {
    return `<div class="empty-state"><h2>Sin favoritos</h2>
      <p>Pegá arriba la URL de un video o de una lista de reproducción para guardarla acá.</p></div>`;
  }
  let html = "";
  if (singles.length > 0) {
    const cards = singles.map(v => renderVideoCard(v)).join("");
    html += `<section class="channel-section">
      <div class="channel-header">
        <div class="channel-info"><div class="channel-name">★ Videos</div></div>
        <span class="channel-count">${singles.length} ${singles.length === 1 ? "video" : "videos"}</span>
      </div>
      <div class="videos-grid">${cards}</div>
    </section>`;
  }
  for (const pl of playlists) {
    const videos = pl.videos ?? [];
    const nuevos = videos.filter(isNew).length;
    const newBadge = nuevos > 0
      ? `<span class="new-badge">${nuevos} ${nuevos === 1 ? "nuevo" : "nuevos"}</span>`
      : "";
    const body = pl.videos === null
      ? `<p class="error-note">Todavía no se pudo cargar esta lista. Tocá ↻ Actualizar.</p>`
      : (videos.length
          ? videos.map(v => renderVideoCard(v, pl.name)).join("")
          : `<p class="error-note">La lista no tiene videos disponibles.</p>`);
    html += `<section class="channel-section" data-playlist-id="${esc(pl.id)}">
      <div class="channel-header">
        <button type="button" class="btn-star btn-star-header active" data-remove-fav="${esc(pl.id)}"
                title="Quitar de favoritos">⭐</button>
        <div class="channel-avatar channel-initial" aria-hidden="true">${esc(channelInitial(pl.name))}</div>
        <div class="channel-info">
          <div class="channel-name">${esc(pl.name)}</div>
          <button type="button" class="channel-link" data-open-playlist="${esc(pl.id)}">Ver lista</button>
        </div>
        ${newBadge}
        <span class="channel-count">${videos.length} ${videos.length === 1 ? "video" : "videos"}</span>
      </div>
      <div class="videos-grid">${body}</div>
    </section>`;
  }
  return html;
}

// Pide los videos recientes de las listas guardadas. Si una falla, queda la última copia.
async function refreshFavoritePlaylists() {
  const lists = (config.favorites || []).filter(f => f.kind === "playlist");
  if (lists.length === 0) {
    favPlaylists = [];
    return;
  }
  try {
    const fresh = await invoke("fetch_favorites", {
      favorites: lists,
      limit: config.videos_per_channel,
    });
    const byId = new Map(fresh.map(p => [p.id, p]));
    // La lista de favoritos pudo cambiar mientras se esperaba: se usa la actual.
    favPlaylists = config.favorites
      .filter(f => f.kind === "playlist")
      .map(f => byId.get(f.id) ?? favPlaylists.find(p => p.id === f.id))
      .filter(Boolean);
  } catch (_) {
    /* sin conexión: se queda lo último que se cargó */
  }
}

async function addFavorite() {
  const input = favInput.value.trim();
  if (!input || btnFavAdd.disabled) return;
  btnFavAdd.disabled = true;
  favStatus.className = "csv-status";
  favStatus.textContent = "Buscando…";
  try {
    const item = await invoke("resolve_favorite", { input });
    if (config.favorites.some(f => f.kind === item.kind && f.id === item.id)) {
      favStatus.textContent = `"${item.name}" ya está en favoritos.`;
      return;
    }
    config.favorites = [...config.favorites, item];
    await invoke("save_config", { config });
    favInput.value = "";
    favStatus.textContent = `✓ "${item.name}" agregado.`;
    favStatus.className = "csv-status ok";
    await refreshFavoritePlaylists();
    renderGallery();
    loadMeta();
  } catch (err) {
    favStatus.textContent = `Error: ${err}`;
    favStatus.className = "csv-status err";
  } finally {
    btnFavAdd.disabled = false;
  }
}

async function removeFavorite(id) {
  config.favorites = config.favorites.filter(f => f.id !== id);
  favPlaylists = favPlaylists.filter(p => p.id !== id);
  renderGallery();
  try {
    await invoke("save_config", { config });
  } catch (err) {
    showMessage(`No se pudo guardar: ${err}`, true);
  }
}

async function openPlaylist(id) {
  try {
    await window.__TAURI__.opener.openUrl(`https://www.youtube.com/playlist?list=${id}`);
  } catch (err) {
    showMessage(String(err), true);
  }
}

function showTab(which) {
  shortsMode = which === "shorts";
  liveMode = which === "live";
  favoritesMode = which === "favorites";
  tabVideos.classList.toggle("active", which === "videos");
  tabShorts.classList.toggle("active", shortsMode);
  tabFavorites.classList.toggle("active", favoritesMode);
  favBar.classList.toggle("hidden", !favoritesMode);
  btnLive.classList.toggle("active", liveMode);
  renderGroupBar();
  if (liveMode) scanLive();
  if (config.channels.length === 0 && config.favorites.length === 0) {
    renderEmpty();
  } else if (!favoritesMode && currentData.length === 0 && refreshing) {
    main.innerHTML = `<div class="empty-state"><h2>Cargando…</h2></div>`;
  } else {
    renderGallery();
  }
  window.scrollTo(0, 0);
}

function isNew(v) {
  return baselineVisit > 0 && (v.published_ts || 0) > baselineVisit;
}

function formatDuration(total) {
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const sec = String(total % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${sec}` : `${m}:${sec}`;
}

// Duración y "en vivo": llegan aparte porque el RSS no los trae.
function applyMeta() {
  updateLiveButton();
  main.querySelectorAll(".video-card").forEach(card => {
    const meta = metaCache[card.dataset.videoId];
    if (!meta) return;
    const dur = card.querySelector(".dur-badge");
    const live = card.querySelector(".live-badge");
    if (!dur || !live) return;
    if (meta.live || meta.upcoming) {
      live.textContent = meta.live ? "● EN VIVO" : "PRÓXIMO";
      live.classList.remove("hidden");
      dur.classList.add("hidden");
    } else if (meta.duration > 0) {
      dur.textContent = formatDuration(meta.duration);
      dur.classList.remove("hidden");
      live.classList.add("hidden");
    }
  });
}

async function loadMeta() {
  if (metaLoading) { metaPending = true; return; }
  metaLoading = true;
  try {
    // Lo que estaba en vivo o programado puede haber cambiado: se vuelve a mirar.
    for (const [id, m] of Object.entries(metaCache)) {
      if ((m.live || m.upcoming) && !extraLive.has(id)) { delete metaCache[id]; metaTried.delete(id); }
    }
    const ids = [...new Set([...videoIdsOf(currentData), ...favoriteVideoIds()])]
      .filter(id => !metaTried.has(id));
    for (let i = 0; i < ids.length; i += 24) {
      const chunk = ids.slice(i, i + 24);
      const res = await invoke("fetch_video_meta", { ids: chunk });
      chunk.forEach(id => metaTried.add(id));
      Object.assign(metaCache, res);
      applyMeta();
      if (liveMode) renderGallery();
    }
  } catch (_) {
    /* sin duración: la galería sigue funcionando igual */
  } finally {
    metaLoading = false;
    if (liveMode) renderGallery();
    if (metaPending) {
      metaPending = false;
      loadMeta();
    }
  }
}

function channelInitial(name) {
  const trimmed = String(name || "").trim();
  const first = Array.from(trimmed)[0];
  return first ? first.toUpperCase() : "?";
}

function renderChannel(ch) {
  const videos  = ch.videos.map(v => renderVideoCard(v)).join("");
  const count   = ch.videos.length;
  const plural  = count === 1 ? "video" : "videos";
  const nuevos  = ch.videos.filter(isNew).length;
  const newBadge = nuevos > 0
    ? `<span class="new-badge">${nuevos} ${nuevos === 1 ? "nuevo" : "nuevos"}</span>`
    : "";
  const favStar = `
    <button type="button"
            class="btn-star btn-star-header ${ch.favorite ? "active" : "inactive"}"
            data-toggle-fav="${esc(ch.id)}"
            title="${ch.favorite ? "Quitar de favoritos" : "Marcar como favorito (aparece primero)"}">
      ${ch.favorite ? "⭐" : "☆"}
    </button>`;

  return `
  <section class="channel-section" data-channel-id="${esc(ch.id)}">
    <div class="channel-header">
      ${favStar}
      <div class="channel-avatar channel-initial" aria-hidden="true">${esc(channelInitial(ch.name))}</div>
      <div class="channel-info">
        <div class="channel-name">${esc(ch.name)}</div>
        <button type="button" class="channel-link" data-open-channel="${esc(ch.id)}">Ver canal</button>
      </div>
      ${newBadge}
      <span class="channel-count">${count} ${plural}</span>
    </div>
    <div class="videos-grid">
      ${videos || `<p class="error-note">No hay videos disponibles para este canal.</p>`}
    </div>
  </section>`;
}

function renderVideoCard(v, subtitle) {
  return `
  <div class="card-wrap">
  <button type="button" class="video-card" data-video-id="${esc(v.id)}" ${v.short ? 'data-short="1"' : ""} title="${esc(v.title)}">
    <div class="thumb-wrap">
      <img src="${esc(v.thumbnail)}"
           alt="${esc(v.title)}"
           loading="lazy"
           onerror="this.src='data:image/svg+xml,<svg xmlns=%22http://www.w3.org/2000/svg%22 viewBox=%220 0 320 180%22><rect width=%22320%22 height=%22180%22 fill=%22%23222%22/><text x=%22160%22 y=%2298%22 text-anchor=%22middle%22 font-size=%2232%22 fill=%22%23555%22>▶</text></svg>'"
      />
      ${isNew(v) ? `<span class="new-tag">NUEVO</span>` : ""}
      <span class="live-badge hidden"></span>
      <span class="dur-badge hidden"></span>
      <div class="play-overlay"><div class="play-btn">▶</div></div>
    </div>
    <div class="video-info">
      <div class="video-title">${esc(v.title)}</div>
      <div class="video-date">${esc(subtitle ?? v.published)}</div>
    </div>
  </button>
  ${starButton(v, v.short)}
  </div>`;
}

async function playVideo(id, short = false) {
  try {
    await invoke("play_video_opts", {
      videoId: id,
      quality: config.quality || "",
      subtitles: config.subtitles || "",
      short,
    });
  } catch (err) {
    showMessage(String(err), true);
  }
}

async function openChannel(id) {
  const url = `https://www.youtube.com/channel/${id}`;
  try {
    await window.__TAURI__.opener.openUrl(url);
  } catch (err) {
    showMessage(String(err), true);
  }
}

// ── Render: lista de canales en settings ──────────────────────
function renderChannelList() {
  channelCount.textContent = config.channels.length;
  if (config.channels.length === 0) {
    channelList.innerHTML = `<p style="font-size:0.82rem;color:var(--text-dim);padding:8px 0">Sin canales. Agregá uno arriba.</p>`;
    return;
  }
  // Favoritos primero en la lista
  // Favoritos arriba; cada grupo de la A a la Z (sin distinguir mayúsculas ni tildes).
  const sorted = [...config.channels].sort((a, b) =>
    (b.favorite ? 1 : 0) - (a.favorite ? 1 : 0) ||
    a.name.localeCompare(b.name, "es", { sensitivity: "base" })
  );
  channelList.innerHTML = sorted.map((ch, i) => `
    <div class="channel-list-item" data-id="${esc(ch.id)}">
      <button class="btn-star ${ch.favorite ? 'active' : 'inactive'}"
              data-id="${esc(ch.id)}"
              title="${ch.favorite ? 'Quitar de favoritos' : 'Marcar como favorito'}">
        ${ch.favorite ? '⭐' : '☆'}
      </button>
      <span class="channel-list-name" title="${esc(ch.name)}">${esc(ch.name)}</span>
      <input class="field-input channel-group" data-id="${esc(ch.id)}" list="group-options" maxlength="30"
             value="${esc(ch.group || "")}" placeholder="Tema" aria-label="Tema de ${esc(ch.name)}" />
      <button class="btn-remove" data-id="${esc(ch.id)}" title="Eliminar canal">✕</button>
    </div>
  `).join("");

  renderGroupOptions();
  channelList.querySelectorAll(".channel-group").forEach(input => {
    input.addEventListener("change", () => setChannelGroup(input));
  });

  // Eventos estrella y eliminar
  channelList.querySelectorAll(".btn-star").forEach(btn => {
    btn.addEventListener("click", () => toggleFavorite(btn.dataset.id));
  });
  channelList.querySelectorAll(".btn-remove").forEach(btn => {
    btn.addEventListener("click", () => removeChannel(btn.dataset.id));
  });
}

function toggleFavorite(id) {
  const ch = config.channels.find(c => c.id === id);
  if (ch) ch.favorite = !ch.favorite;
  renderChannelList();
}

function removeChannel(id) {
  config.channels = config.channels.filter(c => c.id !== id);
  renderChannelList();
}

// ── Agregar canal manualmente ─────────────────────────────────
async function addChannel() {
  const input = inputAddChannel.value.trim();
  if (!input) return;

  btnAddChannel.disabled = true;
  btnAddChannel.textContent = "…";
  addStatus.textContent = "Resolviendo canal…";
  addStatus.className = "csv-status";

  try {
    const ch = await invoke("resolve_channel", { input });

    // Evitar duplicados
    if (config.channels.find(c => c.id === ch.id)) {
      addStatus.textContent = `"${ch.name}" ya está en tu lista.`;
      addStatus.className = "csv-status";
    } else {
      config.channels.push(ch);
      addStatus.textContent = `✓ "${ch.name}" agregado.`;
      addStatus.className = "csv-status ok";
      inputAddChannel.value = "";
      renderChannelList();
    }
  } catch (err) {
    addStatus.textContent = `Error: ${err}`;
    addStatus.className = "csv-status err";
  } finally {
    btnAddChannel.disabled = false;
    btnAddChannel.textContent = "Agregar";
  }
}

// ── Agregar canal desde la pantalla principal ────────────────
function openQuickAdd() {
  quickInput.value = "";
  quickStatus.textContent = "";
  quickStatus.className = "csv-status";
  addOverlay.classList.remove("hidden");
  quickInput.focus();
}

function closeQuickAdd() {
  addOverlay.classList.add("hidden");
}

async function quickAddChannel() {
  const input = quickInput.value.trim();
  if (!input) return;
  btnQuickAdd.disabled = true;
  quickStatus.className = "csv-status";
  quickStatus.textContent = "Resolviendo canal…";
  try {
    const ch = await invoke("resolve_channel", { input });
    if (config.channels.find(c => c.id === ch.id)) {
      quickStatus.textContent = `"${ch.name}" ya está en tu lista.`;
      return;
    }
    config.channels.push(ch);
    await invoke("save_config", { config });
    closeQuickAdd();
    showMessage(`✓ "${ch.name}" agregado.`, false);
    await refresh();
  } catch (err) {
    quickStatus.textContent = `Error: ${err}`;
    quickStatus.className = "csv-status err";
  } finally {
    btnQuickAdd.disabled = false;
  }
}

// ── Import CSV ────────────────────────────────────────────────
// El CSV nunca reemplaza tu lista: solo suma los canales que no tenés,
// y pide confirmación antes (un Takeout puede traer cientos).
async function handleCsv(text) {
  try {
    const channels = await invoke("import_csv", { csvContent: text });
    if (channels.length === 0) {
      csvStatus.textContent = "No se encontraron canales válidos en el CSV.";
      csvStatus.className = "csv-status err";
      return;
    }
    const known = new Set(config.channels.map(c => c.id));
    const fresh = channels.filter(ch => !known.has(ch.id));
    if (fresh.length === 0) {
      csvStatus.textContent = `Los ${channels.length} canales del CSV ya están en tu lista. No se cambió nada.`;
      csvStatus.className = "csv-status";
      return;
    }

    csvStatus.className = "csv-status";
    csvStatus.textContent =
      `El CSV trae ${channels.length} canales y ${fresh.length} no están en tu lista. ` +
      `Tus canales y favoritos actuales no se tocan. `;
    const confirm = document.createElement("button");
    confirm.type = "button";
    confirm.className = "btn btn-ghost";
    confirm.textContent = `Agregar ${fresh.length}`;
    const cancel = document.createElement("button");
    cancel.type = "button";
    cancel.className = "btn btn-ghost";
    cancel.textContent = "Cancelar";
    csvStatus.append(confirm, " ", cancel);

    confirm.addEventListener("click", () => {
      config.channels = [...config.channels, ...fresh.map(ch => ({ ...ch, favorite: false }))];
      csvStatus.textContent = `✓ ${fresh.length} canales agregados.`;
      csvStatus.className = "csv-status ok";
      renderChannelList();
    });
    cancel.addEventListener("click", () => {
      csvStatus.textContent = "Importación cancelada.";
      csvStatus.className = "csv-status";
    });
  } catch (err) {
    csvStatus.textContent = `Error: ${err}`;
    csvStatus.className = "csv-status err";
  }
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function setHandlesBusy(busy) {
  handlesBusy = busy;
  btnImportHandles.classList.toggle("is-disabled", busy);
  btnImportHandles.setAttribute("aria-disabled", busy ? "true" : "false");
  handlesFileInput.disabled = busy;
  btnSave.disabled = busy;
  const retry = document.getElementById("btn-retry-handles");
  if (retry) retry.disabled = busy;
}

function showHandleProgress(done, total) {
  handlesProgress.classList.remove("hidden", "is-ok", "is-err");
  handlesProgressCount.textContent = `${done}/${total}`;
  const pct = total === 0 ? 0 : (done / total) * 100;
  handlesProgressBar.style.width = `${pct}%`;
}

function renderHandleFailures(resolveFailures) {
  const items = [];
  for (const issue of handlesParseIssues) {
    items.push(`<li>Línea ${issue.line}: ${esc(issue.message)}</li>`);
  }
  for (const fail of resolveFailures) {
    items.push(`<li><code>${esc(fail.handle)}</code> — ${esc(fail.error)}</li>`);
  }
  if (items.length === 0) {
    handlesFailures.classList.add("hidden");
    handlesFailures.innerHTML = "";
    return;
  }
  const retry = resolveFailures.length
    ? `<button type="button" id="btn-retry-handles" class="btn btn-ghost">Reintentar</button>`
    : "";
  handlesFailures.classList.remove("hidden");
  handlesFailures.innerHTML = `<ul class="handles-fail-list">${items.join("")}</ul>${retry}`;
  const retryBtn = document.getElementById("btn-retry-handles");
  if (retryBtn) {
    retryBtn.addEventListener("click", () => {
      importHandleRows(resolveFailures.map((fail) => ({
        handle: fail.handle,
        name: fail.name,
        favorite: fail.favorite,
      })));
    });
  }
}

function countLabel(count, one, many) {
  return count === 1 ? one : many.replace("%", String(count));
}

function finishHandleImport(saved, total, failures) {
  const badLines = handlesParseIssues.length;
  const allClean = failures.length === 0 && badLines === 0;
  handlesProgress.classList.toggle("is-ok", allClean);
  handlesProgress.classList.toggle("is-err", !allClean);
  const invalid = badLines
    ? ` ${countLabel(badLines, "1 línea inválida", "% líneas inválidas")}.`
    : "";
  const savedText = saved === 1 ? "1 canal guardado" : `${saved} canales guardados`;
  if (failures.length === 0 && badLines === 0) {
    handlesStatus.textContent = `✓ ${savedText}.`;
    handlesStatus.className = "csv-status ok";
  } else if (failures.length === 0) {
    handlesStatus.textContent = `✓ ${savedText}.${invalid}`;
    handlesStatus.className = "csv-status err";
  } else {
    const failed = countLabel(failures.length, "1 falló", "% fallaron");
    handlesStatus.textContent = `${saved}/${total} guardados. ${failed}.${invalid}`;
    handlesStatus.className = "csv-status err";
  }
  renderHandleFailures(failures);
}

async function importHandleRows(rows) {
  if (handlesBusy || rows.length === 0) return;
  setHandlesBusy(true);
  const failures = [];
  let done = 0;
  const total = rows.length;
  showHandleProgress(0, total);
  handlesStatus.textContent = "Resolviendo handles…";
  handlesStatus.className = "csv-status";
  handlesFailures.classList.add("hidden");

  try {
    for (let i = 0; i < rows.length; i += HANDLE_BATCH) {
      const batch = rows.slice(i, i + HANDLE_BATCH);
      const settled = await Promise.all(batch.map(async (row) => {
        try {
          const id = await invoke("resolve_handle", { handle: row.handle });
          return { ok: true, row, id: String(id) };
        } catch (err) {
          return { ok: false, row, error: String(err) };
        } finally {
          done += 1;
          showHandleProgress(done, total);
        }
      }));

      const imported = [];
      for (const item of settled) {
        if (item.ok) {
          imported.push({
            id: item.id,
            name: item.row.name,
            favorite: item.row.favorite,
          });
        } else {
          failures.push({
            handle: item.row.handle,
            name: item.row.name,
            favorite: item.row.favorite,
            error: item.error,
          });
        }
      }

      if (imported.length > 0) {
        config.channels = await invoke("merge_imported_channels", {
          channels: config.channels,
          imported,
        });
        renderChannelList();
      }

      if (i + HANDLE_BATCH < rows.length) {
        await sleep(HANDLE_BATCH_PAUSE_MS);
      }
    }

    const saved = total - failures.length;
    if (saved > 0) {
      try {
        await invoke("save_config", { config });
      } catch (err) {
        handlesStatus.textContent = `No se pudo escribir config.json: ${err}. Los canales quedaron en la lista: usá Guardar y actualizar.`;
        handlesStatus.className = "csv-status err";
        handlesProgress.classList.add("is-err");
        renderHandleFailures(failures);
        return;
      }
    }
    finishHandleImport(saved, total, failures);
  } catch (err) {
    handlesStatus.textContent = `Error: ${err}`;
    handlesStatus.className = "csv-status err";
    handlesProgress.classList.add("is-err");
    renderHandleFailures(failures);
  } finally {
    setHandlesBusy(false);
  }
}

async function onHandlesFile(file) {
  if (!file || handlesBusy) return;
  let text;
  try {
    text = await file.text();
  } catch (err) {
    handlesStatus.textContent = `Error: ${err}`;
    handlesStatus.className = "csv-status err";
    return;
  }

  try {
    const parsed = await invoke("parse_handles_file", { content: text });
    handlesParseIssues = parsed.issues || [];
    handlesProgress.classList.add("hidden");
    handlesProgress.classList.remove("is-ok", "is-err");
    if (!parsed.rows || parsed.rows.length === 0) {
      handlesStatus.textContent = handlesParseIssues.length
        ? "No hay handles válidos para importar."
        : "El archivo no tiene canales.";
      handlesStatus.className = "csv-status err";
      renderHandleFailures([]);
      return;
    }
    await importHandleRows(parsed.rows);
  } catch (err) {
    handlesParseIssues = [];
    handlesProgress.classList.add("hidden");
    handlesStatus.textContent = `Error: ${err}`;
    handlesStatus.className = "csv-status err";
    renderHandleFailures([]);
  }
}

// ── Settings ──────────────────────────────────────────────────
function openSettings() {
  overlay.classList.remove("hidden");
  inputLimit.value = config.videos_per_channel;
  inputQuality.value = config.quality || "";
  inputSubs.value = config.subtitles || "";
  inputAuto.value = String(config.auto_refresh_minutes || 0);
  inputNotify.checked = !!config.notifications;
  // Las notificaciones de escritorio todavía no existen en Windows.
  document.querySelectorAll(".notify-setting").forEach(el =>
    el.classList.toggle("hidden", /Windows/i.test(navigator.userAgent)));
  addStatus.textContent = "";
  csvStatus.textContent = "";
  addStatus.className = csvStatus.className = "csv-status";
  renderChannelList();
  refreshYtdlpInfo();
}

function closeSettings() {
  overlay.classList.add("hidden");
}

async function saveSettings() {
  config.videos_per_channel = Math.min(15, Math.max(1, parseInt(inputLimit.value) || 5));
  config.quality = inputQuality.value;
  config.subtitles = inputSubs.value;
  config.auto_refresh_minutes = parseInt(inputAuto.value) || 0;
  config.notifications = inputNotify.checked;
  await invoke("save_config", { config });
  setupAutoRefresh();
  closeSettings();
  currentData = orderForConfig(currentData);
  await refresh();
}

// ── Actualizar galería ────────────────────────────────────────
async function refresh({ quiet = false } = {}) {
  if (refreshing) return;
  if (config.channels.length === 0 && config.favorites.length === 0) {
    if (favoritesMode) renderGallery();
    else renderEmpty();
    return;
  }
  refreshing = true;
  if (!quiet) {
    setLoading(true, config.channels.length > 0
      ? `Obteniendo ${config.channels.length} canales…`
      : "Obteniendo favoritos…");
  }
  try {
    const previous = knownIds;
    const hadShorts = currentData.some(ch => (ch.shorts || []).length > 0);
    const favorites = refreshFavoritePlaylists().then(() => {
      if (favoritesMode) renderGallery();
      loadMeta();
    });
    const channels = config.channels.length > 0
      ? await invoke("fetch_all_channels", { config })
      : [];
    currentData = channels;
    knownIds = idsOf(channels);
    renderGallery();
    notifyNewVideos(previous, channels, hadShorts);
    loadMeta();
    await favorites;
  } catch (err) {
    if (currentData.length === 0 && !favoritesMode) {
      main.innerHTML = `<div class="empty-state"><h2>Error al obtener los canales</h2><p>${esc(String(err))}</p></div>`;
    } else if (!quiet) {
      showMessage(`No se pudo actualizar: ${err}`, true);
    }
  } finally {
    refreshing = false;
    if (!quiet) setLoading(false);
  }
}

// Aviso de escritorio por videos nuevos de canales favoritos.
async function notifyNewVideos(previous, channels, hadShorts) {
  if (!config.notifications || previous.size === 0) return;
  const fresh = [];
  for (const ch of channels) {
    if (!ch.favorite) continue;
    for (const v of ch.videos) {
      if (!previous.has(v.id)) fresh.push({ channel: ch.name, title: v.title, short: false });
    }
    // Si la caché venía de una versión sin shorts, no avisamos de todos de golpe.
    if (hadShorts) {
      for (const v of ch.shorts || []) {
        if (!previous.has(v.id)) fresh.push({ channel: ch.name, title: v.title, short: true });
      }
    }
  }
  if (fresh.length === 0) return;
  let title;
  let body;
  if (fresh.length === 1) {
    title = fresh[0].short ? `${fresh[0].channel} · short` : fresh[0].channel;
    body = fresh[0].title;
  } else {
    const shorts = fresh.filter(f => f.short).length;
    const videos = fresh.length - shorts;
    const parts = [];
    if (videos) parts.push(`${videos} ${videos === 1 ? "video" : "videos"}`);
    if (shorts) parts.push(`${shorts} ${shorts === 1 ? "short" : "shorts"}`);
    title = `${parts.join(" y ")} nuevos`;
    body = [...new Set(fresh.map(f => f.channel))].slice(0, 4).join(", ");
  }
  try {
    await invoke("notify", { title, body });
  } catch (err) {
    showMessage(String(err), true);
  }
}

function setupAutoRefresh() {
  clearInterval(autoTimer);
  const minutes = config.auto_refresh_minutes || 0;
  if (minutes <= 0) return;
  autoTimer = setInterval(() => {
    if (overlay.classList.contains("hidden")) refresh({ quiet: true });
  }, minutes * 60000);
}

// ── Helpers ───────────────────────────────────────────────────
function esc(str) {
  return String(str ?? "")
    .replace(/&/g, "&amp;").replace(/</g, "&lt;")
    .replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

function setLoading(loading, text = "Cargando…") {
  statusBar.classList.toggle("hidden", !loading);
  statusBar.classList.remove("status-error");
  statusText.textContent = text;
  btnRefresh.disabled = loading;
  btnRefresh.querySelector(".btn-icon").style.animation =
    loading ? "spin 1s linear infinite" : "";
}

let messageTimer = 0;
function showMessage(text, isError, ms = 5000) {
  statusBar.classList.remove("hidden");
  statusBar.classList.toggle("status-error", isError);
  statusText.textContent = text;
  clearTimeout(messageTimer);
  messageTimer = setTimeout(() => statusBar.classList.add("hidden"), ms);
}

// ── Event listeners ───────────────────────────────────────────
// Estrella en la galería: cambia el favorito y guarda al instante.
async function toggleFavoriteFromGallery(btn) {
  const id = btn.dataset.toggleFav;
  const ch = config.channels.find(c => c.id === id);
  if (!ch) return;
  ch.favorite = !ch.favorite;
  btn.classList.toggle("active", ch.favorite);
  btn.classList.toggle("inactive", !ch.favorite);
  btn.textContent = ch.favorite ? "⭐" : "☆";
  btn.title = ch.favorite ? "Quitar de favoritos" : "Marcar como favorito (aparece primero)";
  try {
    await invoke("save_config", { config });
    showMessage(
      ch.favorite
        ? `⭐ "${ch.name}" es favorito. Va a aparecer primero al actualizar.`
        : `"${ch.name}" ya no es favorito.`,
      false
    );
  } catch (err) {
    showMessage(`No se pudo guardar: ${err}`, true);
  }
}

main.addEventListener("click", (event) => {
  const star = event.target.closest("[data-toggle-fav]");
  if (star && main.contains(star)) {
    toggleFavoriteFromGallery(star);
    return;
  }
  const videoStar = event.target.closest("[data-star-video]");
  if (videoStar && main.contains(videoStar)) {
    toggleVideoFavorite(videoStar);
    return;
  }
  const unfav = event.target.closest("[data-remove-fav]");
  if (unfav && main.contains(unfav)) {
    removeFavorite(unfav.dataset.removeFav);
    return;
  }
  const playlist = event.target.closest("[data-open-playlist]");
  if (playlist && main.contains(playlist)) {
    openPlaylist(playlist.dataset.openPlaylist);
    return;
  }
  const card = event.target.closest("[data-video-id]");
  if (card && main.contains(card)) {
    playVideo(card.dataset.videoId, card.dataset.short === "1");
    return;
  }
  const channel = event.target.closest("[data-open-channel]");
  if (channel && main.contains(channel)) {
    openChannel(channel.dataset.openChannel);
  }
});

btnRefresh.addEventListener("click", () => { refresh(); if (liveMode) scanLive(true); });
btnLive.addEventListener("click", () => showTab(liveMode ? "videos" : "live"));
tabVideos.addEventListener("click", () => showTab("videos"));
tabShorts.addEventListener("click", () => showTab("shorts"));
tabFavorites.addEventListener("click", () => showTab("favorites"));
groupBar.addEventListener("click", (event) => {
  const chip = event.target.closest("button");
  if (!chip) return;
  activeGroup = chip.hasAttribute("data-group-all") ? null : chip.dataset.group;
  renderGallery();
  window.scrollTo(0, 0);
});
btnFavAdd.addEventListener("click", addFavorite);
favInput.addEventListener("keydown", e => { if (e.key === "Enter") addFavorite(); });
btnAdd.addEventListener("click", openQuickAdd);
btnAddClose.addEventListener("click", closeQuickAdd);
btnQuickAdd.addEventListener("click", quickAddChannel);
quickInput.addEventListener("keydown", e => {
  if (e.key === "Enter") quickAddChannel();
  if (e.key === "Escape") closeQuickAdd();
});
addOverlay.addEventListener("click", e => { if (e.target === addOverlay) closeQuickAdd(); });

// ── Buscar canales en YouTube ────────────────────────────────
const findOverlay = document.getElementById("find-overlay");
const findInput   = document.getElementById("find-input");
const findStatus  = document.getElementById("find-status");
const findResults = document.getElementById("find-results");
const btnFind     = document.getElementById("btn-find");
let findHits = [];
let findAdded = false;

function openFind() {
  findOverlay.classList.remove("hidden");
  findInput.focus();
  findInput.select();
}

// Los videos de los canales nuevos se traen al cerrar, una sola vez.
function closeFind() {
  findOverlay.classList.add("hidden");
  if (findAdded) {
    findAdded = false;
    refresh();
  }
}

function renderFind() {
  const followers = new Intl.NumberFormat("es", { notation: "compact" });
  findResults.innerHTML = findHits.map((hit, i) => {
    const have = config.channels.some(c => c.id === hit.id);
    const meta = [hit.handle, hit.followers != null ? `${followers.format(hit.followers)} suscriptores` : ""]
      .filter(Boolean).join(" · ");
    return `
      <div class="find-item">
        <img class="find-thumb" src="${esc(hit.thumbnail)}" alt="" />
        <div class="find-info">
          <div class="find-name">${esc(hit.name)}</div>
          <div class="find-meta">${esc(meta)}</div>
          <div class="find-desc" title="${esc(hit.description)}">${esc(hit.description)}</div>
        </div>
        <button type="button" class="btn ${have ? "btn-ghost" : "btn-primary"}" data-add-hit="${i}" ${have ? "disabled" : ""}>
          ${have ? "✓ Agregado" : "＋ Agregar"}
        </button>
      </div>`;
  }).join("");
}

async function findChannels() {
  const query = findInput.value.trim();
  if (!query || btnFind.disabled) return;
  btnFind.disabled = true;
  findResults.innerHTML = "";
  findStatus.className = "csv-status";
  findStatus.textContent = "Buscando…";
  try {
    findHits = await invoke("search_channels", { query });
    findStatus.textContent = findHits.length ? "" : "No encontré canales con ese texto.";
    renderFind();
  } catch (err) {
    findStatus.textContent = `Error: ${err}`;
    findStatus.className = "csv-status err";
  } finally {
    btnFind.disabled = false;
  }
}

findResults.addEventListener("click", async (event) => {
  const button = event.target.closest("[data-add-hit]");
  if (!button) return;
  const hit = findHits[Number(button.dataset.addHit)];
  if (!hit || config.channels.some(c => c.id === hit.id)) return;
  config.channels.push({ id: hit.id, name: hit.name, favorite: false, group: "" });
  findAdded = true;
  renderFind();
  try {
    await invoke("save_config", { config });
  } catch (err) {
    findStatus.textContent = `Error al guardar: ${err}`;
    findStatus.className = "csv-status err";
  }
});
document.getElementById("btn-search-channels").addEventListener("click", openFind);
document.getElementById("btn-find-close").addEventListener("click", closeFind);
btnFind.addEventListener("click", findChannels);
findInput.addEventListener("keydown", e => { if (e.key === "Enter") findChannels(); });
findOverlay.addEventListener("keydown", e => { if (e.key === "Escape") closeFind(); });
findOverlay.addEventListener("click", e => { if (e.target === findOverlay) closeFind(); });

let searchTimer = 0;
searchInput.addEventListener("input", () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => {
    searchQuery = searchInput.value;
    if (currentData.length > 0) renderGallery();
  }, 150);
});
document.addEventListener("keydown", e => {
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
    e.preventDefault();
    searchInput.focus();
    searchInput.select();
  } else if (e.key === "Escape" && document.activeElement === searchInput) {
    searchInput.value = "";
    searchQuery = "";
    searchInput.blur();
    if (currentData.length > 0) renderGallery();
  }
});
btnSettings.addEventListener("click", openSettings);
document.getElementById("btn-youtube").addEventListener("click", async () => {
  try {
    await window.__TAURI__.opener.openUrl("https://www.youtube.com/");
  } catch (err) {
    showMessage(String(err), true);
  }
});
document.getElementById("btn-quit").addEventListener("click", () => {
  window.__TAURI__.window.getCurrentWindow().close();
});
btnClose.addEventListener("click", closeSettings);
btnSave.addEventListener("click", saveSettings);
overlay.addEventListener("click", e => { if (e.target === overlay) closeSettings(); });

btnUpdateYtdlp.addEventListener("click", () => installYtdlp(false));
btnAddChannel.addEventListener("click", addChannel);
inputAddChannel.addEventListener("keydown", e => { if (e.key === "Enter") addChannel(); });

csvInput.addEventListener("change", async () => {
  const file = csvInput.files[0];
  if (!file) return;
  await handleCsv(await file.text());
  csvInput.value = "";
});

csvDrop.addEventListener("dragover",  e => { e.preventDefault(); csvDrop.classList.add("drag-over"); });
csvDrop.addEventListener("dragleave", () => csvDrop.classList.remove("drag-over"));
csvDrop.addEventListener("drop", async e => {
  e.preventDefault();
  csvDrop.classList.remove("drag-over");
  const file = e.dataTransfer.files[0];
  if (file) await handleCsv(await file.text());
});

handlesFileInput.addEventListener("change", async () => {
  const file = handlesFileInput.files[0];
  handlesFileInput.value = "";
  if (file) await onHandlesFile(file);
});

// Si mpv se cierra con error, mostramos lo último que dijo.
window.__TAURI__.event?.listen("mpv-error", (event) => {
  const detail = String(event.payload || "").trim();
  showMessage(
    detail ? `mpv no pudo reproducir el video:\n${detail}` : "mpv se cerró con un error.",
    true,
    20000
  );
});

// ── Arranque ──────────────────────────────────────────────────
init();

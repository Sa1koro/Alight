<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { page } from '$app/state';
  import 'maplibre-gl/dist/maplibre-gl.css';
  import { api, mapApi, tileUrl, thumbUrl, type MapConfig, type TimelineAsset } from '$lib/api';
  import { wgsToGcj } from '$lib/geo';
  import { filter, filterQuery } from '$lib/filter.svelte';
  import { openViewer } from '$lib/viewer-state.svelte';
  import { live } from '$lib/live.svelte';
  import { ui } from '$lib/ui.svelte';
  import { Selection } from '$lib/selection.svelte';
  import Gallery from '$lib/Gallery.svelte';
  import SelectionBar from '$lib/SelectionBar.svelte';
  import ActiveFilters from '$lib/ActiveFilters.svelte';
  import MapSettings from '$lib/MapSettings.svelte';
  import Sheet from '$lib/Sheet.svelte';
  import type { Section } from '$lib/gallery-layout';
  import X from '@lucide/svelte/icons/x';
  import Scan from '@lucide/svelte/icons/scan';
  import Plus from '@lucide/svelte/icons/plus';
  import Minus from '@lucide/svelte/icons/minus';
  import Layers from '@lucide/svelte/icons/layers';
  import WifiOff from '@lucide/svelte/icons/wifi-off';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';

  let el: HTMLDivElement;
  let count = $state(0);
  let loadingPts = $state(true);
  let panel = $state<{ total: number; loading: boolean } | null>(null);
  let items = $state.raw<TimelineAsset[]>([]);
  let gallery = $state<Gallery>();
  // Phone: the panel is a bottom sheet that snaps between peek and full.
  let sheetFull = $state(false);
  let sheetDrag = $state(0);
  const selection = new Selection();

  let map: any;
  let maplibregl: any;
  let mapReady = $state(false);
  let fitted = false;
  let bounds: any = null;
  /** Every located photo as [id, lat, lon], in the coordinates of the current map source. */
  let pts: [number, number, number][] = [];
  let ptsReady = false;

  // ---- base map: tiles come through the server (its cache, its proxy setting) ----
  let cfg = $state<MapConfig | null>(null);
  let tileVer = 0;
  /** Tiles that failed since the last one that loaded. */
  let errStreak = $state(0);
  let failWhy = $state('');
  const NO_COVERAGE = 'no-coverage';
  let failHidden = $state(false);
  let retrying = $state(false);
  let checking = false;
  let autoRetried = false;
  let settingsOpen = $state(false);
  const coord = $derived(cfg?.coord ?? 'wgs84');
  // The dark theme dims drawn maps by inverting them; imagery and already-dark styles are left alone.
  const invert = $derived(ui.dark && (cfg ? cfg.kind === 'map' && !cfg.dark : true));
  const tilesFailing = $derived(errStreak >= 4);
  // Ask the server why, once: it downloads the tiles, so only it knows (proxy refused, timeout, blocked...).
  $effect(() => {
    if (!tilesFailing || !cfg) return;
    untrack(() => {
      if (failWhy || checking) return;
      const offline = cfg!.source.startsWith('offline:');
      checking = true;
      mapApi
        .test()
        .then((t) => {
          if (!t.ok) failWhy = t.error ?? '';
          else if (offline) failWhy = NO_COVERAGE;
          else if (!autoRetried) {
            // The source answers now (the failures were older, or the server had paused after several): once more.
            autoRetried = true;
            reloadBase(false);
          } else failWhy = '有一部分地图图片下载失败';
        })
        .catch(() => {})
        .finally(() => (checking = false));
    });
  });

  function baseSource() {
    // Older server without the tile endpoint: straight from OpenStreetMap, as before.
    if (!cfg) return { type: 'raster', tiles: ['https://tile.openstreetmap.org/{z}/{x}/{y}.png'], tileSize: 256, maxzoom: 19, attribution: '© OpenStreetMap contributors' };
    const esc = (t: string) => t.replace(/[<>&]/g, (c) => (c === '<' ? '&lt;' : c === '>' ? '&gt;' : '&amp;'));
    return {
      type: 'raster',
      // The source id is part of the URL, so the browser never shows one source's cached tiles for another.
      tiles: [`${location.origin}${tileUrl}?s=${encodeURIComponent(cfg.source)}&v=${tileVer}`],
      tileSize: 256,
      maxzoom: cfg.max_zoom || 19,
      attribution: esc(cfg.attribution ?? '')
    };
  }
  function applyBase() {
    if (!map) return;
    errStreak = 0;
    failWhy = '';
    failHidden = false;
    if (map.getLayer('base')) map.removeLayer('base');
    if (map.getSource('base')) map.removeSource('base');
    map.addSource('base', baseSource());
    map.addLayer({ id: 'base', type: 'raster', source: 'base' }, map.getLayer('hit') ? 'hit' : undefined);
  }
  async function loadConfig() {
    cfg = await mapApi.config().catch(() => null);
  }
  /** The settings sheet saved something: new source, proxy or cleared cache. */
  async function reloadBase(byUser: boolean) {
    if (byUser) autoRetried = false;
    await loadConfig();
    tileVer++;
    applyBase();
  }
  const settingsChanged = () => reloadBase(true);
  async function retryTiles() {
    retrying = true;
    await reloadBase(true);
    retrying = false;
  }

  // GCJ-02 sources (AMap and the like) need the shifted coordinates; the server converts them.
  const query = $derived(filterQuery({ ...filter.f, dir: undefined }, coord === 'gcj02' ? { coord: 'gcj02' } : {}));

  async function loadPoints(q: string) {
    loadingPts = true;
    pts = await api.mapPoints(q);
    ptsReady = true;
    count = pts.length;
    const data = {
      type: 'FeatureCollection',
      features: pts.map(([id, lat, lon]) => ({ type: 'Feature', properties: { id }, geometry: { type: 'Point', coordinates: [lon, lat] } }))
    };
    const src = map.getSource('assets');
    if (src) src.setData(data);
    else
      map.addSource('assets', {
        type: 'geojson',
        data,
        cluster: true,
        clusterRadius: 70,
        clusterMaxZoom: 17,
        clusterProperties: { cover: ['max', ['get', 'id']] }
      });
    if (!map.getLayer('hit')) {
      // Invisible layer so the source is tiled and queryable; the visible markers are HTML.
      map.addLayer({ id: 'hit', type: 'circle', source: 'assets', paint: { 'circle-radius': 0, 'circle-opacity': 0 } });
    }
    if (pts.length) {
      bounds = new maplibregl.LngLatBounds();
      pts.forEach(([, lat, lon]) => bounds.extend([lon, lat]));
      if (!fitted && !place) {
        fitted = true;
        fitAll(false);
      }
    }
    loadingPts = false;
    setTimeout(updateMarkers, 50);
    if (wanted) showAround();
  }
  function fitAll(anim = true) {
    if (bounds) map.fitBounds(bounds, { padding: ui.compact ? 40 : 80, maxZoom: 12, duration: anim ? 600 : 0 });
  }

  // HTML photo markers for whatever clusters / points are on screen.
  const markers = new Map<string, any>();
  function updateMarkers() {
    if (!map?.getSource('assets')) return;
    const seen = new Set<string>();
    for (const f of map.querySourceFeatures('assets')) {
      const p = f.properties;
      const key = p.cluster ? `c${p.cluster_id}` : `p${p.id}`;
      if (seen.has(key)) continue;
      seen.add(key);
      if (markers.has(key)) continue;
      const cover = p.cluster ? p.cover : p.id;
      const n = p.cluster ? p.point_count : 1;
      const node = document.createElement('button');
      node.className = 'pmark' + (n > 1 ? ' multi' : '');
      node.innerHTML = `<img src="${thumbUrl(cover)}" data-id="${cover}" alt="" loading="lazy">` + (n > 1 ? `<span>${p.point_count_abbreviated}</span>` : '');
      node.onclick = (e) => {
        e.stopPropagation();
        if (p.cluster) openCluster(p.cluster_id, n);
        else showIds([p.id]);
      };
      const m = new maplibregl.Marker({ element: node }).setLngLat(f.geometry.coordinates).addTo(map);
      markers.set(key, m);
    }
    for (const [key, m] of markers) {
      if (!seen.has(key)) {
        m.remove();
        markers.delete(key);
      }
    }
  }

  // The markers are plain DOM, not template: when thumbnails were made again, their pictures are
  // pointed at the new addresses by hand.
  $effect(() => {
    live.epoch;
    for (const m of markers.values()) {
      const im = m.getElement().querySelector('img') as HTMLImageElement | null;
      const url = im?.dataset.id ? thumbUrl(Number(im.dataset.id)) : null;
      if (im && url && im.getAttribute('src') !== url) im.src = url;
    }
  });

  async function openCluster(clusterId: number, n: number) {
    panel = { total: n, loading: true };
    const leaves = await map.getSource('assets').getClusterLeaves(clusterId, Infinity, 0);
    await showIds(leaves.map((l: any) => l.properties.id));
  }
  /** Ids of the photos inside the part of the map that is not covered by the panel. */
  function idsInView() {
    const b = map.getBounds();
    return pts.filter(([, lat, lon]) => b.contains([lon, lat])).map((p) => p[0]);
  }
  // Photos in the current view, as a timeline.
  const showVisible = () => showIds(idsInView());

  async function showIds(ids: number[], focus?: number) {
    panel = { total: ids.length, loading: true };
    sheetFull = false;
    selection.clear();
    try {
      const list = await api.brief(ids);
      list.sort((x, y) => (y.taken ?? '').localeCompare(x.taken ?? ''));
      items = list;
    } finally {
      if (panel) panel = { total: ids.length, loading: false };
    }
    if (focus !== undefined) {
      await tick();
      gallery?.reveal({ id: focus });
    }
  }
  function closePanel() {
    panel = null;
    items = [];
    selection.clear();
    pin?.remove();
    pin = null;
  }

  // ---- "show this place" from a photo's details: /map?lat=..&lon=..&focus=<asset id> ----
  const place = $derived.by(() => {
    const sp = page.url.searchParams;
    const lat = Number(sp.get('lat'));
    const lon = Number(sp.get('lon'));
    if (!sp.get('lat') || !sp.get('lon') || !isFinite(lat) || !isFinite(lon)) return null;
    return { lat, lon, focus: Number(sp.get('focus')) || undefined };
  });
  let wanted: { lat: number; lon: number; focus?: number } | null = null;
  let pin: any = null;
  /** Room the side panel (desktop) or bottom sheet (phone) takes, so the place is centred in what stays visible. */
  function panelPadding() {
    return ui.compact ? { bottom: Math.round(el.clientHeight * 0.46) } : { right: Math.min(460, el.clientWidth * 0.45) + 12 };
  }
  $effect(() => {
    const p = place;
    if (!p || !mapReady) return;
    untrack(() => {
      wanted = p;
      map.jumpTo({ center: [p.lon, p.lat], zoom: 14, padding: panelPadding() });
      if (ptsReady) showAround();
    });
  });
  /** Open the panel with the photos around the wanted place, and mark the photo we came from. */
  async function showAround() {
    const w = wanted;
    if (!w) return;
    wanted = null;
    // The photo's own point is already in the map's coordinates (they differ from GPS on GCJ-02 maps).
    const own = w.focus !== undefined ? pts.find((p) => p[0] === w.focus) : undefined;
    const [lat, lon] = own ? [own[1], own[2]] : coord === 'gcj02' ? wgsToGcj(w.lat, w.lon) : [w.lat, w.lon];
    const c: [number, number] = [lon, lat];
    map.jumpTo({ center: c, zoom: 14, padding: panelPadding() });
    pin?.remove();
    const dot = document.createElement('div');
    dot.className = 'here';
    pin = new maplibregl.Marker({ element: dot }).setLngLat(c).addTo(map);
    const ids = idsInView();
    if (w.focus !== undefined && !ids.includes(w.focus)) ids.unshift(w.focus);
    await showIds(ids, w.focus);
  }

  const span = $derived.by(() => {
    const t = items.map((a) => a.taken).filter(Boolean) as string[];
    if (!t.length) return '';
    const a = t[t.length - 1].slice(0, 10);
    const b = t[0].slice(0, 10);
    return a === b ? a : `${a} ~ ${b}`;
  });
  const sections = $derived<Section[]>(items.length ? [{ key: 'all', count: items.length, items }] : []);

  onMount(() => {
    let dead = false;
    (async () => {
      maplibregl = (await import('maplibre-gl')).default;
      await loadConfig();
      if (dead) return;
      const p = untrack(() => place);
      map = new maplibregl.Map({
        container: el,
        style: { version: 8, sources: { base: baseSource() }, layers: [{ id: 'base', type: 'raster', source: 'base' }] },
        center: p ? [p.lon, p.lat] : [110, 30],
        zoom: p ? 14 : 2,
        attributionControl: { compact: true },
        dragRotate: false,
        pitchWithRotate: false
      });
      map.touchZoomRotate.disableRotation();
      // Photo markers do not depend on the base map: do not wait for its tiles (they may never arrive).
      map.once('style.load', () => (mapReady = true));
      map.on('load', () => (mapReady = true));
      map.on('moveend', updateMarkers);
      map.on('sourcedata', (e: any) => {
        if (e.sourceId === 'assets' && e.isSourceLoaded) updateMarkers();
        if (e.sourceId === 'base' && e.tile?.state === 'loaded') errStreak = 0;
      });
      // Tiles that fail to load: after a few in a row the page says why and offers the map settings.
      map.on('error', (e: any) => {
        if (e?.sourceId === 'base') errStreak++;
      });
    })();
    return () => {
      dead = true;
      markers.forEach((m) => m.remove());
      pin?.remove();
      map?.remove();
    };
  });

  $effect(() => {
    const q = query;
    live.tick; // new GPS points arrive while a scan is reading EXIF
    if (mapReady) loadPoints(q).catch(() => (loadingPts = false));
  });

  // Bottom-sheet drag (phone).
  let dragStart: number | null = null;
  function sheetDown(e: PointerEvent) {
    if ((e.target as HTMLElement).closest('button')) return;
    dragStart = e.clientY;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function sheetMove(e: PointerEvent) {
    if (dragStart !== null) sheetDrag = e.clientY - dragStart;
  }
  function sheetUp() {
    if (dragStart === null) return;
    dragStart = null;
    if (sheetDrag < -60) sheetFull = true;
    else if (sheetDrag > 60) sheetFull ? (sheetFull = false) : closePanel();
    sheetDrag = 0;
  }
</script>

<div class="wrap" class:compact={ui.compact}>
  <div class="map" class:dark={invert} bind:this={el}></div>

  <div class="overlay">
    <ActiveFilters albumName={undefined} />
    <div class="info glass">
      {#if loadingPts}<LoaderCircle size={14} class="spin" /> 正在加载…{:else}{count.toLocaleString()} 项有位置信息{/if}
    </div>
    {#if tilesFailing && !failHidden}
      <div class="fail glass" role="status">
        <WifiOff size={16} />
        <span>
          {#if failWhy === NO_COVERAGE}
            离线地图包里没有这片区域或这个缩放级别。可以换一个覆盖更大的离线包，或者改用联网的地图。
          {:else}
            地图加载不出来{#if failWhy}：{failWhy}{/if}。可以换一个地图源、给后台设置代理，或者使用离线地图包。
          {/if}
        </span>
        <button onclick={retryTiles} disabled={retrying}>重试</button>
        <button class="primary" onclick={() => (settingsOpen = true)}>地图设置</button>
        <button class="icon" onclick={() => (failHidden = true)} aria-label="关闭提示" title="先这样看"><X size={16} /></button>
      </div>
    {/if}
  </div>

  <div class="tools">
    <button class="glass" onclick={() => map?.zoomIn()} title="放大"><Plus size={18} /></button>
    <button class="glass" onclick={() => map?.zoomOut()} title="缩小"><Minus size={18} /></button>
    <button class="glass" onclick={() => fitAll()} title="显示全部"><Scan size={17} /></button>
    <button class="glass" onclick={() => (settingsOpen = true)} title="地图源、代理与离线地图"><Layers size={17} /></button>
    <button class="glass wide" onclick={showVisible} disabled={!mapReady}>看这片区域的照片</button>
  </div>

  {#if panel}
    <aside
      class="side"
      class:full={sheetFull}
      style:transform={ui.compact && sheetDrag ? `translateY(${Math.max(sheetFull ? 0 : -400, sheetDrag)}px)` : null}
      style:transition={sheetDrag ? 'none' : null}
    >
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <header onpointerdown={ui.compact ? sheetDown : undefined} onpointermove={sheetMove} onpointerup={sheetUp} onpointercancel={sheetUp}>
        {#if ui.compact}<span class="grab"></span>{/if}
        <div class="hrow">
          <div>
            <b class="tnum">{panel.total.toLocaleString()} 项</b>
            <div class="muted small">{span}</div>
          </div>
          <button class="icon" onclick={closePanel} aria-label="关闭"><X size={18} /></button>
        </div>
      </header>
      <div class="body">
        {#if panel.loading && !items.length}<p class="muted pad">正在加载…</p>{/if}
        <Gallery
          bind:this={gallery}
          {sections}
          sectionHeader={false}
          fixedRow={ui.compact ? 96 : 120}
          {selection}
          onopen={(id, order) => openViewer(id, order)}
        />
      </div>
    </aside>
  {/if}
</div>

<SelectionBar {selection} all={items.map((a) => a.id)} onchanged={() => showIds(items.map((a) => a.id))} />

{#if settingsOpen}
  <Sheet title="地图设置" onclose={() => (settingsOpen = false)} width={620}>
    <MapSettings onchanged={settingsChanged} />
  </Sheet>
{/if}

<style>
  .wrap { position: absolute; inset: 0; overflow: hidden; }
  .map { position: absolute; inset: 0; z-index: 0; isolation: isolate; background: var(--bg-2); }
  .map.dark :global(.maplibregl-canvas) { filter: invert(1) hue-rotate(180deg) brightness(.92) contrast(.88) saturate(.6); }
  .overlay { position: absolute; top: 12px; left: 16px; right: 70px; z-index: 2; pointer-events: none; display: flex; flex-direction: column; align-items: flex-start; gap: 6px; }
  .overlay > :global(*) { pointer-events: auto; }
  .info { font-size: 12.5px; padding: 6px 12px; border-radius: 999px; display: flex; gap: 6px; align-items: center; }
  .fail { display: flex; align-items: center; gap: 8px; padding: 8px 8px 8px 14px; border-radius: 14px; font-size: 13px; max-width: 620px; flex-wrap: wrap; }
  .fail span { flex: 1; min-width: 200px; line-height: 1.5; overflow-wrap: anywhere; }
  .fail button { flex: none; height: 32px; padding: 0 14px; }
  .fail button.icon { width: 32px; padding: 0; }
  .fail > :global(svg) { flex: none; color: var(--warn); }
  .tools { position: absolute; right: 14px; top: 12px; z-index: 2; display: flex; flex-direction: column; gap: 8px; align-items: flex-end; }
  .tools button { width: 40px; height: 40px; padding: 0; border-radius: 12px; color: var(--text); }
  .tools .wide { width: auto; padding: 0 14px; font-size: 13px; border-radius: 999px; margin-top: 6px; }
  .side { position: absolute; top: 12px; right: 12px; bottom: 12px; width: min(460px, 45vw); z-index: 3; display: flex; flex-direction: column;
    background: var(--panel); border: 1px solid var(--line); border-radius: 16px; box-shadow: var(--shadow); overflow: hidden; animation: pop-in .2s var(--ease); }
  .side header { padding: 14px 10px 10px 18px; border-bottom: 1px solid var(--line); flex: none; }
  .hrow { display: flex; justify-content: space-between; align-items: center; }
  .body { position: relative; flex: 1; min-height: 0; }
  .pad { padding: 16px; }
  .compact .tools { top: 10px; right: 10px; }
  .compact .tools .wide { position: fixed; left: 50%; translate: -50% 0; bottom: calc(76px + var(--sab)); top: auto; right: auto; box-shadow: var(--shadow); }
  .compact .side { top: auto; left: 0; right: 0; bottom: 0; width: auto; height: 46%; border-radius: 20px 20px 0 0; border-bottom: 0;
    transition: height .25s var(--ease), transform .25s var(--ease); animation: slide-up .25s var(--ease); z-index: 41; padding-bottom: var(--sab); }
  .compact .side.full { height: calc(100% - 8px); }
  .compact .side header { touch-action: none; padding-top: 6px; }
  .grab { display: block; width: 40px; height: 5px; border-radius: 5px; background: var(--line-2); margin: 0 auto 6px; }
  @keyframes slide-up { from { transform: translateY(100%); } to { transform: none; } }

  :global(.pmark) { width: 48px; height: 48px; padding: 0; border-radius: 12px; border: 2.5px solid #fff; overflow: visible;
    background: #333; box-shadow: 0 4px 14px rgba(0,0,0,.45); cursor: pointer; position: relative; transition: transform .15s; }
  :global(.pmark img) { width: 100%; height: 100%; object-fit: cover; border-radius: 9px; display: block; }
  :global(.pmark.multi) { width: 58px; height: 58px; }
  :global(.pmark.multi::after) { content: ''; position: absolute; inset: 4px -5px -5px 4px; border-radius: 12px; background: rgba(255,255,255,.55); z-index: -1; }
  :global(.pmark span) { position: absolute; top: -9px; right: -9px; background: var(--accent); color: var(--accent-text); font-size: 11px;
    min-width: 20px; height: 20px; padding: 0 6px; border-radius: 999px; font-weight: 700; display: grid; place-items: center; box-shadow: 0 2px 6px rgba(0,0,0,.3); }
  :global(.pmark:hover) { transform: scale(1.08); z-index: 5; }
  /* Where the photo we came from was taken. */
  :global(.here) { width: 18px; height: 18px; border-radius: 50%; background: var(--accent); border: 3px solid #fff; box-shadow: 0 2px 8px rgba(0,0,0,.5);
    pointer-events: none; z-index: 6; }
  :global(.here::after) { content: ''; position: absolute; inset: -3px; border-radius: 50%; border: 2px solid var(--accent); animation: here 1.6s ease-out infinite; }
  @keyframes -global-here { from { transform: scale(1); opacity: .9; } to { transform: scale(3.2); opacity: 0; } }
</style>

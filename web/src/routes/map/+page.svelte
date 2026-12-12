<script lang="ts">
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import 'maplibre-gl/dist/maplibre-gl.css';
  import { api, thumbUrl, type TimelineAsset } from '$lib/api';
  import { filter, filterQuery } from '$lib/filter.svelte';
  import { openViewer } from '$lib/viewer-state.svelte';
  import { live } from '$lib/live.svelte';
  import { ui } from '$lib/ui.svelte';
  import { Selection } from '$lib/selection.svelte';
  import Gallery from '$lib/Gallery.svelte';
  import SelectionBar from '$lib/SelectionBar.svelte';
  import ActiveFilters from '$lib/ActiveFilters.svelte';
  import type { Section } from '$lib/gallery-layout';
  import X from '@lucide/svelte/icons/x';
  import Scan from '@lucide/svelte/icons/scan';
  import Plus from '@lucide/svelte/icons/plus';
  import Minus from '@lucide/svelte/icons/minus';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';

  let el: HTMLDivElement;
  let count = $state(0);
  let loadingPts = $state(true);
  let panel = $state<{ total: number; loading: boolean } | null>(null);
  let items = $state.raw<TimelineAsset[]>([]);
  // Phone: the panel is a bottom sheet that snaps between peek and full.
  let sheetFull = $state(false);
  let sheetDrag = $state(0);
  const selection = new Selection();

  let map: any;
  let maplibregl: any;
  let mapReady = $state(false);
  let fitted = false;
  let bounds: any = null;

  const query = $derived(filterQuery({ ...filter.f, dir: undefined }));

  async function loadPoints(q: string) {
    loadingPts = true;
    const pts = await api.mapPoints(q);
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
      if (!fitted && !page.url.searchParams.get('lat')) {
        fitted = true;
        fitAll(false);
      }
    }
    loadingPts = false;
    setTimeout(updateMarkers, 50);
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
      node.innerHTML = `<img src="${thumbUrl(cover)}" alt="" loading="lazy">` + (n > 1 ? `<span>${p.point_count_abbreviated}</span>` : '');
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

  async function openCluster(clusterId: number, n: number) {
    panel = { total: n, loading: true };
    const leaves = await map.getSource('assets').getClusterLeaves(clusterId, Infinity, 0);
    await showIds(leaves.map((l: any) => l.properties.id));
  }
  // Photos in the current view, as a timeline.
  async function showVisible() {
    const b = map.getBounds();
    const ids = map
      .querySourceFeatures('assets')
      .flatMap((f: any) => (f.properties.cluster ? [] : [f]))
      .filter((f: any) => b.contains(f.geometry.coordinates))
      .map((f: any) => f.properties.id);
    // Clusters: expand their leaves too.
    const src = map.getSource('assets');
    const clusters = map.querySourceFeatures('assets').filter((f: any) => f.properties.cluster && b.contains(f.geometry.coordinates));
    const seen = new Set<number>();
    for (const c of clusters) {
      if (seen.has(c.properties.cluster_id)) continue;
      seen.add(c.properties.cluster_id);
      const leaves = await src.getClusterLeaves(c.properties.cluster_id, Infinity, 0);
      ids.push(...leaves.map((l: any) => l.properties.id));
    }
    await showIds([...new Set<number>(ids)]);
  }

  async function showIds(ids: number[]) {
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
  }
  function closePanel() {
    panel = null;
    items = [];
    selection.clear();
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
    (async () => {
      maplibregl = (await import('maplibre-gl')).default;
      const lat = Number(page.url.searchParams.get('lat'));
      const lon = Number(page.url.searchParams.get('lon'));
      const focus = Number(page.url.searchParams.get('focus'));
      map = new maplibregl.Map({
        container: el,
        // Raster OpenStreetMap tiles; an offline map option is planned.
        style: {
          version: 8,
          sources: {
            osm: {
              type: 'raster',
              tiles: ['https://tile.openstreetmap.org/{z}/{x}/{y}.png'],
              tileSize: 256,
              attribution: '© OpenStreetMap contributors'
            }
          },
          layers: [{ id: 'osm', type: 'raster', source: 'osm' }]
        },
        center: lat || lon ? [lon, lat] : [110, 30],
        zoom: lat || lon ? 15 : 2,
        attributionControl: { compact: true },
        dragRotate: false,
        pitchWithRotate: false
      });
      map.touchZoomRotate.disableRotation();
      map.on('load', () => (mapReady = true));
      map.on('moveend', updateMarkers);
      map.on('sourcedata', (e: any) => e.sourceId === 'assets' && e.isSourceLoaded && updateMarkers());
      if (focus) showIds([focus]);
    })();
    return () => {
      markers.forEach((m) => m.remove());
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
  <div class="map" class:dark={ui.dark} bind:this={el}></div>

  <div class="overlay">
    <ActiveFilters albumName={undefined} />
    <div class="info glass">
      {#if loadingPts}<LoaderCircle size={14} class="spin" /> 正在加载…{:else}{count.toLocaleString()} 项有位置信息{/if}
    </div>
  </div>

  <div class="tools">
    <button class="glass" onclick={() => map?.zoomIn()} title="放大"><Plus size={18} /></button>
    <button class="glass" onclick={() => map?.zoomOut()} title="缩小"><Minus size={18} /></button>
    <button class="glass" onclick={() => fitAll()} title="显示全部"><Scan size={17} /></button>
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

<style>
  .wrap { position: absolute; inset: 0; overflow: hidden; }
  .map { position: absolute; inset: 0; z-index: 0; isolation: isolate; background: var(--bg-2); }
  .map.dark :global(.maplibregl-canvas) { filter: invert(1) hue-rotate(180deg) brightness(.92) contrast(.88) saturate(.6); }
  .overlay { position: absolute; top: 12px; left: 16px; right: 70px; z-index: 2; pointer-events: none; display: flex; flex-direction: column; align-items: flex-start; gap: 6px; }
  .overlay > :global(*) { pointer-events: auto; }
  .info { font-size: 12.5px; padding: 6px 12px; border-radius: 999px; display: flex; gap: 6px; align-items: center; }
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
</style>

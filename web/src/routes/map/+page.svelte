<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { page } from '$app/state';
  import 'maplibre-gl/dist/maplibre-gl.css';
  import type { Marker } from 'maplibre-gl';
  import { api, ApiError, mapApi, tileUrl, thumbUrl, type MapConfig, type MapPoint, type MapBounds, type TimelineAsset } from '$lib/api';
  import { gcjToWgs, wgsToGcj } from '$lib/geo';
  import { filter, filterQuery } from '$lib/filter.svelte';
  import { openViewer, viewer } from '$lib/viewer-state.svelte';
  import { live } from '$lib/live.svelte';
  import { ui, toast } from '$lib/ui.svelte';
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
  let stopped = false;
  // Large libraries get viewport clusters. Small libraries cluster locally in MapLibre.
  let pts: MapPoint[] | null = [];
  const positions = new Map<number, [number, number]>();
  const atLocation = new Map<number, number[]>();
  let pointRequest: AbortController | undefined;
  let viewportRequest: AbortController | undefined;
  let panelGeneration = 0;
  let pointError = $state('');
  let ptsReady = false;

  // ---- base map: tiles come through the server (its cache, its proxy setting) ----
  let cfg = $state<MapConfig | null>(null);
  let tileVer = 0;
  let configGeneration = 0;
  let resyncing = false;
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
      const generation = configGeneration;
      checking = true;
      mapApi
        .test()
        .then((t) => {
          if (stopped || generation !== configGeneration) return;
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
      tiles: [`${location.origin}${tileUrl}?s=${encodeURIComponent(cfg.source)}&v=${encodeURIComponent(cfg.tile_version ?? tileVer)}`],
      tileSize: 256,
      maxzoom: cfg.max_zoom ?? 19,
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
  /** The settings sheet saved something: new source, proxy or cleared cache. */
  async function reloadBase(byUser: boolean, onlyIfChanged = false) {
    if (byUser) autoRetried = false;
    const current = ++configGeneration;
    const next = await mapApi.config(true).catch(() => null);
    if (stopped || current !== configGeneration || !next) return;
    if (onlyIfChanged && next.tile_version === cfg?.tile_version && next.source === cfg?.source) return;
    const switched = coord !== next.coord;
    cfg = next;
    tileVer++;
    if (switched) {
      clearMarkers();
      const center = map.getCenter().wrap();
      const convert = coord === 'gcj02' ? wgsToGcj : gcjToWgs;
      const [lat, lon] = convert(center.lat, center.lng);
      map.jumpTo({ center: [lon, lat] });
      if (pin && place) pin.setLngLat(placePosition(place));
    }
    applyBase();
  }
  async function syncSource() {
    if (stopped || !mapReady || resyncing || settingsOpen || retrying) return;
    resyncing = true;
    try {
      await reloadBase(false, true);
    } finally {
      resyncing = false;
    }
  }
  const settingsChanged = () => reloadBase(true);
  async function retryTiles() {
    retrying = true;
    await reloadBase(true);
    retrying = false;
  }

  // GCJ-02 sources (AMap and the like) need the shifted coordinates; the server converts them.
  const filters = $derived(filterQuery({ ...filter.f, dir: undefined }));
  const query = $derived(coord === 'gcj02' ? `coord=gcj02&${filters}` : filters);

  let activeQuery = '';
  let activeFilters = '';
  async function loadPoints(q: string) {
    pointRequest?.abort();
    viewportRequest?.abort();
    const request = new AbortController();
    pointRequest = request;
    loadingPts = true;
    ptsReady = false;
    pointError = '';
    if (activeQuery !== q) clearMarkers();
    if (activeFilters !== filters && panel) closePanel();
    activeFilters = filters;
    activeQuery = q;
    try {
      const result = await api.mapOverview(q, request.signal);
      if (request.signal.aborted) return;
      // Older servers returned the entire array, without a summary.
      pts = Array.isArray(result) ? result : result.points;
      count = Array.isArray(result) ? result.length : result.count;
      bounds = Array.isArray(result) || !result.bounds ? null : new maplibregl.LngLatBounds(result.bounds);
      positions.clear();
      atLocation.clear();
      // Cluster IDs are local to a single source. Replace it as a unit when the
      // library or filters change, including the matching click handlers.
      if (map.getLayer('hit')) map.removeLayer('hit');
      if (map.getSource('assets')) map.removeSource('assets');
      clearMarkers();
      if (pts?.length) {
        if (!bounds) bounds = new maplibregl.LngLatBounds();
        // Co-located photos must stay together even above clusterMaxZoom.
        const locations = new Map<string, number[]>();
        for (const [id, lat, lon] of pts) {
          const coordinates: [number, number] = [lon, lat];
          positions.set(id, coordinates);
          if (Array.isArray(result)) bounds.extend(coordinates);
          const key = `${lon},${lat}`;
          const ids = locations.get(key);
          if (ids) ids.push(id);
          else locations.set(key, [id]);
        }
        const features = [...locations.values()].map((ids) => {
          const id = ids[ids.length - 1];
          atLocation.set(id, ids);
          return { type: 'Feature', properties: { id, photos: ids.length }, geometry: { type: 'Point', coordinates: positions.get(id) } };
        });
        map.addSource('assets', {
          type: 'geojson', data: { type: 'FeatureCollection', features }, cluster: true,
          clusterRadius: 70, clusterMaxZoom: 17,
          clusterProperties: { cover: ['max', ['get', 'id']], photos: ['+', ['get', 'photos']] }
        });
        map.addLayer({ id: 'hit', type: 'circle', source: 'assets', paint: { 'circle-radius': 0, 'circle-opacity': 0 } });
      }
      if (bounds && !fitted && !place) {
        fitted = true;
        fitAll(false);
      }
      if (wanted) showAround();
      else if (panel && !panel.loading) showIds(items.map((a) => a.id), undefined, 0, true);
      if (pin && place) pin.setLngLat(positions.get(place.focus ?? -1) ?? placePosition(place));
      ptsReady = true;
      updateMarkers();
    } catch (e) {
      if (!request.signal.aborted) pointError = String(e);
    } finally {
      if (!request.signal.aborted) loadingPts = false;
    }
  }
  function fitAll(anim = true) {
    if (!bounds || !el.clientWidth || !el.clientHeight) return;
    // Refresh MapLibre's viewport before computing the camera after a layout
    // change. fitBounds adds its margin to any persistent panel insets.
    map.resize();
    const { left, right, top, bottom } = map.getPadding();
    const width = el.clientWidth - left - right;
    const height = el.clientHeight - top - bottom;
    const padding = Math.max(0, Math.floor(Math.min(ui.compact ? 40 : 80, width / 4, height / 4)));
    map.fitBounds(bounds, { padding, maxZoom: 12, duration: anim ? 600 : 0 });
  }

  type PhotoMarker = { key: string; cover: number; count: number; position: [number, number]; cluster?: number | string };
  const markers = new Map<string, Marker>();
  function clearMarkers() {
    markers.forEach((m) => m.remove());
    markers.clear();
  }
  function viewport(): MapBounds {
    const b = map.getBounds();
    return [b.getWest(), b.getSouth(), b.getEast(), b.getNorth()];
  }
  async function loadViewport() {
    viewportRequest?.abort();
    const request = new AbortController();
    viewportRequest = request;
    try {
      const cells = await api.mapClusters(activeQuery, viewport(), Math.max(0, Math.floor(map.getZoom())), request.signal);
      if (request.signal.aborted) return;
      pointError = '';
      renderMarkers(cells.map(({ cell, cover, count, lon, lat }) => ({
        key: count === 1 ? `p${cover}` : `g${cell}`, cover, count, position: [lon, lat], cluster: count > 1 ? cell : undefined
      })));
    } catch (e) {
      if (!request.signal.aborted) pointError = String(e);
    }
  }
  function updateMarkers() {
    if (stopped || !ptsReady) return;
    if (pts === null) return void loadViewport();
    if (!map.getSource('assets') || !map.isSourceLoaded('assets')) return;
    const visible = new Map<string, PhotoMarker>();
    for (const f of map.querySourceFeatures('assets')) {
      const p = f.properties;
      const key = p.cluster ? `c${p.cluster_id}` : `p${p.id}`;
      if (visible.has(key)) continue;
      // Tile geometry is quantized. Pin single photos to their exact source
      // coordinates so the anchor stays fixed as individual tiles are replaced.
      const position = p.cluster ? f.geometry.coordinates : positions.get(p.id);
      if (position) visible.set(key, { key, position, cover: p.cluster ? p.cover : p.id, count: p.photos, cluster: p.cluster_id });
    }
    renderMarkers(visible.values());
  }
  function renderMarkers(photos: Iterable<PhotoMarker>) {
    const seen = new Set<string>();
    for (const { key, position, cover, count: n, cluster } of photos) {
      seen.add(key);
      const existing = markers.get(key);
      if (existing) {
        existing.setLngLat(position);
        continue;
      }
      const node = document.createElement('button');
      node.className = 'pmark' + (n > 1 ? ' multi' : '');
      node.setAttribute('aria-label', `查看此处的 ${n} 项素材`);
      const image = new Image();
      image.alt = '';
      image.loading = 'lazy';
      image.src = thumbUrl(cover);
      node.append(image);
      if (n > 1) {
        const badge = document.createElement('span');
        badge.textContent = n >= 10000 ? `${Math.floor(n / 1000) / 10}万` : String(n);
        node.append(badge);
      }
      node.onclick = (e) => {
        e.stopPropagation();
        if (cluster === undefined) showIds(atLocation.get(cover) ?? [cover]);
        else if (typeof cluster === 'string') showIds(api.mapIds(activeQuery, cluster), undefined, n);
        else {
          const leaves = map.getSource('assets').getClusterLeaves(cluster, n, 0);
          showIds(leaves.then((list: any[]) => list.flatMap((item) => atLocation.get(item.properties.id) ?? [])), undefined, n);
        }
      };
      const m = new maplibregl.Marker({ element: node, subpixelPositioning: true }).setLngLat(position).addTo(map);
      markers.set(key, m);
    }
    for (const [key, m] of markers) {
      if (!seen.has(key)) {
        m.remove();
        markers.delete(key);
      }
    }
  }

  function idsInView() {
    if (pts === null) return api.mapIds(activeQuery, viewport());
    const [west, south, east, north] = viewport();
    const width = east < west ? east - west + 360 : east - west;
    return pts.filter(([, lat, lon]) => {
      const offset = ((lon - west) % 360 + 360) % 360;
      return south <= lat && lat <= north && offset <= width;
    }).map((p) => p[0]);
  }
  // Photos in the current view, as a timeline.
  const showVisible = () => showIds(idsInView());

  async function showIds(source: number[] | Promise<number[]>, focus?: number, total = 0, refresh = false) {
    const generation = ++panelGeneration;
    if (!refresh) {
      panel = { total: Array.isArray(source) ? source.length : total, loading: true };
      items = [];
      sheetFull = false;
      selection.clear();
    }
    try {
      const ids = await source;
      if (generation !== panelGeneration) return;
      if (focus !== undefined && !ids.includes(focus)) ids.unshift(focus);
      const list: TimelineAsset[] = [];
      for (let start = 0; start < ids.length; start += 20000) {
        list.push(...await api.brief(ids.slice(start, start + 20000), activeFilters));
        if (generation !== panelGeneration) return;
      }
      list.sort((x, y) => (y.taken ?? '').localeCompare(x.taken ?? '') || y.id - x.id);
      items = list;
      if (refresh) selection.retain(list.map((a) => a.id));
      panel = { total: list.length, loading: false };
    } catch (e) {
      if (generation === panelGeneration) {
        closePanel();
        toast(String(e), 'error');
      }
      return;
    }
    if (focus !== undefined) {
      await tick();
      if (generation === panelGeneration) gallery?.reveal({ id: focus });
    }
  }
  function closePanel() {
    panelGeneration++;
    panel = null;
    items = [];
    selection.clear();
    pin?.remove();
    pin = null;
    if (map) {
      const center = map.unproject([el.clientWidth / 2, el.clientHeight / 2]);
      map.jumpTo({ center, padding: { top: 0, bottom: 0, left: 0, right: 0 } });
    }
  }

  // ---- "show this place" from a photo's details: /map?lat=..&lon=..&focus=<asset id> ----
  // Derived from the query text, not from page.url: closing the viewer goes back in history, which hands
  // out a new URL object for the same address. That must not count as a new place and move the map.
  const search = $derived(page.url.search);
  const place = $derived.by(() => {
    const sp = new URLSearchParams(search);
    const lat = Number(sp.get('lat'));
    const lon = Number(sp.get('lon'));
    if (!sp.get('lat') || !sp.get('lon') || !isFinite(lat) || !isFinite(lon) || Math.abs(lat) > 90 || Math.abs(lon) > 180) return null;
    return { lat, lon, focus: Number(sp.get('focus')) || undefined };
  });
  let wanted: { lat: number; lon: number; focus?: number } | null = null;
  let pin: Marker | null = null;
  function placePosition(p: { lat: number; lon: number }): [number, number] {
    const [lat, lon] = coord === 'gcj02' ? wgsToGcj(p.lat, p.lon) : [p.lat, p.lon];
    return [lon, lat];
  }
  /** Room the side panel (desktop) or bottom sheet (phone) takes, so the place is centred in what stays visible. */
  function panelPadding() {
    return ui.compact ? { bottom: Math.round(el.clientHeight * 0.46) } : { right: Math.min(460, el.clientWidth * 0.45) + 12 };
  }
  $effect(() => {
    const p = place;
    viewer.sameTarget; // asked for the same place again
    if (!p || !mapReady) return;
    untrack(() => {
      wanted = p;
      fitted = true;
      if (!cameraRestored) goToPlace(placePosition(p));
      if (ptsReady) showAround();
    });
  });
  /** Never zooms out: someone looking closer than street level stays there. */
  function goToPlace(center: [number, number]) {
    map.jumpTo({ center, zoom: Math.max(14, map.getZoom()), padding: panelPadding() });
  }
  /** Open the panel with the photos around the wanted place, and mark the photo we came from. */
  function showAround() {
    const w = wanted;
    if (!w) return;
    wanted = null;
    // The photo's own point is already in the map's coordinates (they differ from GPS on GCJ-02 maps).
    const c = positions.get(w.focus ?? -1) ?? placePosition(w);
    if (!cameraRestored) goToPlace(c);
    cameraRestored = false;
    pin?.remove();
    const dot = document.createElement('div');
    dot.className = 'here';
    pin = new maplibregl.Marker({ element: dot, subpixelPositioning: true }).setLngLat(c).addTo(map);
    showIds(idsInView(), w.focus);
  }

  // ---- coming back to the map (Back from another page, reload) shows it as it was left ----
  type Camera = { lat: number; lon: number; zoom: number };
  let restored: Camera | null = null;
  let cameraRestored = false;
  /** Stored as GPS coordinates: the map source, and with it the coordinate system, may change in between. */
  function cameraOptions(c: Camera) {
    return { center: placePosition(c), zoom: c.zoom };
  }
  export const snapshot = {
    capture(): Camera | null {
      if (!map) return restored;
      // The middle of the whole map, not of the part the photo panel leaves free.
      const center = map.unproject([el.clientWidth / 2, el.clientHeight / 2]).wrap();
      const [lat, lon] = coord === 'gcj02' ? gcjToWgs(center.lat, center.lng) : [center.lat, center.lng];
      return { lat, lon, zoom: map.getZoom() };
    },
    restore(camera: Camera | null) {
      if (!camera) return;
      restored = camera;
      fitted = true;
      // Only while the jump to this address's place is still to come.
      cameraRestored = !!place && (!mapReady || !!wanted);
      map?.jumpTo({ ...cameraOptions(camera), padding: { top: 0, bottom: 0, left: 0, right: 0 } });
    }
  };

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
      const [gl, config] = await Promise.all([import('maplibre-gl'), mapApi.config(true).catch((e) => {
        if (e instanceof ApiError && (e.status === 404 || e.status === 405)) return null;
        throw e;
      })]);
      if (stopped) return;
      maplibregl = gl.default;
      cfg = config;
      const p = untrack(() => place);
      map = new maplibregl.Map({
        container: el,
        style: { version: 8, sources: { base: baseSource() }, layers: [{ id: 'base', type: 'raster', source: 'base' }] },
        ...(restored ? cameraOptions(restored) : { center: p ? placePosition(p) : [110, 30], zoom: p ? 14 : 2 }),
        attributionControl: { compact: true },
        dragRotate: false,
        pitchWithRotate: false
      });
      map.touchZoomRotate.disableRotation();
      // Photo markers do not depend on the base map: do not wait for its tiles (they may never arrive).
      map.once('style.load', () => (mapReady = true));
      map.on('load', () => (mapReady = true));
      map.on('movestart', () => viewportRequest?.abort());
      map.on('moveend', updateMarkers);
      map.on('sourcedata', (e: any) => {
        if (e.sourceId === 'assets' && e.isSourceLoaded) updateMarkers();
        if (e.sourceId === 'base' && e.tile?.state === 'loaded') errStreak = 0;
      });
      // Tiles that fail to load: after a few in a row the page says why and offers the map settings.
      map.on('error', (e: any) => {
        if (e?.sourceId !== 'base') return;
        if (e.error?.status === 409) syncSource();
        else errStreak++;
      });
      window.addEventListener('focus', syncSource);
    })().catch((e) => {
      loadingPts = false;
      pointError = String(e);
    });
    return () => {
      stopped = true;
      panelGeneration++;
      pointRequest?.abort();
      viewportRequest?.abort();
      window.removeEventListener('focus', syncSource);
      clearMarkers();
      pin?.remove();
      map?.remove();
    };
  });

  $effect(() => {
    const q = query;
    live.tick; // new GPS points arrive while a scan is reading EXIF
    if (mapReady) untrack(() => loadPoints(q));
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
      {#if loadingPts}<LoaderCircle size={14} class="spin" /> 正在加载…
      {:else if pointError}<span class="bad">{pointError}</span><button class="link" onclick={() => mapReady ? loadPoints(query) : location.reload()}>重试</button>
      {:else}{count.toLocaleString()} 项有位置信息{/if}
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
    <button class="glass wide" onclick={showVisible} disabled={!mapReady || loadingPts || !!pointError}>看这片区域的照片</button>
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

<SelectionBar {selection} all={items.map((a) => a.id)} />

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
    background: #333; box-shadow: 0 4px 14px rgba(0,0,0,.45); cursor: pointer; position: absolute; top: 0; left: 0; transition: none; }
  :global(.pmark img) { width: 100%; height: 100%; object-fit: cover; border-radius: 9px; display: block; }
  :global(.pmark.multi) { width: 58px; height: 58px; }
  :global(.pmark.multi::after) { content: ''; position: absolute; inset: 4px -5px -5px 4px; border-radius: 12px; background: rgba(255,255,255,.55); z-index: -1; }
  :global(.pmark span) { position: absolute; top: -9px; right: -9px; background: var(--accent); color: var(--accent-text); font-size: 11px;
    min-width: 20px; height: 20px; padding: 0 6px; border-radius: 999px; font-weight: 700; display: grid; place-items: center; box-shadow: 0 2px 6px rgba(0,0,0,.3); }
  :global(.pmark:hover) { z-index: 5; box-shadow: 0 0 0 3px var(--accent), 0 4px 14px rgba(0,0,0,.45); }
  /* Where the photo we came from was taken. */
  :global(.here) { width: 18px; height: 18px; border-radius: 50%; background: var(--accent); border: 3px solid #fff; box-shadow: 0 2px 8px rgba(0,0,0,.5);
    pointer-events: none; z-index: 6; }
  :global(.here::after) { content: ''; position: absolute; inset: -3px; border-radius: 50%; border: 2px solid var(--accent); animation: here 1.6s ease-out infinite; }
  @keyframes -global-here { from { transform: scale(1); opacity: .9; } to { transform: scale(3.2); opacity: 0; } }
</style>

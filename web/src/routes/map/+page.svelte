<script lang="ts">
  import { onMount } from 'svelte';
  import 'maplibre-gl/dist/maplibre-gl.css';
  import { api, thumbUrl, type TimelineAsset } from '$lib/api';
  import { justify } from '$lib/justify';
  import Tile from '$lib/Tile.svelte';
  import FilterBar from '$lib/FilterBar.svelte';
  import { filter, filterQuery } from '$lib/filter.svelte';
  import { openViewer } from '$lib/viewer-state.svelte';
  import { live } from '$lib/live.svelte';

  let el: HTMLDivElement;
  let count = $state(0);
  let loadingPts = $state(true);
  let panel = $state<{ items: TimelineAsset[]; total: number } | null>(null);
  let panelLoading = $state(false);
  let panelWidth = $state(420);

  let map: any;
  let maplibregl: any;
  let mapReady = $state(false);
  let fitted = false;

  const query = $derived(filterQuery({ ...filter.f, dir: undefined }));

  // Points as GeoJSON; clusters carry the newest asset id as their cover photo.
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
    if (!fitted && pts.length) {
      fitted = true;
      const b = new maplibregl.LngLatBounds();
      pts.forEach(([, lat, lon]) => b.extend([lon, lat]));
      map.fitBounds(b, { padding: 60, maxZoom: 12, duration: 0 });
    }
    loadingPts = false;
    setTimeout(updateMarkers, 50);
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
    const src = map.getSource('assets');
    panelLoading = true;
    panel = { items: [], total: n };
    const leaves = await src.getClusterLeaves(clusterId, Infinity, 0);
    await showIds(leaves.map((l: any) => l.properties.id));
  }

  async function showIds(ids: number[]) {
    panelLoading = true;
    panel = { items: panel?.items ?? [], total: ids.length };
    limit = 300;
    try {
      const items = await api.brief(ids);
      panel = { items, total: ids.length };
    } finally {
      panelLoading = false;
    }
  }

  function byDay(items: TimelineAsset[]) {
    const days: { day: string; items: TimelineAsset[] }[] = [];
    for (const a of items) {
      const d = a.taken?.slice(0, 10) ?? '未知日期';
      if (days.at(-1)?.day !== d) days.push({ day: d, items: [] });
      days.at(-1)!.items.push(a);
    }
    return days;
  }
  function dayTitle(d: string) {
    const dt = new Date(d + 'T00:00:00');
    if (isNaN(+dt)) return d;
    return dt.toLocaleDateString('zh-CN', { year: 'numeric', month: 'long', day: 'numeric', weekday: 'short' });
  }
  const span = $derived.by(() => {
    const t = (panel?.items ?? []).map((a) => a.taken).filter(Boolean) as string[];
    if (!t.length) return '';
    const a = t[t.length - 1].slice(0, 10);
    const b = t[0].slice(0, 10);
    return a === b ? a : `${a} ~ ${b}`;
  });
  const panelIds = $derived((panel?.items ?? []).map((a) => a.id));
  // Render big clusters a few hundred photos at a time as the panel scrolls.
  let limit = $state(300);
  const shown = $derived((panel?.items ?? []).slice(0, limit));
  function sentinel(node: HTMLElement) {
    const io = new IntersectionObserver((es) => es.some((e) => e.isIntersecting) && (limit += 300), { rootMargin: '600px' });
    io.observe(node);
    return { destroy: () => io.disconnect() };
  }

  onMount(() => {
    (async () => {
      maplibregl = (await import('maplibre-gl')).default;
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
        center: [110, 30],
        zoom: 2
      });
      map.on('load', () => (mapReady = true));
      map.on('moveend', updateMarkers);
      map.on('sourcedata', (e: any) => e.sourceId === 'assets' && e.isSourceLoaded && updateMarkers());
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
</script>

<div class="wrap">
  <div class="map" bind:this={el}></div>
  <div class="top">
    <FilterBar />
    <div class="bar muted">{loadingPts ? '正在加载…' : `${count.toLocaleString()} 项有位置信息。点击照片查看这个地点的时间线。`}</div>
  </div>
  {#if panel}
    <aside class="side" bind:clientWidth={panelWidth}>
      <header>
        <div>
          <b>{panel.total.toLocaleString()} 项</b>
          <div class="muted small">{span}</div>
        </div>
        <button onclick={() => (panel = null)}>✕</button>
      </header>
      <div class="scroll">
        {#if panelLoading && !panel.items.length}<p class="muted">正在加载…</p>{/if}
        {#each byDay(shown) as d (d.day)}
          <h3>{dayTitle(d.day)} <span class="muted">{d.items.length}</span></h3>
          {#each justify(d.items, panelWidth - 32, 110) as row}
            <div class="row">
              {#each row as t (t.a.id)}
                <Tile tile={t} onopen={(id) => openViewer(id, panelIds)} />
              {/each}
            </div>
          {/each}
        {/each}
        {#if shown.length < panel.items.length}<div use:sentinel class="muted small">…</div>{/if}
      </div>
    </aside>
  {/if}
</div>

<style>
  .wrap { position: relative; height: 100vh; overflow: hidden; }
  .map { position: absolute; inset: 0; z-index: 0; isolation: isolate; }
  .top { position: absolute; top: 0; left: 0; right: 0; padding: 0 12px; z-index: 2; pointer-events: none;
    background: linear-gradient(rgba(17,20,24,.85), rgba(17,20,24,0)); }
  .top > :global(*) { pointer-events: auto; }
  .bar { display: inline-block; font-size: 12px; padding: 2px 0 8px; }
  .side { position: absolute; top: 0; right: 0; bottom: 0; width: min(440px, 92vw); z-index: 3; display: flex; flex-direction: column;
    background: var(--bg); border-left: 1px solid var(--line); }
  .side header { display: flex; justify-content: space-between; align-items: flex-start; padding: 12px 16px; border-bottom: 1px solid var(--line); }
  .scroll { overflow: auto; padding: 0 16px 24px; }
  h3 { font-size: 13px; font-weight: 500; color: var(--muted); margin: 14px 0 6px; }
  .row { display: flex; gap: 4px; margin-bottom: 4px; }
  .small { font-size: 12px; }
  :global(.pmark) { width: 46px; height: 46px; padding: 0; border-radius: 8px; border: 2px solid #fff; overflow: visible;
    background: #333; box-shadow: 0 2px 8px rgba(0,0,0,.5); cursor: pointer; position: relative; }
  :global(.pmark img) { width: 100%; height: 100%; object-fit: cover; border-radius: 6px; display: block; }
  :global(.pmark.multi) { width: 56px; height: 56px; }
  :global(.pmark span) { position: absolute; top: -8px; right: -8px; background: var(--accent); color: #fff; font-size: 11px;
    min-width: 18px; padding: 1px 5px; border-radius: 999px; font-weight: 600; }
  :global(.pmark:hover) { transform: scale(1.08); z-index: 5; }
</style>

<script lang="ts" module>
  // The zoom someone chose stays for the next photos, until the page is reloaded.
  let zoom = 13;
</script>

<script lang="ts">
  // Small map in the photo details: where this picture was taken, at a glance.
  // One map is kept while the panel is open; stepping through photos only moves it.
  import { onMount, untrack } from 'svelte';
  import 'maplibre-gl/dist/maplibre-gl.css';
  import type { Map as GlMap, Marker } from 'maplibre-gl';
  import { mapApi, type MapConfig } from './api';
  import { baseSource, invertInDark } from './basemap';
  import { wgsToGcj } from './geo';
  import { ui } from './ui.svelte';
  import Plus from '@lucide/svelte/icons/plus';
  import Minus from '@lucide/svelte/icons/minus';
  import Expand from '@lucide/svelte/icons/expand';

  let { place, onopen }: { place: { lat: number; lon: number } | null; onopen: () => void } = $props();

  let el: HTMLDivElement;
  let map: GlMap | undefined;
  let pin: Marker | undefined;
  let cfg = $state<MapConfig | null>(null);
  let starting = false;
  let gone = false;
  /** The browser cannot draw maps (no WebGL): the coordinates above have to do. */
  let broken = $state(false);
  let failed = $state(0);
  let version = 0;
  let resyncing = false;
  const invert = $derived(ui.dark && invertInDark(cfg));

  function center(p: { lat: number; lon: number }): [number, number] {
    const [lat, lon] = cfg?.coord === 'gcj02' ? wgsToGcj(p.lat, p.lon) : [p.lat, p.lon];
    return [lon, lat];
  }

  $effect(() => {
    if (!place) return;
    untrack(() => (map ? show() : start()));
  });

  function show() {
    if (!map || !place) return;
    const c = center(place);
    pin!.setLngLat(c);
    map.jumpTo({ center: c, zoom });
  }

  async function start() {
    if (starting) return;
    starting = true;
    try {
      const [{ default: gl }, config] = await Promise.all([import('maplibre-gl'), mapApi.config(true).catch(() => null)]);
      if (gone) return;
      cfg = config;
      const c = place ? center(place) : ([0, 0] as [number, number]);
      map = new gl.Map({
        container: el,
        style: { version: 8, sources: { base: baseSource(cfg) }, layers: [{ id: 'base', type: 'raster', source: 'base' }] },
        center: c,
        zoom,
        attributionControl: { compact: true },
        dragRotate: false,
        pitchWithRotate: false,
        // The arrow keys belong to the viewer.
        keyboard: false,
        // The wheel and a single finger keep scrolling the panel.
        cooperativeGestures: true,
        locale: {
          'CooperativeGesturesHandler.WindowsHelpText': '按住 Ctrl 再滚动滚轮，可以缩放地图',
          'CooperativeGesturesHandler.MacHelpText': '按住 ⌘ 再滚动，可以缩放地图',
          'CooperativeGesturesHandler.MobileHelpText': '用两根手指移动地图'
        }
      });
      map.touchZoomRotate.disableRotation();
      const dot = document.createElement('div');
      dot.className = 'minipin';
      pin = new gl.Marker({ element: dot }).setLngLat(c).addTo(map);
      // Only zooming by hand counts, not the moves from photo to photo.
      map.on('zoomend', (e) => e.originalEvent && (zoom = map!.getZoom()));
      map.on('sourcedata', (e: any) => e.sourceId === 'base' && e.tile?.state === 'loaded' && (failed = 0));
      map.on('error', (e: any) => {
        if (e?.sourceId !== 'base') return;
        // The map settings were changed in another window.
        if (e.error?.status === 409) resync();
        else failed++;
      });
    } catch {
      broken = true;
    }
  }
  async function resync() {
    if (resyncing) return;
    resyncing = true;
    const next = await mapApi.config(true).catch(() => null);
    if (!gone && map && next) {
      cfg = next;
      map.setStyle({ version: 8, sources: { base: baseSource(cfg, ++version) }, layers: [{ id: 'base', type: 'raster', source: 'base' }] });
      show();
    }
    resyncing = false;
  }
  function zoomBy(d: number) {
    if (!map) return;
    zoom = Math.min(map.getMaxZoom(), Math.max(1, Math.round(zoom) + d));
    // Around the photo's place again, also after the map was dragged away.
    if (place) map.easeTo({ center: center(place), zoom, duration: 200 });
  }

  onMount(() => () => {
    gone = true;
    map?.remove();
  });
</script>

<!-- Hidden without display: none, so the map keeps its size between photos. -->
<div class="mini" class:off={!place || broken}>
  <div class="map" class:dark={invert} bind:this={el}></div>
  {#if failed >= 4}
    <div class="fail" role="status">地图图片加载不出来，可以在<a href="/settings">设置</a>里换地图源或代理</div>
  {/if}
  <div class="zoom">
    <button onclick={() => zoomBy(1)} title="放大" aria-label="放大地图"><Plus size={15} /></button>
    <button onclick={() => zoomBy(-1)} title="缩小" aria-label="缩小地图"><Minus size={15} /></button>
  </div>
  <button class="open" onclick={onopen} title="在大地图上看这一带的照片"><Expand size={13} />看附近的照片</button>
</div>

<style>
  .mini { position: relative; height: 220px; margin-top: 14px; border-radius: 14px; overflow: hidden; border: 1px solid var(--line); background: var(--bg-2); isolation: isolate; }
  .mini.off { position: absolute; visibility: hidden; pointer-events: none; left: 20px; right: 20px; top: 0; margin: 0; }
  .map { position: absolute; inset: 0; }
  .map.dark :global(.maplibregl-canvas) { filter: invert(1) hue-rotate(180deg) brightness(.92) contrast(.88) saturate(.6); }
  .map :global(.maplibregl-cooperative-gesture-screen) { font-size: 13px; padding: 12px; }
  .zoom { position: absolute; right: 8px; top: 8px; display: flex; flex-direction: column; border-radius: 9px; overflow: hidden; box-shadow: 0 1px 5px rgba(0,0,0,.3); }
  .zoom button { width: 30px; height: 30px; padding: 0; border: 0; border-radius: 0; background: var(--panel); color: var(--text); }
  .zoom button + button { border-top: 1px solid var(--line); }
  .open { position: absolute; left: 8px; bottom: 8px; height: 30px; padding: 0 11px; gap: 5px; font-size: 12.5px; border: 0; border-radius: 999px;
    background: var(--panel); color: var(--text); box-shadow: 0 1px 5px rgba(0,0,0,.3); }
  .zoom button:hover, .open:hover { background: var(--panel-2); }
  .fail { position: absolute; left: 8px; right: 46px; top: 8px; padding: 7px 10px; border-radius: 9px; font-size: 12px; line-height: 1.5; background: var(--panel); color: var(--muted); }
  .fail a { color: var(--accent); }
  :global(.compact) .zoom button, :global(.compact) .open { min-width: 38px; height: 38px; }
  .map :global(.minipin) { width: 18px; height: 18px; border-radius: 50%; background: var(--accent); border: 3px solid #fff; box-shadow: 0 1px 6px rgba(0,0,0,.55); pointer-events: none; }
</style>

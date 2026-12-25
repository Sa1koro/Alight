<script lang="ts">
  // Map for choosing one position: click to put the pin, drag it, search a place name, or paste coordinates.
  import { onMount } from 'svelte';
  import 'maplibre-gl/dist/maplibre-gl.css';
  import type { Map as GlMap, Marker } from 'maplibre-gl';
  import { mapApi, org, type MapConfig, type PlaceHit } from './api';
  import { baseSource, invertInDark } from './basemap';
  import { gcjToWgs, wgsToGcj } from './geo';
  import { ui } from './ui.svelte';
  import Search from '@lucide/svelte/icons/search';

  type Pos = { lat: number; lon: number };
  let { value = $bindable(null), hint = null }: { value: Pos | null; /** Where to open the map while nothing is chosen. */ hint?: Pos | null } = $props();

  let el: HTMLDivElement;
  let map = $state.raw<GlMap>();
  let pin: Marker | undefined;
  let cfg = $state<MapConfig | null>(null);
  let broken = $state(false);
  const invert = $derived(ui.dark && invertInDark(cfg));

  function toMap(p: Pos): [number, number] {
    const [lat, lon] = cfg?.coord === 'gcj02' ? wgsToGcj(p.lat, p.lon) : [p.lat, p.lon];
    return [lon, lat];
  }
  function fromMap(at: { lat: number; lng: number }): Pos {
    const lng = ((((at.lng + 180) % 360) + 360) % 360) - 180;
    const [lat, lon] = cfg?.coord === 'gcj02' ? gcjToWgs(at.lat, lng) : [at.lat, lng];
    return { lat: +lat.toFixed(6), lon: +lon.toFixed(6) };
  }

  $effect(() => {
    if (!map || !pin) return;
    if (value) pin.setLngLat(toMap(value)).addTo(map);
    else pin.remove();
  });
  // A suggestion that arrives late still helps, unless the user is already somewhere.
  let touched = false;
  $effect(() => {
    if (map && hint && !value && !touched) map.jumpTo({ center: toMap(hint), zoom: 12 });
  });

  /** Set the position and bring it into view. */
  export function go(p: Pos, zoom = 14) {
    value = p;
    map?.jumpTo({ center: toMap(p), zoom: Math.max(zoom, Math.min(map.getZoom(), 17)) });
  }

  onMount(() => {
    let gone = false;
    (async () => {
      try {
        const [{ default: gl }, config] = await Promise.all([import('maplibre-gl'), mapApi.config(true).catch(() => null)]);
        if (gone) return;
        cfg = config;
        const from = value ?? hint;
        const m = new gl.Map({
          container: el,
          style: { version: 8, sources: { base: baseSource(cfg) }, layers: [{ id: 'base', type: 'raster', source: 'base' }] },
          center: from ? toMap(from) : [105, 33],
          zoom: from ? 13 : 2.5,
          attributionControl: { compact: true },
          dragRotate: false,
          pitchWithRotate: false
        });
        m.touchZoomRotate.disableRotation();
        const dot = document.createElement('div');
        dot.className = 'pickpin';
        pin = new gl.Marker({ element: dot, draggable: true });
        pin.on('dragend', () => (value = fromMap(pin!.getLngLat())));
        m.on('click', (e) => (value = fromMap(e.lngLat)));
        m.on('movestart', (e) => e.originalEvent && (touched = true));
        map = m;
      } catch {
        // No WebGL: names and coordinates can still be typed.
        broken = true;
      }
    })();
    return () => {
      gone = true;
      map?.remove();
    };
  });

  // ---- search ----
  let text = $state('');
  let hits = $state<PlaceHit[]>([]);
  let none = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let gen = 0;
  /** "31.23, 121.47", also with a Chinese comma or just a space. */
  function coords(s: string): Pos | null {
    const m = s.trim().match(/^(-?\d{1,3}(?:\.\d+)?)\s*[,，\s]\s*(-?\d{1,3}(?:\.\d+)?)$/);
    if (!m) return null;
    const [lat, lon] = [Number(m[1]), Number(m[2])];
    return Math.abs(lat) <= 90 && Math.abs(lon) <= 180 ? { lat, lon } : null;
  }
  function typed() {
    clearTimeout(timer);
    const my = ++gen;
    none = false;
    const q = text.trim();
    if (!q || coords(q)) return void (hits = []);
    timer = setTimeout(async () => {
      const found = await org.searchPlaces(q).catch(() => []);
      if (my !== gen) return;
      hits = found;
      none = !found.length;
    }, 250);
  }
  function choose(h: PlaceHit) {
    gen++;
    hits = [];
    text = h.path.split('/').at(-1)!;
    const p = { lat: +h.latitude.toFixed(6), lon: +h.longitude.toFixed(6) };
    touched = true;
    if (h.level >= 2 || broken) go(p, h.level === 3 ? 13 : 11);
    else map?.jumpTo({ center: toMap(p), zoom: h.level ? 6 : 4 });
  }
  function key(e: KeyboardEvent) {
    if (e.key === 'Escape' && hits.length) {
      e.stopPropagation();
      hits = [];
    }
    if (e.key !== 'Enter') return;
    e.preventDefault();
    const p = coords(text);
    if (p) go(p);
    else if (hits.length) choose(hits[0]);
  }
</script>

<div class="picker">
  <label class="find">
    <Search size={16} />
    <input bind:value={text} oninput={typed} onkeydown={key} placeholder="搜索地名，或粘贴坐标后回车" autocomplete="off" enterkeyhint="search" />
  </label>
  {#if hits.length}
    <ul class="hits">
      {#each hits as h (h.path)}
        <li><button onclick={() => choose(h)}>{h.path.split('/').at(-1)}<span class="muted small">{h.path.split('/').slice(0, -1).reverse().join('，')}</span></button></li>
      {/each}
    </ul>
  {:else if none}
    <p class="muted small none">没有找到这个地名，换个写法，或者直接在地图上点一下</p>
  {/if}
  <div class="map" class:dark={invert} class:off={broken} bind:this={el}></div>
</div>

<style>
  .picker { position: relative; display: flex; flex-direction: column; gap: 8px; }
  .find { display: flex; align-items: center; gap: 8px; padding: 0 12px; border: 1px solid var(--line); border-radius: 10px; background: var(--bg-2); color: var(--muted); }
  .find:focus-within { border-color: var(--accent); }
  .find input { flex: 1; min-width: 0; border: 0; background: none; padding: 9px 0; outline: none; }
  .hits { position: absolute; z-index: 3; top: 44px; left: 0; right: 0; margin: 0; padding: 4px; list-style: none; max-height: 260px; overflow: auto;
    background: var(--panel); border: 1px solid var(--line); border-radius: 12px; box-shadow: var(--shadow); }
  .hits button { width: 100%; justify-content: flex-start; gap: 10px; background: none; border: 0; padding: 9px 10px; text-align: left; }
  .hits button:hover { background: var(--panel-2); }
  .none { margin: 0; }
  .map { height: 280px; border-radius: 12px; overflow: hidden; border: 1px solid var(--line); background: var(--bg-2); isolation: isolate; }
  .map.off { display: none; }
  .map :global(.maplibregl-canvas) { cursor: crosshair; }
  .map.dark :global(.maplibregl-canvas) { filter: invert(1) hue-rotate(180deg) brightness(.92) contrast(.88) saturate(.6); }
  .map :global(.pickpin) { width: 22px; height: 22px; border-radius: 50%; background: var(--accent); border: 3px solid #fff; box-shadow: 0 1px 6px rgba(0,0,0,.55); cursor: grab; }
</style>

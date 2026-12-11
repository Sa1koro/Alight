<script lang="ts">
  import { onMount } from 'svelte';
  import 'maplibre-gl/dist/maplibre-gl.css';
  import { api, thumbUrl } from '$lib/api';
  import { openViewer } from '$lib/viewer-state.svelte';

  let el: HTMLDivElement;
  let count = $state(0);
  let selected = $state<number[]>([]);

  onMount(() => {
    let map: any;
    (async () => {
      const maplibregl = (await import('maplibre-gl')).default;
      const pts = await api.mapPoints();
      count = pts.length;
      map = new maplibregl.Map({
        container: el,
        // Raster OpenStreetMap tiles; an offline PMTiles option is planned.
        style: {
          version: 8,
          sources: {
            osm: { type: 'raster', tiles: ['https://tile.openstreetmap.org/{z}/{x}/{y}.png'], tileSize: 256,
              attribution: '© OpenStreetMap contributors' }
          },
          layers: [{ id: 'osm', type: 'raster', source: 'osm' }]
        },
        center: [110, 30],
        zoom: 2
      });
      map.on('load', () => {
        map.addSource('assets', {
          type: 'geojson',
          cluster: true,
          clusterRadius: 50,
          data: {
            type: 'FeatureCollection',
            features: pts.map(([id, lat, lon]) => ({ type: 'Feature', properties: { id }, geometry: { type: 'Point', coordinates: [lon, lat] } }))
          }
        });
        map.addLayer({ id: 'clusters', type: 'circle', source: 'assets', filter: ['has', 'point_count'],
          paint: { 'circle-color': '#4f8cff', 'circle-opacity': 0.85, 'circle-radius': ['step', ['get', 'point_count'], 14, 50, 20, 500, 28] } });
        map.addLayer({ id: 'cluster-count', type: 'symbol', source: 'assets', filter: ['has', 'point_count'],
          layout: { 'text-field': ['get', 'point_count_abbreviated'], 'text-size': 12 }, paint: { 'text-color': '#fff' } });
        map.addLayer({ id: 'point', type: 'circle', source: 'assets', filter: ['!', ['has', 'point_count']],
          paint: { 'circle-color': '#4f8cff', 'circle-radius': 6, 'circle-stroke-width': 2, 'circle-stroke-color': '#fff' } });
        if (pts.length) {
          const b = new maplibregl.LngLatBounds();
          pts.forEach(([, lat, lon]) => b.extend([lon, lat]));
          map.fitBounds(b, { padding: 60, maxZoom: 12, duration: 0 });
        }
        map.on('click', 'point', (e: any) => {
          const id = e.features[0].properties.id;
          openViewer(id, [id]);
        });
        map.on('click', 'clusters', async (e: any) => {
          const f = e.features[0];
          const src = map.getSource('assets');
          const leaves = await src.getClusterLeaves(f.properties.cluster_id, 200, 0);
          selected = leaves.map((l: any) => l.properties.id);
        });
      });
    })();
    return () => map?.remove();
  });
</script>

<div class="wrap">
  <div class="map" bind:this={el}></div>
  <div class="bar muted">{count} 项有位置信息。点击圆点查看照片，点击聚合圈列出其中的照片。</div>
  {#if selected.length}
    <div class="strip">
      <button class="x" onclick={() => (selected = [])}>✕</button>
      {#each selected as id (id)}
        <button class="t" onclick={() => openViewer(id, selected)}><img src={thumbUrl(id)} alt="" loading="lazy" /></button>
      {/each}
    </div>
  {/if}
</div>

<style>
  .wrap { position: relative; height: 100vh; }
  .map { position: absolute; inset: 0; }
  .bar { position: absolute; top: 8px; left: 8px; background: rgba(0,0,0,.6); padding: 4px 10px; border-radius: 6px; font-size: 12px; }
  .strip { position: absolute; left: 0; right: 0; bottom: 0; height: 120px; background: rgba(17,20,24,.95); display: flex; gap: 4px; padding: 8px; overflow-x: auto; }
  .t { padding: 0; border: 0; height: 100px; flex: none; } .t img { height: 100%; }
  .x { flex: none; }
</style>

// The raster base map, shared by the map page and the small map in a photo's details.
import { tileUrl, type MapConfig } from './api';

const esc = (t: string) => t.replace(/[<>&]/g, (c) => (c === '<' ? '&lt;' : c === '>' ? '&gt;' : '&amp;'));

/** MapLibre source for the saved map settings. `fallbackVersion` separates cached tiles when the server sends no version. */
export function baseSource(cfg: MapConfig | null, fallbackVersion = 0) {
  // Older server without the tile endpoint: straight from OpenStreetMap, as before.
  if (!cfg) return { type: 'raster' as const, tiles: ['https://tile.openstreetmap.org/{z}/{x}/{y}.png'], tileSize: 256, maxzoom: 19, attribution: '© OpenStreetMap contributors' };
  return {
    type: 'raster' as const,
    // The source id is part of the URL, so the browser never shows one source's cached tiles for another.
    tiles: [`${location.origin}${tileUrl}?s=${encodeURIComponent(cfg.source)}&v=${encodeURIComponent(cfg.tile_version ?? fallbackVersion)}`],
    tileSize: 256,
    maxzoom: cfg.max_zoom ?? 19,
    attribution: esc(cfg.attribution ?? '')
  };
}

/** The dark theme dims drawn maps by inverting them; imagery and already-dark styles are left alone. */
export const invertInDark = (cfg: MapConfig | null) => (cfg ? cfg.kind === 'map' && !cfg.dark : true);

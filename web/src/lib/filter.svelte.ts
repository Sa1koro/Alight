// Shared filter state: the same filter applies to the timeline, map and folder view.

export type Filter = {
  kind?: string[];
  model?: string[];
  lens?: string[];
  ext?: string[];
  from?: string;
  to?: string;
  gps?: string;
  /** Place paths at any level: "日本", "中国/浙江省/杭州市". */
  place?: string[];
  date?: string;
  q?: string;
  favorite?: boolean;
  dir?: string;
  /** Tag ids; '(none)' = untagged. */
  tag?: string[];
  album?: string;
  /** Minimum star rating. */
  rating?: string;
  /** 'only' = the hidden photos, which no other view shows. */
  hidden?: string;
  /** Day it came into the library: YYYY-MM-DD. */
  added?: string;
  /** People (ids), all of them in the picture. */
  person?: string[];
};

export const filter = $state<{ f: Filter }>({ f: {} });

/// Query string for the API; `extra` adds or overrides fields (e.g. dir, bbox).
export function filterQuery(f: Filter = filter.f, extra: Record<string, string | undefined> = {}): string {
  const p = new URLSearchParams();
  for (const [k, v] of Object.entries(f)) {
    if (v === undefined || v === '' || v === false) continue;
    if (Array.isArray(v)) {
      if (v.length) p.set(k, v.join('|'));
    } else p.set(k, String(v));
  }
  for (const [k, v] of Object.entries(extra)) {
    if (v === undefined) p.delete(k);
    else p.set(k, v);
  }
  return p.toString();
}

export function activeCount(f: Filter = filter.f): number {
  let n = 0;
  for (const [k, v] of Object.entries(f)) {
    if (k === 'dir') continue;
    if (Array.isArray(v) ? v.length : v) n++;
  }
  return n;
}

export const kindNames: Record<string, string> = {
  photo: '照片',
  video: '视频',
  live: '实况照片',
  pano360: '全景',
  audio: '音频',
  other: '其他'
};

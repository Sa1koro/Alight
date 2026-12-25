import type { PictureEdit } from './crop';
import { live } from './live.svelte';

export type Month = { month: string; count: number };
export type TimelineAsset = {
  id: number;
  kind: string;
  taken: string | null;
  date_source: string | null;
  w: number | null;
  h: number | null;
  duration_ms: number | null;
  thumb: boolean;
  favorite: boolean;
  online: boolean;
};
export type FileInfo = {
  id: number;
  path: string;
  name: string;
  ext: string;
  media_class: string;
  role: string | null;
  size: number;
  mtime: string;
  state: string;
  volume_label: string | null;
  online: boolean;
  cloud?: boolean;
  volume_id?: number;
  /** Path relative to the volume mount, with '/'. */
  rel_path?: string;
  /** Videos: false when browsers cannot play the original (HEVC, ProRes...). */
  playable?: boolean;
  /** Videos: transcoded version; plays while it is being made, seekable once it is ready. */
  stream_url?: string | null;
  metadata: Record<string, unknown> | null;
};
/** `direct` = the original needs no conversion (the stream address just redirects to it). */
export type StreamStatus = {
  state: 'none' | 'running' | 'ready' | 'failed' | 'direct';
  progress: number | null;
  error: string | null;
  encoder?: string;
};
export type AssetDetail = {
  asset: Record<string, any>;
  files: FileInfo[];
};
export type Progress = {
  running: boolean;
  stage: string;
  done: number;
  total: number;
  last_error: string | null;
  log: string[];
};
export type PlaceName = { country: string; state: string; city: string; district: string };
export type City = { path: string; country: string; state: string; city: string; count: number; last: string | null; cover: number };
/** Address of a place for the `place` filter, down to `level`. */
export function placePath(p: PlaceName, level: 'city' | 'district' = 'district') {
  return [p.country, p.state, p.city, level === 'district' ? p.district : ''].filter(Boolean).join('/');
}
export type Memory = { year: number; ids: number[]; cover: number };
export type Memories = { near: boolean; years: Memory[] };
export type Facet = { value: string; label: string; count: number };
export type Folder = { vol: number; dir: string; name: string; count: number; cover: number | null; online?: boolean };
export type DuplicateStack = {
  id: number;
  asset_id: number | null;
  folder: string;
  files: { file_id: number; name: string; size: number; group_id: number | null; sidecar: boolean }[];
  online: boolean;
  blocked: string | null;
  suggested_keep: boolean;
};
export type DuplicateGroup = { id: number; stacks: DuplicateStack[]; bytes: number };
export type DuplicatePage = { total: number; wasted_bytes: number; groups: DuplicateGroup[] };
export type MapPoint = [number, number, number];
export type MapBounds = [number, number, number, number];
export type MapOverview = { count: number; bounds: MapBounds | null; points: MapPoint[] | null };
export type MapCluster = { cover: number; lat: number; lon: number; count: number; cell: string };

export type Status = {
  progress: Progress;
  counts: Record<string, number>;
  /** Goes up when thumbnails or previews were thrown away in bulk. Missing on an older server. */
  thumb_epoch?: number;
  tools: { exiftool: string | null; ffmpeg: string | null };
};
export type Root = {
  id: number;
  path: string;
  volume_label: string | null;
  online: boolean;
  files: number;
  last_scan_at: string | null;
};

/** Server errors are sentences meant for the user: `String(e)` gives them as they are, without "Error:". */
export class ApiError extends Error {
  /** HTTP status of the refusal; 0 when the server could not be reached at all. */
  readonly status: number;
  constructor(message: string, status = 0) {
    super(message);
    this.status = status;
  }
  override toString() {
    return this.message;
  }
}

async function req<T>(url: string, init?: RequestInit): Promise<T> {
  let r: Response;
  try {
    r = await fetch(url, init);
  } catch {
    throw new ApiError('连接不上栖光后台，请确认程序还在运行');
  }
  const body = await r.json().catch(() => ({}));
  if (!r.ok) throw new ApiError((body as any).error ?? (r.statusText || `请求失败（${r.status}）`), r.status);
  return body as T;
}

export const api = {
  status: () => req<Status>('/api/status'),
  months: (q = '') => req<Month[]>(`/api/timeline/months?${q}`),
  month: (ym: string, q = '') => req<TimelineAsset[]>(`/api/timeline/month/${ym}?${q}`),
  facets: (q = '') => req<Record<string, Facet[]>>(`/api/facets?${q}`),
  /** Days on which something came into the library, newest first. */
  recent: () => req<{ day: string; count: number }[]>('/api/recent'),
  /** Photos from this day in earlier years; `near`: from the days around it, as there are none. */
  memories: (date: string) => req<Memories>(`/api/memories?date=${date}`),
  places: () => req<City[]>('/api/places'),
  folders: (q = '') => req<{ children: Folder[]; here: number }>(`/api/folders?${q}`),
  list: (q = '') => req<{ total: number; items: (TimelineAsset & { name: string | null })[] }>(`/api/assets?${q}`),
  brief: (ids: number[], q = '') =>
    req<TimelineAsset[]>('/api/assets/brief' + (q ? `?${q}` : ''), {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ ids })
    }),
  asset: (id: number) => req<AssetDetail>(`/api/assets/${id}`),
  /** `start` begins the conversion without a player attached; `force` asks for a real re-encode to H.264. */
  streamStatus: (streamUrl: string, o: { start?: boolean; force?: boolean; pano?: boolean } = {}) =>
    req<StreamStatus>(`${streamUrl}/status?${o.start ? 'start=1&' : ''}${o.pano ? 'pano=1&' : ''}${o.force ? 'force=1' : ''}`),
  retryThumb: (id: number) => req<{ ok: boolean; error: string | null }>(`/api/assets/${id}/thumb/retry`, { method: 'POST' }),
  roots: () => req<Root[]>('/api/roots'),
  addRoot: (path: string) =>
    req<{ id: number }>('/api/roots', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ path })
    }),
  removeRoot: (id: number) => req('/api/roots/' + id, { method: 'DELETE' }),
  scan: (root?: number) => req<{ started: boolean }>('/api/scan' + (root ? `?root=${root}` : ''), { method: 'POST' }),
  storage: () => req<StorageInfo>('/api/storage'),
  moveStorage: (path: string) =>
    req('/api/storage/move', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ path }) }),
  cancel: () => req('/api/scan/cancel', { method: 'POST' }),
  // `fresh`: compute the families again; otherwise turning a page reuses the server's last listing.
  duplicates: (offset = 0, fresh = false) =>
    req<DuplicatePage>(`/api/duplicates?stacked=true&offset=${offset}&limit=100${fresh ? '&fresh=true' : ''}`),
  mapOverview: (q: string, signal: AbortSignal) => req<MapOverview | MapPoint[]>(`/api/map/points?overview=1&${q}`, { signal }),
  mapClusters: (q: string, bounds: MapBounds, zoom: number, signal: AbortSignal) =>
    req<MapCluster[]>(`/api/map/points?view=${bounds.join(',')}&zoom=${zoom}&${q}`, { signal }),
  mapIds: (q: string, within: MapBounds | string) => {
    const scope = typeof within === 'string' ? `cell=${encodeURIComponent(within)}` : `view=${within.join(',')}`;
    return req<number[]>(`/api/map/points?${scope}&${q}`);
  },
  importEagle: (path: string, dry_run: boolean) =>
    req<EagleReport>('/api/import/eagle', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ path, dry_run })
    })
};

export type StorageInfo = {
  dir: string;
  db_bytes: number;
  cache_bytes: number;
  cache_files: number;
  free_bytes: number | null;
  config_file: string;
  /** Set after a move: the folder used from the next start. */
  next_dir: string | null;
};

export type EagleReport = {
  library: string;
  items: number;
  matched: number;
  unmatched: number;
  tags_applied: number;
  albums_applied: number;
  notes_applied: number;
  ratings_applied: number;
  dry_run: boolean;
  unmatched_examples: string[];
};

export type Tag = { id: number; name: string; color: string | null; count: number };
export type Album = { id: number; name: string; count: number; cover: number | null };

const send = <T>(method: string, url: string, body?: unknown) =>
  req<T>(url, {
    method,
    headers: { 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body)
  });

/** Library-only organisation (tags, albums, favourites): stored in the database, never on media disks. */
export type TimeEdit = { set: string } | { shift: number } | 'reset';
/** WGS-84 coordinates. */
export type PlaceEdit = { set: { lat: number; lon: number } } | 'remove' | 'reset';
/** `turn`: quarter turns clockwise on top of what is there. */
export type PictureChange = { set: PictureEdit } | { turn: 1 | 2 | 3 } | 'reset';
export type LocatedNeighbour = { asset_id: number; latitude: number; longitude: number; place: PlaceName | null; minutes: number };
/** `level`: 0 country .. 3 district. */
export type PlaceHit = { path: string; level: number; latitude: number; longitude: number };

export const org = {
  tags: () => req<Tag[]>('/api/tags'),
  createTag: (name: string, color?: string) => send<{ id: number }>('POST', '/api/tags', { name, color }),
  updateTag: (id: number, patch: { name?: string; color?: string }) => send<{ id: number }>('PATCH', `/api/tags/${id}`, patch),
  deleteTag: (id: number) => send('DELETE', `/api/tags/${id}`),
  tagAssets: (asset_ids: number[], add: string[], remove: number[] = []) => send('POST', '/api/assets/tags', { asset_ids, add, remove }),
  update: (asset_ids: number[], patch: { favorite?: boolean; rating?: number; notes?: string; hidden?: boolean }) =>
    send('POST', '/api/assets/update', { asset_ids, ...patch }),
  /** Correct capture time and position. Kept in the library; the files are not written. */
  edit: (asset_ids: number[], patch: { time?: TimeEdit; place?: PlaceEdit }) =>
    send<{ changed: number }>('POST', '/api/assets/edit', { asset_ids, ...patch }),
  /** How photos are shown: turned, straightened, cropped. The files are not written. */
  editPictures: (asset_ids: number[], change: PictureChange) =>
    send<{ changed: number; thumb_epoch: number }>('POST', '/api/assets/picture', { asset_ids, change }),
  locatedAround: (id: number) => req<LocatedNeighbour[]>(`/api/assets/${id}/located-around`),
  searchPlaces: (q: string) => req<PlaceHit[]>(`/api/places/search?q=${encodeURIComponent(q)}`),
  albums: () => req<Album[]>('/api/albums'),
  createAlbum: (name: string) => send<{ id: number }>('POST', '/api/albums', { name }),
  renameAlbum: (id: number, name: string) => send('PATCH', `/api/albums/${id}`, { name }),
  deleteAlbum: (id: number) => send('DELETE', `/api/albums/${id}`),
  albumAssets: (id: number, add: number[], remove: number[] = []) => send('POST', `/api/albums/${id}/assets`, { add, remove })
};

// ---- local AI: search by description, people, text in pictures ----
export type SmartTask = 'clip' | 'faces' | 'text';
export type SmartSettings = Record<SmartTask, boolean> & { clip_model: string; hub: string; gpu: boolean; paused: boolean };
export type SmartStatus = {
  settings: SmartSettings;
  models: { id: string; name: string; note: string; mb: number }[];
  /** `counts` is null while the feature is off. */
  tasks: Record<SmartTask, { on: boolean; installed: boolean; counts: { total: number; done: number; failed: number } | null }>;
  phase: { name: 'off' | 'paused' | 'download' | 'waiting' | 'work' | 'group' | 'done' | 'error'; detail: string };
  /** Bytes; total 0 = not known yet. */
  download: { done: number; total: number };
  gpu: boolean;
  /** Pictures per minute. */
  speed: number;
  bytes: number;
  unused_bytes: number;
};
export type SmartFailure = { asset: number; task: SmartTask; error: string; name: string | null };
/** A face in a photo; `rect` is left, top, right, bottom as fractions of the picture. */
export type Face = { id: number; person: number | null; name: string; rect: [number, number, number, number] };
export type Person = { id: number; name: string; hidden: boolean; face: number | null; count: number };
export const smart = {
  status: () => req<SmartStatus>('/api/smart'),
  save: (patch: Partial<SmartSettings>) => send<SmartStatus>('PUT', '/api/smart', patch),
  retry: () => send<{ retried: number }>('POST', '/api/smart/retry'),
  failures: () => req<SmartFailure[]>('/api/smart/failures'),
  clear: (task: SmartTask) => send('POST', '/api/smart/clear', { task }),
  cleanup: () => send<{ freed: number }>('POST', '/api/smart/cleanup'),
  search: (text: string, q = '') => req<{ total: number; items: TimelineAsset[] }>(`/api/search/smart?text=${encodeURIComponent(text)}&${q}`),
  similar: (id: number, q = '') => req<{ total: number; items: TimelineAsset[] }>(`/api/search/similar/${id}?${q}`),
  people: (hidden = false) => req<{ on: boolean; people: Person[] }>('/api/people' + (hidden ? '?hidden=1' : '')),
  updatePerson: (id: number, patch: { name?: string; hidden?: boolean; cover?: number }) => send('PATCH', `/api/people/${id}`, patch),
  merge: (into: number, from: number[]) => send('POST', '/api/people/merge', { into, from }),
  /** `person` 0 = somebody new, null = nobody. */
  assign: (faces: number[], person: number | null, name?: string) =>
    send<{ person: number | null }>('POST', '/api/people/assign', { faces, person, name }),
  notInPhotos: (person: number, asset_ids: number[]) => send<{ removed: number }>('POST', `/api/people/${person}/remove`, { asset_ids })
};
export const faceUrl = (id: number) => stamped(`/api/faces/${id}/thumb`);

// ---- map tiles: fetched and cached by the server, so phones on the LAN need no internet of their own ----
export type MapPreset = {
  id: string;
  name: string;
  attribution: string;
  max_zoom: number;
  coord: 'wgs84' | 'gcj02';
  needs_key: boolean;
  kind: 'map' | 'imagery';
  /** Already a dark style: must not be dimmed again in the dark theme. */
  dark: boolean;
};
export type MapOffline = {
  name: string;
  path: string;
  format: string;
  coord?: 'wgs84' | 'gcj02';
  scheme?: 'tms' | 'xyz';
  source?: string | null;
  min_zoom: number | null;
  max_zoom: number | null;
  bytes: number;
  /** False for vector packs and unreadable files; `problem` says why. */
  usable: boolean;
  problem: string | null;
  /** Registered by path, as opposed to lying in the library's maps folder. */
  external: boolean;
};
export type MapConfig = {
  /** A preset id, 'custom', or 'offline:<name>'. */
  source: string;
  tile_version?: string;
  url_template: string;
  key: string;
  /** '' = follow the system proxy, 'direct' = none, or http://… / socks5://… */
  proxy: string;
  /** Coordinates of a custom source: '' / 'wgs84' or 'gcj02'. */
  custom_coord: string;
  attribution: string;
  max_zoom: number;
  coord: 'wgs84' | 'gcj02';
  kind: 'map' | 'imagery';
  dark: boolean;
  /** Why the saved source cannot work (missing pack, bad address), if so. */
  problem: string | null;
  /** The proxy "follow the system" currently means (host:port, or with a scheme such as socks5://), or null when there is none. */
  system_proxy: string | null;
  /** A sentence for the user when the system has a proxy setup the server cannot use (a PAC script, no HTTPS entry). */
  system_proxy_note?: string | null;
  presets: MapPreset[];
  offline: MapOffline[];
  offline_dir: string;
  cache: { tiles: number; bytes: number };
};
export type MapPatch = Partial<Pick<MapConfig, 'source' | 'url_template' | 'key' | 'proxy' | 'custom_coord'>>;
export type MapTest = { ok: boolean; ms: number; bytes: number; error: string | null };
export const mapApi = {
  config: (lite = false) => req<MapConfig>(`/api/map/config${lite ? '?lite=1' : ''}`),
  save: (patch: MapPatch) => send<MapConfig>('PUT', '/api/map/config', patch),
  /** Fetch one tile with the saved settings, or with `patch` to try settings before saving them. */
  test: (patch: MapPatch = {}) => send<MapTest>('POST', '/api/map/test', patch),
  clearCache: () => send<unknown>('POST', '/api/map/cache/clear'),
  addOffline: (path: string) => send<{ pack: MapOffline }>('POST', '/api/map/offline', { path }),
  /** Only forgets the file; nothing on disk is deleted. */
  removeOffline: (name: string) => send<unknown>('DELETE', `/api/map/offline/${encodeURIComponent(name)}`)
};
export const tileUrl = '/api/map/tiles/{z}/{x}/{y}';

/**
 * Pictures the server generates carry its thumbnail epoch in their address. The server ignores it;
 * it is there for the browser, which keeps pictures for a while: after thumbnails were made again
 * the address is a new one, so the old copy is not shown. These read `live.epoch`, so anything
 * rendered with them follows a change by itself.
 */
const stamped = (url: string) => `${url}${url.includes('?') ? '&' : '?'}e=${live.epoch}`;
export const thumbUrl = (id: number) => stamped(`/api/assets/${id}/thumb`);
/** `attempt` only makes the address a new one, to ask again after a failed load. */
export const viewUrl = (id: number, attempt = 0) => stamped(`/api/assets/${id}/view${attempt ? `?r=${attempt}` : ''}`);
/** Original resolution as JPEG, for formats whose normal view is a reduced preview (RAW, HEIC...). */
export const viewFullUrl = (id: number) => stamped(`/api/assets/${id}/view?size=full`);
/** Without the user's turning and cropping, for the editor. */
export const viewUneditedUrl = (id: number) => stamped(`/api/assets/${id}/view?unedited=1`);
export const fileUrl = (id: number) => `/api/files/${id}/content`;

export function fmtBytes(n: number): string {
  const u = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) {
    n /= 1024;
    i++;
  }
  return `${n.toFixed(i ? 1 : 0)} ${u[i]}`;
}

export function fmtDuration(ms: number | null): string {
  if (!ms) return '';
  const s = Math.round(ms / 1000);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

export const dateSourceLabel: Record<string, string> = {
  exif_offset: 'EXIF（含时区）',
  exif: 'EXIF',
  exif_create: 'EXIF 创建时间',
  quicktime: '视频元数据（含时区）',
  quicktime_utc: '视频元数据（UTC）',
  sidecar: '旁车文件',
  filename: '文件名',
  filename_date: '文件名（仅日期）',
  filename_epoch: '文件名时间戳',
  mtime: '文件修改时间（不可靠）',
  manual: '手动修改'
};

export const kindLabel: Record<string, string> = {
  photo: '照片',
  video: '视频',
  live: '动态照片',
  pano360: '360 全景',
  audio: '音频',
  other: '其他'
};

export type OpItem = {
  seq: number;
  /** rename (same drive) | copy (to another drive; original set aside) | uncopy (undo of copy)
   *  | delete (emptying the quarantine: `src` is removed for good, `dst` is empty) */
  action?: string;
  file_id: number | null;
  src: string;
  dst: string;
  size: number;
  status: string;
  /** Why it failed or was skipped. On a planned `delete`: a warning that no other copy could be confirmed. */
  error: string | null;
};
export type OpView = {
  id: number;
  kind: string;
  status: string;
  undo_of: number | null;
  note: string | null;
  created_at: string;
  finished_at: string | null;
  items: OpItem[];
  problems: { file_id: number | null; path: string; reason: string }[];
  total_bytes: number;
  /** False for undo and purge operations, and once nothing is left where the operation put it. */
  undoable?: boolean;
};
export type OpSummary = Omit<OpView, 'items' | 'problems' | 'total_bytes'> & {
  files: number;
  done: number;
  failed: number;
  bytes: number;
  undoable?: boolean;
};

/** Counts for one operation, cheap enough to ask for every second while it runs. */
export type OpProgress = {
  id: number;
  kind: string;
  status: string;
  files: number;
  done: number;
  failed: number;
  skipped: number;
  bytes: number;
  bytes_done: number;
};

const post = <T>(url: string, body?: unknown) =>
  req<T>(url, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body)
  });

export const ops = {
  planQuarantine: (file_ids: number[], note?: string) => post<OpView>('/api/ops/quarantine-duplicates', { file_ids, note }),
  /** Set whole photos aside in the quarantine, also when they are the only copy. */
  planDelete: (asset_ids: number[]) => post<OpView>('/api/ops/delete', { asset_ids }),
  planMove: (asset_ids: number[], dest: string, note?: string) => post<OpView>('/api/ops/move', { asset_ids, dest, note }),
  list: () => req<OpSummary[]>('/api/ops'),
  get: (id: number) => req<OpView>(`/api/ops/${id}`),
  progress: (id: number) => req<OpProgress>(`/api/ops/${id}/progress`),
  execute: (id: number) => post<OpView>(`/api/ops/${id}/execute`),
  undo: (id: number) => post<OpView>(`/api/ops/${id}/undo`),
  discard: (id: number) => post(`/api/ops/${id}/discard`),
  /** The same while the page is being closed or reloaded: the request outlives the page, its answer is not awaited. */
  discardOnUnload: (id: number) => {
    fetch(`/api/ops/${id}/discard`, { method: 'POST', headers: { 'content-type': 'application/json' }, keepalive: true }).catch(() => {});
  },
  /** What is set aside in the quarantine folders right now, measured on the connected drives. */
  quarantine: () => req<QuarantineView>('/api/quarantine'),
  /** Plan emptying the quarantine. Nothing is deleted until `executePurge`. */
  planPurge: (o: PurgeScope & { include_unverified?: boolean }) => post<OpView>('/api/ops/purge', o),
  /** Deletes the planned files for good. Only call after the user has explicitly confirmed. */
  executePurge: (id: number) => post<OpView>(`/api/ops/${id}/execute`, { confirm_permanent_delete: true })
};

/** A stack filter narrows the chosen batches. Leave it out for whole batches. */
export type PurgeScope = { op_ids?: number[]; all?: boolean; stack_keys?: string[] };
export type QuarantineStack = {
  key: string;
  files: { name: string; path: string; size: number }[];
  bytes: number;
};
export type QuarantineBatch = {
  /** The operation that put the files there; null for a folder this library does not know. */
  op_id: number | null;
  /** Folder name under .alight-quarantine (normally the operation number). */
  name: string;
  kind: string | null;
  status: string | null;
  created_at: string | null;
  note: string | null;
  files: number;
  bytes: number;
  volume_label: string;
  /** False when a drive holding part of the batch is not connected. */
  online: boolean;
  dirs: string[];
  /** Connected batches on servers with support for selecting individual stacks. */
  stacks?: QuarantineStack[];
};
export type QuarantineView = {
  files: number;
  bytes: number;
  batches: QuarantineBatch[];
  volumes: { label: string; mount: string | null; files: number; bytes: number; free_bytes: number | null }[];
};

export const opKindLabel: Record<string, string> = { quarantine: '移入隔离区', move: '移动', undo: '撤销', purge: '清理隔离区' };
export const opStatusLabel: Record<string, string> = {
  planned: '待确认',
  running: '执行中',
  done: '已完成',
  partial: '部分完成',
  failed: '失败',
  undone: '已撤销',
  discarded: '已取消',
  purged: '已清理'
};
export const actionLabel: Record<string, string> = { rename: '移动', copy: '复制到另一块硬盘', uncopy: '撤销复制', delete: '永久删除' };
export const itemStatusLabel: Record<string, string> = {
  planned: '待执行',
  in_progress: '执行中',
  done: '完成',
  skipped: '已跳过',
  failed: '失败',
  undone: '已撤销',
  purged: '已永久删除'
};

// ---- decoding tools, video conversion and caches ----
export type MediaSettings = {
  video_encoder: 'auto' | 'software' | 'nvenc' | 'qsv' | 'amf';
  /** Let the graphics card decode the source while converting. */
  hw_decode: boolean;
  /** Short side of converted video (1080 = 1080p); 0 keeps the source size. */
  max_height: number;
  /** Program or folder; empty = found automatically. */
  ffmpeg_path: string;
  exiftool_path: string;
};
export type ToolsInfo = {
  exiftool: { path: string; version: string | null } | null;
  ffmpeg: {
    path: string;
    version: string;
    /** Can read iPhone HEIC (needs FFmpeg 7.1 or newer). */
    heif_tiles: boolean;
    hwaccels: string[];
    encoders: string[];
    filters: string[];
    /** Present in this FFmpeg build; `works` = a test encode succeeded on this machine. */
    hardware_encoders: { name: string; works: boolean }[];
    encoder_in_use: string | null;
    hdr_tonemap: boolean;
  } | null;
  /** Plain sentences about what is missing or too old. */
  problems: string[];
  thumb_failures: { reason: string; count: number; example_asset: number | null }[];
};
export type CacheInfo = { dir: string; bytes: number; kinds: { kind: string; name: string; files: number; bytes: number }[] };
export const media = {
  settings: () => req<MediaSettings>('/api/settings/media'),
  save: (patch: Partial<MediaSettings>) => send<MediaSettings>('PUT', '/api/settings/media', patch),
  tools: (refresh = false) => req<ToolsInfo>('/api/tools' + (refresh ? '?refresh=1' : '')),
  retryThumbs: () => post<{ reset: number; started: boolean }>('/api/thumbs/retry'),
  /**
   * Make every thumbnail again in the background. The old ones stay until they are replaced; the
   * large previews are dropped and come back when a picture is next opened. `started` is false
   * when another task is running: the server then starts the pass when that task ends.
   */
  rebuildThumbs: () => post<{ reset: number; started: boolean }>('/api/thumbs/rebuild'),
  cache: () => req<CacheInfo>('/api/cache'),
  /**
   * Removes regenerable files from the library folder (never anything on the media drives).
   * After clearing thumbnails the server makes them again in the background: `regenerating` says
   * whether that started now (false: another task is running and the pass starts when it ends;
   * missing on an older server, which makes them when they are looked at).
   */
  clearCache: (kinds: string[]) => post<{ freed_bytes: number; regenerating?: boolean }>('/api/cache/clear', { kinds })
};

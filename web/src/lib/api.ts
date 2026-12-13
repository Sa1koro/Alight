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
  metadata: Record<string, unknown> | null;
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
export type Facet = { value: string; label: string; count: number };
export type Folder = { vol: number; dir: string; name: string; count: number; cover: number | null; online?: boolean };

export type Status = {
  progress: Progress;
  counts: Record<string, number>;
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

async function req<T>(url: string, init?: RequestInit): Promise<T> {
  const r = await fetch(url, init);
  const body = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error((body as any).error ?? r.statusText);
  return body as T;
}

export const api = {
  status: () => req<Status>('/api/status'),
  months: (q = '') => req<Month[]>(`/api/timeline/months?${q}`),
  month: (ym: string, q = '') => req<TimelineAsset[]>(`/api/timeline/month/${ym}?${q}`),
  facets: (q = '') => req<Record<string, Facet[]>>(`/api/facets?${q}`),
  folders: (q = '') => req<{ children: Folder[]; here: number }>(`/api/folders?${q}`),
  list: (q = '') => req<{ total: number; items: (TimelineAsset & { name: string | null })[] }>(`/api/assets?${q}`),
  brief: (ids: number[]) =>
    req<TimelineAsset[]>('/api/assets/brief', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ ids })
    }),
  asset: (id: number) => req<AssetDetail>(`/api/assets/${id}`),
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
  duplicates: (offset = 0) => req<any>(`/api/duplicates?offset=${offset}&limit=100`),
  mapPoints: (q = '') => req<[number, number, number][]>(`/api/map/points?${q}`),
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
export const org = {
  tags: () => req<Tag[]>('/api/tags'),
  createTag: (name: string, color?: string) => send<{ id: number }>('POST', '/api/tags', { name, color }),
  updateTag: (id: number, patch: { name?: string; color?: string }) => send<{ id: number }>('PATCH', `/api/tags/${id}`, patch),
  deleteTag: (id: number) => send('DELETE', `/api/tags/${id}`),
  tagAssets: (asset_ids: number[], add: string[], remove: number[] = []) => send('POST', '/api/assets/tags', { asset_ids, add, remove }),
  update: (asset_ids: number[], patch: { favorite?: boolean; rating?: number; notes?: string; hidden?: boolean }) =>
    send('POST', '/api/assets/update', { asset_ids, ...patch }),
  albums: () => req<Album[]>('/api/albums'),
  createAlbum: (name: string) => send<{ id: number }>('POST', '/api/albums', { name }),
  renameAlbum: (id: number, name: string) => send('PATCH', `/api/albums/${id}`, { name }),
  deleteAlbum: (id: number) => send('DELETE', `/api/albums/${id}`),
  albumAssets: (id: number, add: number[], remove: number[] = []) => send('POST', `/api/albums/${id}/assets`, { add, remove })
};

export const thumbUrl = (id: number) => `/api/assets/${id}/thumb`;
export const viewUrl = (id: number) => `/api/assets/${id}/view`;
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
  mtime: '文件修改时间（不可靠）'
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
  /** rename (same drive) | copy (to another drive; original set aside) | uncopy (undo of copy) */
  action?: string;
  file_id: number | null;
  src: string;
  dst: string;
  size: number;
  status: string;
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
};
export type OpSummary = Omit<OpView, 'items' | 'problems' | 'total_bytes'> & {
  files: number;
  done: number;
  failed: number;
  bytes: number;
};

const post = <T>(url: string, body?: unknown) =>
  req<T>(url, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body)
  });

export const ops = {
  planQuarantine: (file_ids: number[], note?: string) => post<OpView>('/api/ops/quarantine-duplicates', { file_ids, note }),
  planMove: (asset_ids: number[], dest: string, note?: string) => post<OpView>('/api/ops/move', { asset_ids, dest, note }),
  list: () => req<OpSummary[]>('/api/ops'),
  get: (id: number) => req<OpView>(`/api/ops/${id}`),
  execute: (id: number) => post<OpView>(`/api/ops/${id}/execute`),
  undo: (id: number) => post<OpView>(`/api/ops/${id}/undo`),
  discard: (id: number) => post(`/api/ops/${id}/discard`)
};

export const opKindLabel: Record<string, string> = { quarantine: '移入隔离区', move: '移动', undo: '撤销' };
export const opStatusLabel: Record<string, string> = {
  planned: '待确认',
  running: '执行中',
  done: '已完成',
  partial: '部分完成',
  failed: '失败',
  undone: '已撤销',
  discarded: '已取消'
};
export const actionLabel: Record<string, string> = { rename: '移动', copy: '复制到另一块硬盘', uncopy: '撤销复制' };
export const itemStatusLabel: Record<string, string> = {
  planned: '待执行',
  in_progress: '执行中',
  done: '完成',
  skipped: '已跳过',
  failed: '失败',
  undone: '已撤销'
};

// AI hand-off API (/api/ai/*). Kept separate from lib/api.ts.

export type Privacy = { gps: 'exact' | 'approx' | 'off'; paths: 'off' | 'folder' | 'full'; images: boolean; image_edge: number; camera: boolean };
export type Provider = { kind: '' | 'openai' | 'anthropic'; base_url: string; api_key: string; api_key_set?: boolean; model: string };
export type AiSettings = {
  mcp_enabled: boolean;
  mcp_write: boolean;
  token: string;
  privacy: Privacy;
  provider: Provider;
  obsidian_vault: string;
  obsidian_folder: string;
  public_url: string;
  connect: { mcp_url: string; exe: string; claude_desktop: unknown; claude_code: string; http_header: string };
};
export type StorySummary = {
  id: number;
  title: string;
  note: string;
  purpose: string;
  count: number;
  outputs: number;
  cover: number | null;
  first_taken: string | null;
  last_taken: string | null;
  created_at: string;
  updated_at: string;
};
export type Output = {
  id: number;
  story_id: number | null;
  kind: string;
  title: string;
  content: string;
  source: string;
  model: string | null;
  created_at: string;
};
export type Facts = {
  id: number;
  kind: string;
  taken: string | null;
  date_guessed: boolean;
  lat: number | null;
  lon: number | null;
  camera: string | null;
  lens: string | null;
  exposure: string | null;
  file: string | null;
  folder: string | null;
  tags: string[];
  caption: string;
  duration_s: number | null;
};
export type Story = {
  id: number;
  title: string;
  note: string;
  purpose: string;
  platforms: string[];
  created_at: string;
  updated_at: string;
  obsidian_path: string | null;
  assets: { id: number; caption: string }[];
  outputs: Output[];
};
export type Memory = { id: number; topic: string; content: string; source: string; story_id: number | null; created_at: string };
export type Presets = {
  purposes: { key: string; label: string; instructions: string }[];
  platforms: { key: string; label: string; description: string }[];
};

async function req<T>(url: string, init?: RequestInit & { json?: unknown }): Promise<T> {
  const opts: RequestInit = { ...init };
  if (init?.json !== undefined) {
    opts.headers = { 'content-type': 'application/json' };
    opts.body = JSON.stringify(init.json);
  }
  const r = await fetch(url, opts);
  const body = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error((body as any).error ?? r.statusText);
  return body as T;
}

export const ai = {
  settings: () => req<AiSettings>('/api/ai/settings'),
  saveSettings: (patch: Partial<Omit<AiSettings, 'provider'>> & { provider?: Partial<Provider> }) =>
    req<AiSettings>('/api/ai/settings', { method: 'PUT', json: patch }),
  newToken: () => req<AiSettings>('/api/ai/settings/token', { method: 'POST' }),
  testProvider: () => req<{ reply: string; model: string; ms: number }>('/api/ai/settings/test', { method: 'POST' }),
  presets: () => req<Presets>('/api/ai/presets'),
  stories: () => req<StorySummary[]>('/api/ai/stories'),
  createStory: (b: { title?: string; note?: string; purpose?: string; platforms?: string[]; asset_ids: number[] }) =>
    req<{ id: number }>('/api/ai/stories', { method: 'POST', json: b }),
  story: (id: number) => req<{ story: Story; facts: Facts[] }>(`/api/ai/stories/${id}`),
  updateStory: (
    id: number,
    p: Partial<{ title: string; note: string; purpose: string; platforms: string[]; captions: Record<number, string>; remove_assets: number[]; add_assets: number[] }>
  ) => req(`/api/ai/stories/${id}`, { method: 'PATCH', json: p }),
  deleteStory: (id: number) => req(`/api/ai/stories/${id}`, { method: 'DELETE' }),
  prompt: (id: number, extra = '') =>
    req<{ prompt: string; images: boolean; asset_ids: number[] }>(`/api/ai/stories/${id}/prompt?extra=${encodeURIComponent(extra)}`),
  generate: (id: number, extra = '') =>
    req<{ id: number; content: string; model: string }>(`/api/ai/stories/${id}/generate`, { method: 'POST', json: { extra } }),
  addOutput: (id: number, o: { kind: string; title: string; content: string }) =>
    req<{ id: number }>(`/api/ai/stories/${id}/outputs`, { method: 'POST', json: o }),
  updateOutput: (id: number, o: { title?: string; content?: string }) => req(`/api/ai/outputs/${id}`, { method: 'PATCH', json: o }),
  deleteOutput: (id: number) => req(`/api/ai/outputs/${id}`, { method: 'DELETE' }),
  obsidian: (id: number) => req<{ note: string; images: number }>(`/api/ai/stories/${id}/obsidian`, { method: 'POST' }),
  memories: () => req<Memory[]>('/api/ai/memories'),
  addMemory: (m: { topic: string; content: string }) => req<{ id: number }>('/api/ai/memories', { method: 'POST', json: m }),
  updateMemory: (id: number, m: { topic?: string; content?: string }) => req(`/api/ai/memories/${id}`, { method: 'PATCH', json: m }),
  deleteMemory: (id: number) => req(`/api/ai/memories/${id}`, { method: 'DELETE' }),
  overview: (q = '') => req<{ markdown: string; data: any }>(`/api/ai/overview?${q}`)
};

export const aiImageUrl = (id: number, edge?: number) => `/api/ai/assets/${id}/image${edge ? `?edge=${edge}` : ''}`;
// The shared helper adds the thumbnail epoch, so remade thumbnails replace the browser's copies.
export { thumbUrl as thumb } from '../api';

export const purposeLabel: Record<string, string> = {
  social: '多平台文案',
  memoir: '回忆录',
  profile: '用户画像',
  free: '自由提问'
};

export async function copyText(t: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(t);
    return true;
  } catch {
    // Non-secure origins (LAN access over http) have no clipboard API.
    const ta = document.createElement('textarea');
    ta.value = t;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand('copy');
    ta.remove();
    return ok;
  }
}

export function span(a: string | null, b: string | null): string {
  if (!a) return '';
  const x = a.slice(0, 10);
  const y = (b ?? a).slice(0, 10);
  return x === y ? x : `${x} – ${y}`;
}

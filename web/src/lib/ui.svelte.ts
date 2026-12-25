// Device and preference state shared by the whole UI.
import { browser } from '$app/environment';

type Theme = 'system' | 'dark' | 'light';

export function stored<T>(key: string, fallback: T): T {
  if (!browser) return fallback;
  try {
    const v = localStorage.getItem('alight.' + key);
    return v === null ? fallback : (JSON.parse(v) as T);
  } catch {
    return fallback;
  }
}
export function save(key: string, v: unknown) {
  if (browser) localStorage.setItem('alight.' + key, JSON.stringify(v));
}

export const ui = $state({
  /** Phone-sized layout: bottom tabs, sheets instead of popovers. */
  compact: false,
  /** Primary input is touch (no hover). */
  touch: false,
  theme: stored<Theme>('theme', 'system'),
  /** Target row height of the photo grid, per layout. */
  rowDesktop: stored('rowDesktop', 200),
  rowCompact: stored('rowCompact', 118),
  sidebarCollapsed: stored('sidebar', false),
  /** Hide bottom tabs while something (selection bar, viewer) owns the bottom edge. */
  chromeHidden: false,
  /** Resolved theme. */
  dark: true
});

export const rowHeight = {
  get: () => (ui.compact ? ui.rowCompact : ui.rowDesktop),
  set(h: number) {
    const v = Math.round(Math.min(ui.compact ? 260 : 420, Math.max(ui.compact ? 64 : 96, h)));
    if (ui.compact) {
      ui.rowCompact = v;
      save('rowCompact', v);
    } else {
      ui.rowDesktop = v;
      save('rowDesktop', v);
    }
  }
};

export function setTheme(t: Theme) {
  ui.theme = t;
  save('theme', t);
  applyTheme();
}
export function applyTheme() {
  if (!browser) return;
  const dark = ui.theme === 'dark' || (ui.theme === 'system' && !matchMedia('(prefers-color-scheme: light)').matches);
  ui.dark = dark;
  document.documentElement.dataset.theme = dark ? 'dark' : 'light';
  document.querySelector('meta[name=theme-color]')?.setAttribute('content', dark ? '#0d0e11' : '#f6f5f2');
}

export function initUi() {
  const mq = (q: string, f: (m: boolean) => void) => {
    const m = matchMedia(q);
    f(m.matches);
    m.addEventListener('change', (e) => f(e.matches));
  };
  mq('(max-width: 760px)', (m) => (ui.compact = m));
  mq('(pointer: coarse)', (m) => (ui.touch = m));
  mq('(prefers-color-scheme: light)', () => applyTheme());
  applyTheme();
}

// Toasts: short confirmations ("已复制路径") and errors.
export const toasts = $state<{ id: number; text: string; kind: 'info' | 'error' }[]>([]);
let tid = 0;
export function toast(text: string, kind: 'info' | 'error' = 'info') {
  const id = ++tid;
  toasts.push({ id, text, kind });
  // Long enough to read: a sentence or two stays up longer than a few words.
  const ms = Math.min(10000, Math.max(kind === 'error' ? 5000 : 2200, text.length * 140));
  setTimeout(() => {
    const i = toasts.findIndex((t) => t.id === id);
    if (i >= 0) toasts.splice(i, 1);
  }, ms);
}

export async function copyText(text: string, what = '内容') {
  try {
    await navigator.clipboard.writeText(text);
    toast(`已复制${what}`);
  } catch {
    // Clipboard API needs a secure context; LAN http on phones falls back to a hidden textarea.
    const t = document.createElement('textarea');
    t.value = text;
    t.style.position = 'fixed';
    t.style.opacity = '0';
    document.body.appendChild(t);
    t.select();
    const ok = document.execCommand('copy');
    t.remove();
    toast(ok ? `已复制${what}` : '无法访问剪贴板', ok ? 'info' : 'error');
  }
}

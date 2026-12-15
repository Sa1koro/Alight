// Multi-selection of assets, shared by the grid, the selection bar and keyboard shortcuts.
import { SvelteSet } from 'svelte/reactivity';
import type { Section } from './gallery-layout';

export class Selection {
  ids = new SvelteSet<number>();
  /** Last clicked id, for Shift-range selection. */
  anchor: number | null = null;
  private pendingRange = $state<symbol | null>(null);

  get loadingRange() {
    return this.pendingRange !== null;
  }
  cancelRange() {
    this.pendingRange = null;
  }

  get size() {
    return this.ids.size;
  }
  get active() {
    return this.ids.size > 0;
  }
  has(id: number) {
    return this.ids.has(id);
  }
  toggle(id: number) {
    this.cancelRange();
    if (this.ids.has(id)) this.ids.delete(id);
    else this.ids.add(id);
    this.anchor = id;
  }
  set(ids: Iterable<number>, on: boolean) {
    this.cancelRange();
    for (const id of ids) on ? this.ids.add(id) : this.ids.delete(id);
  }
  /** Replace the selection in one go (rubber band / drag-select preview). */
  replace(ids: Iterable<number>) {
    this.cancelRange();
    const next = new Set(ids);
    for (const id of [...this.ids]) if (!next.has(id)) this.ids.delete(id);
    for (const id of next) if (!this.ids.has(id)) this.ids.add(id);
  }
  /** Commit a Shift selection only after every intervening month/page has loaded. */
  async range(id: number, getSections: () => Section[], load?: (si: number) => Promise<void>) {
    const anchor = this.anchor;
    if (anchor === null) return this.toggle(id);
    const initial = getSections();
    const find = (target: number) => initial.findIndex((s) => s.items?.some((a) => a.id === target));
    const start = find(anchor);
    const end = find(id);
    if (start < 0 || end < 0) return this.toggle(id);

    const first = Math.min(start, end);
    const last = Math.max(start, end);
    const request = Symbol();
    this.pendingRange = request;
    try {
      const missing: number[] = [];
      for (let i = first; i <= last; i++) if (!initial[i].items) missing.push(i);
      // Bound parallel reads even when the scrubber skipped years of photos.
      for (let i = 0; i < missing.length; i += 4) {
        await Promise.all(missing.slice(i, i + 4).map((si) => load?.(si)));
        if (this.pendingRange !== request) return;
      }
      const sections = getSections();
      const order: number[] = [];
      for (let i = first; i <= last; i++) {
        const section = sections[i];
        if (!section?.items || section.key !== initial[i].key || section.items.length !== initial[i].count) {
          throw new Error('未能加载完整区间，请重新连续选择');
        }
        for (const item of section.items) order.push(item.id);
      }
      const a = order.indexOf(anchor);
      const b = order.indexOf(id);
      if (a < 0 || b < 0) throw new Error('素材列表已变化，请重新连续选择');
      this.set(order.slice(Math.min(a, b), Math.max(a, b) + 1), true);
      this.anchor = id;
    } catch (e) {
      if (this.pendingRange === request) throw e;
    } finally {
      if (this.pendingRange === request) this.cancelRange();
    }
  }
  /** Only call after refreshing all previously loaded sections. */
  retain(ids: number[]) {
    this.cancelRange();
    if (!this.active) return;
    const available = new Set(ids);
    for (const id of this.ids) if (!available.has(id)) this.ids.delete(id);
    if (this.anchor !== null && !available.has(this.anchor)) this.anchor = null;
  }
  allOf(ids: number[]) {
    return ids.length > 0 && ids.every((i) => this.ids.has(i));
  }
  clear() {
    this.cancelRange();
    this.ids.clear();
    this.anchor = null;
  }
  list() {
    return [...this.ids];
  }
}

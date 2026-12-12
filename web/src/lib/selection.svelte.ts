// Multi-selection of assets, shared by the grid, the selection bar and keyboard shortcuts.
import { SvelteSet } from 'svelte/reactivity';

export class Selection {
  ids = new SvelteSet<number>();
  /** Last clicked id, for Shift-range selection. */
  anchor: number | null = null;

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
    if (this.ids.has(id)) this.ids.delete(id);
    else this.ids.add(id);
    this.anchor = id;
  }
  set(ids: Iterable<number>, on: boolean) {
    for (const id of ids) on ? this.ids.add(id) : this.ids.delete(id);
  }
  /** Replace the selection in one go (rubber band / drag-select preview). */
  replace(ids: Iterable<number>) {
    const next = new Set(ids);
    for (const id of [...this.ids]) if (!next.has(id)) this.ids.delete(id);
    for (const id of next) if (!this.ids.has(id)) this.ids.add(id);
  }
  /** Shift-click: select everything between the anchor and `id` in display order. */
  range(id: number, order: number[]) {
    const a = this.anchor === null ? -1 : order.indexOf(this.anchor);
    const b = order.indexOf(id);
    if (a < 0 || b < 0) return this.toggle(id);
    for (const x of order.slice(Math.min(a, b), Math.max(a, b) + 1)) this.ids.add(x);
    this.anchor = id;
  }
  allOf(ids: number[]) {
    return ids.length > 0 && ids.every((i) => this.ids.has(i));
  }
  clear() {
    this.ids.clear();
    this.anchor = null;
  }
  list() {
    return [...this.ids];
  }
}

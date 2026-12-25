// Layout for the virtualised photo grid: sections (months, pages) -> positioned blocks and tiles.
// Everything is computed from data, so hit-testing (rubber band, drag-select) needs no DOM queries.
import type { TimelineAsset } from './api';

export type Section = {
  key: string;
  title?: string;
  subtitle?: string;
  count: number;
  /** null = not loaded yet; rendered as a placeholder of estimated height. */
  items: TimelineAsset[] | null;
  /** Goes on from the section above: no header of its own. */
  cont?: boolean;
};

export type PlacedTile = { a: TimelineAsset; x: number; y: number; w: number; h: number; i: number };
export type DayGroup = { day: string; x: number; w: number; ids: number[] };

export type Block =
  | { kind: 'section'; si: number; top: number; h: number; ids: number[] }
  | { kind: 'day'; si: number; top: number; h: number; groups: DayGroup[] }
  | { kind: 'row'; si: number; top: number; h: number; tiles: PlacedTile[] }
  | { kind: 'placeholder'; si: number; top: number; h: number };

export type Layout = {
  blocks: Block[];
  height: number;
  /** Top and height of every section. */
  secTop: number[];
  secH: number[];
  /** Loaded asset ids in display order (viewer list, shift-range). */
  order: number[];
  /** id -> tile, for the tiles laid out. */
  tiles: PlacedTile[];
};

export type LayoutOpts = {
  width: number;
  rowH: number;
  gap: number;
  top: number;
  groupByDay: boolean;
  sectionHeader: boolean;
  sectionH: number;
  dayH: number;
};

const ratio = (a: TimelineAsset) => {
  const r = a.w && a.h ? a.w / a.h : 1;
  return Math.min(Math.max(r, 0.5), 2.6);
};

/** Justified rows; the last row keeps the target height and is not stretched. */
function justify(items: TimelineAsset[], width: number, target: number, gap: number) {
  const rows: { items: TimelineAsset[]; h: number; full: boolean }[] = [];
  let row: TimelineAsset[] = [];
  let sum = 0;
  for (const a of items) {
    row.push(a);
    sum += ratio(a);
    if (sum * target + gap * (row.length - 1) >= width) {
      const h = (width - gap * (row.length - 1)) / sum;
      rows.push({ items: row, h, full: true });
      row = [];
      sum = 0;
    }
  }
  if (row.length) rows.push({ items: row, h: target, full: false });
  return rows;
}

function dayKey(a: TimelineAsset) {
  return a.taken?.slice(0, 10) ?? '';
}

export function estimateHeight(count: number, o: LayoutOpts, header = o.sectionHeader) {
  const perRow = Math.max(1, o.width / (o.rowH * 1.25));
  const rows = Math.ceil(count / perRow);
  const days = o.groupByDay ? Math.min(rows, Math.ceil(count / 12)) : 0;
  return (header ? o.sectionH : 0) + rows * (o.rowH + o.gap) + days * o.dayH;
}

export function layout(sections: Section[], o: LayoutOpts): Layout {
  const blocks: Block[] = [];
  const secTop: number[] = [];
  const secH: number[] = [];
  const order: number[] = [];
  const tiles: PlacedTile[] = [];
  let y = o.top;
  const W = Math.max(60, o.width);

  sections.forEach((s, si) => {
    secTop.push(y);
    const start = y;
    if (!s.items) {
      const h = estimateHeight(s.count, o, o.sectionHeader && !s.cont);
      blocks.push({ kind: 'placeholder', si, top: y, h });
      y += h;
      secH.push(h);
      return;
    }
    if (o.sectionHeader && !s.cont) {
      blocks.push({ kind: 'section', si, top: y, h: o.sectionH, ids: s.items.map((a) => a.id) });
      y += o.sectionH;
    }
    const placeRow = (items: TimelineAsset[], h: number, x0: number, top: number) => {
      const out: PlacedTile[] = [];
      let x = x0;
      for (const a of items) {
        const w = ratio(a) * h;
        const t = { a, x, y: top, w, h, i: order.length };
        order.push(a.id);
        out.push(t);
        tiles.push(t);
        x += w + o.gap;
      }
      return out;
    };

    if (!o.groupByDay) {
      for (const r of justify(s.items, W, o.rowH, o.gap)) {
        blocks.push({ kind: 'row', si, top: y, h: r.h, tiles: placeRow(r.items, r.h, 0, y) });
        y += r.h + o.gap;
      }
    } else {
      // Split into days; short days (one partial row) are packed side by side on a shared line.
      const days: { day: string; items: TimelineAsset[] }[] = [];
      for (const a of s.items) {
        const d = dayKey(a);
        if (days.at(-1)?.day !== d) days.push({ day: d, items: [] });
        days.at(-1)!.items.push(a);
      }
      const groupGap = 18;
      let line: { groups: { day: string; items: TimelineAsset[]; w: number }[]; used: number } | null = null;
      const flush = () => {
        if (!line) return;
        const header: DayGroup[] = [];
        const rowTiles: PlacedTile[] = [];
        let x = 0;
        const top = y + o.dayH;
        for (const g of line.groups) {
          const placed = placeRow(g.items, o.rowH, x, top);
          header.push({ day: g.day, x, w: g.w, ids: g.items.map((a) => a.id) });
          rowTiles.push(...placed);
          x += g.w + groupGap;
        }
        blocks.push({ kind: 'day', si, top: y, h: o.dayH, groups: header });
        blocks.push({ kind: 'row', si, top, h: o.rowH, tiles: rowTiles });
        y = top + o.rowH + o.gap;
        line = null;
      };
      for (const d of days) {
        const rows = justify(d.items, W, o.rowH, o.gap);
        if (rows.length === 1 && !rows[0].full) {
          const w = d.items.reduce((n, a) => n + ratio(a) * o.rowH, 0) + o.gap * (d.items.length - 1);
          if (line && line.used + groupGap + w <= W) {
            line.groups.push({ ...d, w });
            line.used += groupGap + w;
            continue;
          }
          flush();
          line = { groups: [{ ...d, w }], used: w };
          continue;
        }
        flush();
        blocks.push({ kind: 'day', si, top: y, h: o.dayH, groups: [{ day: d.day, x: 0, w: W, ids: d.items.map((a) => a.id) }] });
        y += o.dayH;
        for (const r of rows) {
          blocks.push({ kind: 'row', si, top: y, h: r.h, tiles: placeRow(r.items, r.h, 0, y) });
          y += r.h + o.gap;
        }
      }
      flush();
    }
    y += 8;
    secH.push(y - start);
  });
  return { blocks, height: y, secTop, secH, order, tiles };
}

/** Index of the last block whose top is <= y. */
export function blockAt(blocks: Block[], y: number) {
  let lo = 0;
  let hi = blocks.length - 1;
  let ans = 0;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (blocks[mid].top <= y) {
      ans = mid;
      lo = mid + 1;
    } else hi = mid - 1;
  }
  return ans;
}

/** Blocks overlapping [y0, y1]. */
export function visibleBlocks(blocks: Block[], y0: number, y1: number) {
  if (!blocks.length) return [];
  let i = blockAt(blocks, y0);
  const out: Block[] = [];
  for (; i < blocks.length && blocks[i].top <= y1; i++) if (blocks[i].top + blocks[i].h >= y0) out.push(blocks[i]);
  return out;
}

/** Tile under a content-space point, if any. */
export function tileAt(l: Layout, x: number, y: number): PlacedTile | null {
  const b = l.blocks[blockAt(l.blocks, y)];
  if (!b || b.kind !== 'row' || y > b.top + b.h) return null;
  return b.tiles.find((t) => x >= t.x && x <= t.x + t.w) ?? null;
}

/** Section index at a content-space y. */
export function sectionAt(l: Layout, y: number) {
  let lo = 0;
  let hi = l.secTop.length - 1;
  let ans = 0;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (l.secTop[mid] <= y) {
      ans = mid;
      lo = mid + 1;
    } else hi = mid - 1;
  }
  return ans;
}

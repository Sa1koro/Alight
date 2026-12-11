import type { TimelineAsset } from './api';

export type Tile = { a: TimelineAsset; w: number; h: number };

/** Google-Photos style justified rows: every row fills the width at roughly `target` height. */
export function justify(items: TimelineAsset[], width: number, target = 180, gap = 4): Tile[][] {
  const rows: Tile[][] = [];
  let row: TimelineAsset[] = [];
  let sum = 0;
  const ratio = (a: TimelineAsset) => {
    const r = a.w && a.h ? a.w / a.h : 1;
    return Math.min(Math.max(r, 0.4), 3.2);
  };
  for (const a of items) {
    row.push(a);
    sum += ratio(a);
    const natural = sum * target + gap * (row.length - 1);
    if (natural >= width) {
      const h = (width - gap * (row.length - 1)) / sum;
      rows.push(row.map((x) => ({ a: x, w: ratio(x) * h, h })));
      row = [];
      sum = 0;
    }
  }
  if (row.length) rows.push(row.map((x) => ({ a: x, w: ratio(x) * target, h: target })));
  return rows;
}

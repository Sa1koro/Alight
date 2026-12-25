// Geometry of the picture editor. Rectangles are fractions of the turned picture, as in the library:
// mirror, then quarter turns, then straightening around the centre of a frame that keeps its size.

export type PictureEdit = {
  mirror: boolean;
  /** Quarter turns clockwise, 0..3. */
  turn: number;
  /** Degrees clockwise. */
  angle: number;
  /** Left, top, width, height. */
  crop: [number, number, number, number];
};
export type Size = { w: number; h: number };
export type Rect = { x: number; y: number; w: number; h: number };
/** Which sides a drag moves: -1 left/top, 1 right/bottom, 0 neither. */
export type Handle = { dx: -1 | 0 | 1; dy: -1 | 0 | 1 };

export const WHOLE: Rect = { x: 0, y: 0, w: 1, h: 1 };
const MIN = 0.03;
const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

export const turned = (s: Size, turn: number): Size => (turn % 2 ? { w: s.h, h: s.w } : s);

/** Size of the edited picture. */
export function editedSize(s: Size, e: PictureEdit | null | undefined): Size {
  if (!e) return s;
  const t = turned(s, e.turn);
  return { w: Math.max(1, Math.round(t.w * e.crop[2])), h: Math.max(1, Math.round(t.h * e.crop[3])) };
}

/** Whether every corner lies on the picture, which is rotated by `angle` inside its frame. */
export function fits(r: Rect, s: Size, angle: number): boolean {
  const e = 1e-6;
  if (r.x < -e || r.y < -e || r.x + r.w > 1 + e || r.y + r.h > 1 + e) return false;
  const rad = (angle * Math.PI) / 180;
  const [sin, cos] = [Math.sin(rad), Math.cos(rad)];
  for (const cx of [r.x, r.x + r.w])
    for (const cy of [r.y, r.y + r.h]) {
      const x = (cx - 0.5) * s.w;
      const y = (cy - 0.5) * s.h;
      if (Math.abs(x * cos + y * sin) > s.w * (0.5 + e) || Math.abs(y * cos - x * sin) > s.h * (0.5 + e)) return false;
    }
  return true;
}

/** The last step between `from`, which fits, and `to` that still fits. */
function towards(from: Rect, to: Rect, ok: (r: Rect) => boolean): Rect {
  if (ok(to)) return to;
  const at = (k: number): Rect => ({
    x: from.x + (to.x - from.x) * k,
    y: from.y + (to.y - from.y) * k,
    w: from.w + (to.w - from.w) * k,
    h: from.h + (to.h - from.h) * k
  });
  let lo = 0;
  let hi = 1;
  for (let i = 0; i < 24; i++) {
    const mid = (lo + hi) / 2;
    if (ok(at(mid))) lo = mid;
    else hi = mid;
  }
  return at(lo);
}

/** `want`, made smaller around its centre (and moved inwards if need be) until it lies on the picture. */
export function settle(want: Rect, s: Size, angle: number): Rect {
  const ok = (r: Rect) => fits(r, s, angle);
  const dot = (r: Rect): Rect => ({ x: r.x + r.w / 2, y: r.y + r.h / 2, w: 0, h: 0 });
  // The centre itself, with room for the smallest rectangle of this shape.
  const small = Math.min(1, MIN / Math.min(want.w, want.h));
  const seed = (c: Rect): Rect => ({ x: c.x - (want.w * small) / 2, y: c.y - (want.h * small) / 2, w: want.w * small, h: want.h * small });
  const start = towards(seed({ x: 0.5, y: 0.5, w: 0, h: 0 }), seed(dot(want)), ok);
  const c = dot(start);
  return towards(start, { x: c.x - want.w / 2, y: c.y - want.h / 2, w: want.w, h: want.h }, ok);
}

/** Move by a fraction of the frame, sliding along the sides that stop it. */
export function move(r: Rect, dx: number, dy: number, s: Size, angle: number): Rect {
  const ok = (q: Rect) => fits(q, s, angle);
  const a = towards(r, { ...r, x: r.x + dx }, ok);
  return towards(a, { ...a, y: a.y + dy }, ok);
}

/** Drag a side or corner. `ratio` is width / height in pixels, or null for a free shape. */
export function resize(r: Rect, handle: Handle, dx: number, dy: number, s: Size, angle: number, ratio: number | null): Rect {
  let w = clamp(r.w + handle.dx * dx, MIN, 1);
  let h = clamp(r.h + handle.dy * dy, MIN, 1);
  if (ratio) {
    const k = (ratio * s.h) / s.w; // w / h in fractions
    if (!handle.dy || (handle.dx && Math.abs(w - r.w) >= Math.abs(h - r.h) * k)) h = w / k;
    else w = h * k;
    const grow = Math.max(1, MIN / w, MIN / h);
    w *= grow;
    h *= grow;
  }
  const to: Rect = {
    x: handle.dx < 0 ? r.x + r.w - w : handle.dx > 0 ? r.x : r.x + (r.w - w) / 2,
    y: handle.dy < 0 ? r.y + r.h - h : handle.dy > 0 ? r.y : r.y + (r.h - h) / 2,
    w,
    h
  };
  return towards(r, to, (q) => fits(q, s, angle));
}

/** The largest rectangle of this shape around the middle of `r`. */
export function shaped(r: Rect, ratio: number, s: Size, angle: number): Rect {
  const k = (ratio * s.h) / s.w;
  const w = Math.min(1, k);
  const h = w / k;
  const c = { x: clamp(r.x + r.w / 2, w / 2, 1 - w / 2), y: clamp(r.y + r.h / 2, h / 2, 1 - h / 2) };
  return settle({ x: c.x - w / 2, y: c.y - h / 2, w, h }, s, angle);
}

/** Turn the visible result a quarter clockwise. */
export const turnRect = (r: Rect): Rect => ({ x: 1 - r.y - r.h, y: r.x, w: r.h, h: r.w });
/** Swap left and right of the visible result. */
export const flipRect = (r: Rect): Rect => ({ ...r, x: 1 - r.x - r.w });

<script lang="ts">
  // Virtualised, justified photo grid with day grouping, selection (click, Shift/Ctrl, rubber band,
  // long-press + drag on touch), pinch / Ctrl+wheel zoom and a date scrubber. Only blocks near the
  // viewport are in the DOM, so it stays smooth with hundreds of thousands of items.
  import type { Snippet } from 'svelte';
  import { onDestroy, untrack } from 'svelte';
  import { thumbUrl, fmtDuration } from './api';
  import { layout as computeLayout, visibleBlocks, blockAt, tileAt, sectionAt, type Section, type Layout, type PlacedTile } from './gallery-layout';
  import type { Selection } from './selection.svelte';
  import { ui, rowHeight, toast } from './ui.svelte';
  import Scrubber from './Scrubber.svelte';
  import Check from '@lucide/svelte/icons/check';
  import Play from '@lucide/svelte/icons/play';
  import Heart from '@lucide/svelte/icons/heart';
  import CloudOff from '@lucide/svelte/icons/hard-drive-download';
  import CircleHelp from '@lucide/svelte/icons/clock-alert';

  let {
    sections,
    groupByDay = true,
    sectionHeader = true,
    selection,
    onneed,
    onopen,
    oncontext,
    header,
    footer,
    scrubber = false,
    fixedRow,
    zoomable = true,
    scrollTop = $bindable(0),
    scroller = $bindable()
  }: {
    sections: Section[];
    groupByDay?: boolean;
    sectionHeader?: boolean;
    selection?: Selection;
    onneed?: (si: number) => Promise<void>;
    onopen: (id: number, order: number[]) => void;
    oncontext?: (id: number, x: number, y: number) => void;
    header?: Snippet;
    footer?: Snippet;
    scrubber?: boolean;
    fixedRow?: number;
    zoomable?: boolean;
    scrollTop?: number;
    scroller?: HTMLDivElement;
  } = $props();

  let viewW = $state(0);
  let viewH = $state(0);
  let headH = $state(0);
  const pad = $derived(ui.compact ? 4 : 30);
  const gutter = $derived(scrubber && !ui.compact ? 56 : 0);
  const rowH = $derived(fixedRow ?? rowHeight.get());

  const lay: Layout = $derived(
    computeLayout(sections, {
      width: viewW - pad * 2 - gutter,
      rowH,
      gap: ui.compact ? 2 : 4,
      top: headH,
      groupByDay,
      sectionHeader,
      sectionH: ui.compact ? 52 : 64,
      dayH: ui.compact ? 34 : 38
    })
  );

  // ---- scroll position and anchoring ----
  let prev: Layout | null = null;
  let prevSections: Section[] = [];
  let anchor: { key: string; ratio: number } | null = null;
  $effect.pre(() => {
    lay;
    untrack(() => {
      if (!prev || !scroller || scroller.scrollTop <= 0) return (anchor = null);
      const y = scroller.scrollTop + 1;
      const si = sectionAt(prev, y);
      const h = prev.secH[si] || 1;
      if (prevSections[si]) anchor = { key: prevSections[si].key, ratio: (y - prev.secTop[si]) / h };
    });
  });
  $effect(() => {
    const l = lay;
    untrack(() => {
      const si = anchor ? sections.findIndex((s) => s.key === anchor?.key) : -1;
      if (anchor && scroller && si >= 0) {
        const y = l.secTop[si] + anchor.ratio * l.secH[si] - 1;
        if (Math.abs(y - scroller.scrollTop) > 1) scroller.scrollTop = y;
      }
      anchor = null;
      prev = l;
      prevSections = sections;
    });
  });

  let raf = 0;
  function onscroll() {
    if (raf) return;
    raf = requestAnimationFrame(() => {
      raf = 0;
      scrollTop = scroller?.scrollTop ?? 0;
    });
  }
  // Restore a saved position once the content is tall enough.
  $effect(() => {
    if (scroller && lay.height > scrollTop && Math.abs(scroller.scrollTop - scrollTop) > 2 && !restored) {
      scroller.scrollTop = scrollTop;
      restored = true;
    }
  });
  let restored = false;

  // ---- jumping to a day or a photo ----
  let flashId = $state<number | null>(null);
  let flashTimer: ReturnType<typeof setTimeout>;
  /**
   * Scroll to a section, to a day inside it, or to one photo (which then flashes briefly).
   * Returns false when the target is not laid out yet, e.g. its section has not been loaded.
   */
  export function reveal(target: { si?: number; day?: string; id?: number }): boolean {
    if (!scroller) return false;
    const l = lay;
    const tile = target.id !== undefined ? l.tiles.find((t) => t.a.id === target.id) : undefined;
    const si = target.si ?? (tile ? sectionAt(l, tile.y) : undefined);
    let y: number | null = null;
    if (target.day !== undefined && si !== undefined && si < l.secTop.length) {
      for (let i = blockAt(l.blocks, l.secTop[si]); i < l.blocks.length && l.blocks[i].si <= si; i++) {
        const b = l.blocks[i];
        if (b.kind === 'day' && b.si === si && b.groups.some((g) => g.day === target.day)) {
          y = b.top - 6;
          break;
        }
      }
    }
    if (tile) {
      // Keep the day header on top when the photo fits under it; otherwise bring the photo itself into view.
      if (y === null || tile.y + tile.h > y + viewH - 24) y = tile.y - Math.max(48, (viewH - tile.h) / 3);
      flashId = tile.a.id;
      clearTimeout(flashTimer);
      flashTimer = setTimeout(() => (flashId = null), 2400);
    } else if (y === null) {
      if (target.id !== undefined || target.day !== undefined || si === undefined || si >= l.secTop.length) return false;
      y = l.secTop[si];
    }
    scroller.scrollTop = Math.max(0, y);
    return true;
  }

  /**
   * Scroll to the next (1) or previous (-1) line of days. `false`: there is none; a number: that
   * section has to be loaded first.
   */
  export function stepDay(dir: 1 | -1): boolean | number {
    if (!scroller) return false;
    const y = scroller.scrollTop + 6;
    const { blocks } = lay;
    const found = (b: (typeof blocks)[number]) => {
      if (b.kind === 'placeholder') return b.si;
      scroller!.scrollTop = Math.max(0, b.top - 6);
      return true;
    };
    const stop = (b: (typeof blocks)[number]) => b.kind === 'day' || b.kind === 'placeholder';
    if (dir > 0) {
      for (const b of blocks) if (stop(b) && b.top > y + 2) return found(b);
    } else {
      for (let i = blocks.length - 1; i >= 0; i--) if (stop(blocks[i]) && blocks[i].top < y - 2) return found(blocks[i]);
    }
    return false;
  }
  /** The section at the top of the screen, and whether it is scrolled to its very start. */
  export function topSection(): { si: number; atStart: boolean } {
    const y = scroller?.scrollTop ?? 0;
    const si = sectionAt(lay, y + 8);
    return { si, atStart: y <= (lay.secTop[si] ?? 0) + 8 };
  }

  const overscan = $derived(Math.max(600, viewH));
  const shown = $derived(visibleBlocks(lay.blocks, scrollTop - overscan, scrollTop + viewH + overscan));

  // Ask the page to load sections whose placeholders are near the viewport.
  $effect(() => {
    for (const b of shown) {
      if (b.kind === 'placeholder') untrack(() => onneed?.(b.si).catch(() => {}));
    }
  });

  // ---- formatting ----
  const thisYear = new Date().getFullYear();
  function dayTitle(d: string) {
    if (!d) return '未知日期';
    const dt = new Date(d + 'T00:00:00');
    if (isNaN(+dt)) return d;
    const opts: Intl.DateTimeFormatOptions = ui.compact
      ? { month: 'numeric', day: 'numeric', weekday: 'short' }
      : { month: 'long', day: 'numeric', weekday: 'short' };
    if (dt.getFullYear() !== thisYear && !sectionHeader) opts.year = 'numeric';
    return dt.toLocaleDateString('zh-CN', opts);
  }

  // ---- selection and opening ----
  onDestroy(() => selection?.cancelRange());
  let suppressClick = false;
  function selectTile(id: number, shift: boolean) {
    if (!selection) return;
    if (shift && selection.active) {
      selection.range(id, () => sections, onneed).catch((e) => toast(String(e), 'error'));
    } else selection.toggle(id);
  }
  function tileClick(e: MouseEvent, t: PlacedTile) {
    if (suppressClick) {
      suppressClick = false;
      return;
    }
    if (selection && (e.ctrlKey || e.metaKey || selection.active)) return selectTile(t.a.id, e.shiftKey);
    onopen(t.a.id, lay.order);
  }
  function checkClick(e: MouseEvent, t: PlacedTile) {
    e.stopPropagation();
    selectTile(t.a.id, e.shiftKey);
  }
  function tileKey(e: KeyboardEvent, id: number) {
    if (e.target !== e.currentTarget || (e.key !== 'Enter' && e.key !== ' ')) return;
    e.preventDefault();
    if (e.repeat) return;
    if (selection && (e.key === ' ' || e.shiftKey || e.ctrlKey || e.metaKey)) selectTile(id, e.shiftKey);
    else if (e.key === 'Enter') onopen(id, lay.order);
  }
  function groupToggle(ids: number[]) {
    if (!selection) return;
    selection.set(ids, !selection.allOf(ids));
  }

  function contextMenu(e: MouseEvent, t: PlacedTile) {
    if (ui.touch || selection?.loadingRange) return e.preventDefault();
    if (!oncontext) return;
    e.preventDefault();
    oncontext(t.a.id, e.clientX, e.clientY);
  }

  // Content-space point from client coordinates.
  function contentPoint(cx: number, cy: number) {
    const r = scroller!.getBoundingClientRect();
    return { x: cx - r.left - pad, y: cy - r.top + scroller!.scrollTop };
  }

  // ---- mouse rubber band ----
  let band = $state<{ x0: number; y0: number; x1: number; y1: number } | null>(null);
  let bandBase: Set<number> = new Set();
  let bandStart: { x: number; y: number; cx: number; cy: number; additive: boolean } | null = null;
  let lastPointer = { cx: 0, cy: 0 };
  let autoScroll = 0;

  function pointerDown(e: PointerEvent) {
    if (e.pointerType !== 'mouse' || e.button !== 0 || !selection) return;
    if ((e.target as HTMLElement).closest('button, input, a, select, textarea')) return;
    const p = contentPoint(e.clientX, e.clientY);
    bandStart = { ...p, cx: e.clientX, cy: e.clientY, additive: e.ctrlKey || e.metaKey || e.shiftKey || selection.active };
    window.addEventListener('pointermove', pointerMove);
    window.addEventListener('pointerup', pointerUp, { once: true });
  }
  function pointerMove(e: PointerEvent) {
    if (!bandStart || !selection) return;
    lastPointer = { cx: e.clientX, cy: e.clientY };
    if (!band) {
      if (Math.hypot(e.clientX - bandStart.cx, e.clientY - bandStart.cy) < 8) return;
      bandBase = bandStart.additive ? new Set(selection.ids) : new Set();
      band = { x0: bandStart.x, y0: bandStart.y, x1: bandStart.x, y1: bandStart.y };
      document.body.style.userSelect = 'none';
      loopAutoScroll();
    }
    updateBand();
  }
  function updateBand() {
    if (!band || !selection) return;
    const p = contentPoint(lastPointer.cx, lastPointer.cy);
    band = { ...band, x1: p.x, y1: p.y };
    const x0 = Math.min(band.x0, band.x1), x1 = Math.max(band.x0, band.x1);
    const y0 = Math.min(band.y0, band.y1), y1 = Math.max(band.y0, band.y1);
    const hit = new Set(bandBase);
    for (const b of visibleBlocks(lay.blocks, y0, y1))
      if (b.kind === 'row')
        for (const t of b.tiles) if (t.x < x1 && t.x + t.w > x0 && t.y < y1 && t.y + t.h > y0) hit.add(t.a.id);
    selection.replace(hit);
  }
  function loopAutoScroll() {
    cancelAnimationFrame(autoScroll);
    const step = () => {
      if (!band || !scroller) return;
      const r = scroller.getBoundingClientRect();
      const edge = 60;
      let dy = 0;
      if (lastPointer.cy < r.top + edge) dy = -Math.min(30, (r.top + edge - lastPointer.cy) / 2);
      else if (lastPointer.cy > r.bottom - edge) dy = Math.min(30, (lastPointer.cy - (r.bottom - edge)) / 2);
      if (dy) {
        scroller.scrollTop += dy;
        updateBand();
      }
      autoScroll = requestAnimationFrame(step);
    };
    autoScroll = requestAnimationFrame(step);
  }
  function pointerUp() {
    window.removeEventListener('pointermove', pointerMove);
    cancelAnimationFrame(autoScroll);
    document.body.style.userSelect = '';
    if (band) {
      suppressClick = true;
      setTimeout(() => (suppressClick = false), 0);
    }
    band = null;
    bandStart = null;
  }

  // ---- touch: long-press to select, keep the finger down and drag to select a range ----
  let lp: { timer: ReturnType<typeof setTimeout>; x: number; y: number; tile: PlacedTile } | null = null;
  let drag: { from: number; on: boolean; base: Set<number> } | null = null;
  let pinch: { d: number; h: number } | null = null;
  let touchPoint = { cx: 0, cy: 0 };

  function touchStart(e: TouchEvent) {
    if (e.touches.length === 2 && zoomable && !fixedRow) {
      cancelLongPress();
      const [a, b] = [e.touches[0], e.touches[1]];
      pinch = { d: Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY), h: rowH };
      return;
    }
    if (e.touches.length !== 1 || !selection) return;
    const t0 = e.touches[0];
    const p = contentPoint(t0.clientX, t0.clientY);
    const tile = tileAt(lay, p.x, p.y);
    if (!tile) return;
    lp = {
      x: t0.clientX,
      y: t0.clientY,
      tile,
      timer: setTimeout(() => {
        if (!lp || !selection) return;
        const on = !selection.has(tile.a.id);
        drag = { from: tile.i, on, base: new Set(selection.ids) };
        selection.set([tile.a.id], on);
        selection.anchor = tile.a.id;
        suppressClick = true;
        navigator.vibrate?.(12);
        lp = null;
      }, 380)
    };
  }
  function cancelLongPress() {
    if (lp) clearTimeout(lp.timer);
    lp = null;
  }
  let pinchRaf = 0;
  function touchMove(e: TouchEvent) {
    if (pinch && e.touches.length === 2) {
      e.preventDefault();
      const [a, b] = [e.touches[0], e.touches[1]];
      const d = Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY);
      const target = pinch.h * (d / pinch.d);
      cancelAnimationFrame(pinchRaf);
      pinchRaf = requestAnimationFrame(() => rowHeight.set(target));
      return;
    }
    const t0 = e.touches[0];
    if (lp && Math.hypot(t0.clientX - lp.x, t0.clientY - lp.y) > 10) cancelLongPress();
    if (drag && selection) {
      e.preventDefault();
      touchPoint = { cx: t0.clientX, cy: t0.clientY };
      dragSelect();
      startDragScroll();
    }
  }
  function dragSelect() {
    if (!drag || !selection) return;
    const p = contentPoint(touchPoint.cx, touchPoint.cy);
    const t = tileAt(lay, p.x, p.y);
    if (!t) return;
    const lo = Math.min(drag.from, t.i), hi = Math.max(drag.from, t.i);
    const next = new Set(drag.base);
    for (const id of lay.order.slice(lo, hi + 1)) drag.on ? next.add(id) : next.delete(id);
    selection.replace(next);
  }
  let dragScroll = 0;
  function startDragScroll() {
    if (dragScroll) return;
    const step = () => {
      if (!drag || !scroller) return (dragScroll = 0);
      const r = scroller.getBoundingClientRect();
      const edge = 80;
      let dy = 0;
      if (touchPoint.cy < r.top + edge) dy = -Math.min(24, (r.top + edge - touchPoint.cy) / 3);
      else if (touchPoint.cy > r.bottom - edge) dy = Math.min(24, (touchPoint.cy - (r.bottom - edge)) / 3);
      if (dy) {
        scroller.scrollTop += dy;
        dragSelect();
      }
      dragScroll = requestAnimationFrame(step);
    };
    dragScroll = requestAnimationFrame(step);
  }
  function touchEnd(e: TouchEvent) {
    cancelLongPress();
    if (e.touches.length < 2) pinch = null;
    if (!e.touches.length) {
      if (drag) setTimeout(() => (suppressClick = false), 50);
      drag = null;
      cancelAnimationFrame(dragScroll);
      dragScroll = 0;
    }
  }

  // touchmove must be non-passive to stop scrolling during drag-select and pinch.
  function touchHandlers(node: HTMLElement) {
    node.addEventListener('touchstart', touchStart, { passive: true });
    node.addEventListener('touchmove', touchMove, { passive: false });
    node.addEventListener('touchend', touchEnd);
    node.addEventListener('touchcancel', touchEnd);
    return {
      destroy() {
        node.removeEventListener('touchstart', touchStart);
        node.removeEventListener('touchmove', touchMove);
        node.removeEventListener('touchend', touchEnd);
        node.removeEventListener('touchcancel', touchEnd);
      }
    };
  }

  // Ctrl + wheel (and trackpad pinch, which arrives as ctrl+wheel) zooms the grid.
  function wheel(node: HTMLElement) {
    const f = (e: WheelEvent) => {
      if (!e.ctrlKey || !zoomable || fixedRow) return;
      e.preventDefault();
      rowHeight.set(rowH * Math.exp(-e.deltaY * 0.004));
    };
    node.addEventListener('wheel', f, { passive: false });
    return { destroy: () => node.removeEventListener('wheel', f) };
  }

  const selecting = $derived(!!selection?.active);
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="scroller"
  class:selecting
  class:compact={ui.compact}
  bind:this={scroller}
  bind:clientWidth={viewW}
  bind:clientHeight={viewH}
  {onscroll}
  onpointerdown={pointerDown}
  use:touchHandlers
  use:wheel
>
  <div class="head" bind:clientHeight={headH}>{@render header?.()}</div>
  <div class="content" style:height="{lay.height - headH}px" style:margin-left="{pad}px" style:margin-right="{pad + gutter}px">
    {#each shown as b (b.kind + b.top)}
      {#if b.kind === 'section'}
        {@const s = sections[b.si]}
        <div class="shead" style:transform="translateY({b.top - headH}px)" style:height="{b.h}px">
          {#if selection}
            <button class="gcheck" class:on={selection.allOf(b.ids)} onclick={() => groupToggle(b.ids)} aria-label="选择这一组"><Check size={14} strokeWidth={3} /></button>
          {/if}
          <h2>{s.title}</h2>
          {#if s.subtitle}<span class="sub">{s.subtitle}</span>{/if}
        </div>
      {:else if b.kind === 'day'}
        {#each b.groups as g, gi (g.day + g.x)}
          {@const next = b.groups[gi + 1]}
          <!-- A day with one narrow picture: its label stops before the next day's label instead of running into it. -->
          <div
            class="ghead"
            style:transform="translate({g.x}px, {b.top - headH}px)"
            style:height="{b.h}px"
            style:max-width="{next ? Math.max(next.x - g.x - 10, 40) : Math.max(g.w, 160)}px"
            title={dayTitle(g.day)}
          >
            {#if selection}
              <button class="gcheck" class:on={selection.allOf(g.ids)} onclick={() => groupToggle(g.ids)} aria-label="选择这一天"><Check size={12} strokeWidth={3} /></button>
            {/if}
            <span>{dayTitle(g.day)}</span>
          </div>
        {/each}
      {:else if b.kind === 'row'}
        {#each b.tiles as t (t.a.id)}
          {@const a = t.a}
          {@const sel = !!selection?.has(a.id)}
          <div
            class="tile"
            class:sel
            class:flash={flashId === a.id}
            role="button"
            tabindex="0"
            style:transform="translate({t.x}px, {t.y - headH}px)"
            style:width="{t.w}px"
            style:height="{t.h}px"
            onclick={(e) => tileClick(e, t)}
            onkeydown={(e) => tileKey(e, a.id)}
            oncontextmenu={(e) => contextMenu(e, t)}
          >
            <div class="frame">
              {#if a.thumb}
                <img src={thumbUrl(a.id)} alt="" loading="lazy" decoding="async" draggable="false" onload={(e) => e.currentTarget.classList.add('ok')} />
              {/if}
            </div>
            <div class="shade"></div>
            <span class="badges">
              {#if a.favorite}<span class="b"><Heart size={12} fill="currentColor" /></span>{/if}
              {#if a.kind === 'video' || (a.kind === 'pano360' && a.duration_ms)}<span class="b"><Play size={10} fill="currentColor" />{fmtDuration(a.duration_ms)}</span>{/if}
              {#if a.kind === 'live'}<span class="b live">LIVE</span>{/if}
              {#if a.kind === 'pano360'}<span class="b">360°</span>{/if}
              {#if a.date_source === 'mtime'}<span class="b warn" title="时间来自文件修改时间，可能不准"><CircleHelp size={11} /></span>{/if}
              {#if !a.online}<span class="b off" title="所在硬盘未连接"><CloudOff size={11} /></span>{/if}
            </span>
            {#if selection}
              <button class="check" class:on={sel} onclick={(e) => checkClick(e, t)} aria-label="选择" tabindex="-1"><Check size={14} strokeWidth={3} /></button>
            {/if}
          </div>
        {/each}
      {:else}
        <div class="ph" style:transform="translateY({b.top - headH}px)" style:height="{b.h}px"></div>
      {/if}
    {/each}
    {#if band}
      {@const x = Math.min(band.x0, band.x1)}
      {@const y = Math.min(band.y0, band.y1)}
      <div class="band" style:transform="translate({x}px, {y - headH}px)" style:width="{Math.abs(band.x1 - band.x0)}px" style:height="{Math.abs(band.y1 - band.y0)}px"></div>
    {/if}
  </div>
  {@render footer?.()}
</div>
{#if scrubber && scroller && sections.length > 1}
  <Scrubber {sections} layout={lay} {scroller} {scrollTop} {viewH} />
{/if}

<style>
  .scroller { position: absolute; inset: 0; overflow-y: auto; overflow-x: hidden; overflow-anchor: none; contain: strict; touch-action: pan-y;
    -webkit-overflow-scrolling: touch; overscroll-behavior: contain; }
  .content { position: relative; }
  .shead, .ghead, .tile, .ph, .band { position: absolute; left: 0; top: 0; will-change: transform; }
  .shead { right: 0; display: flex; align-items: flex-end; gap: 10px; padding-bottom: 10px; }
  .shead h2 { font-size: 22px; font-weight: 650; margin: 0; letter-spacing: -0.02em; }
  .compact .shead h2 { font-size: 18px; padding-left: 8px; }
  .shead .sub { color: var(--muted); font-size: 13px; padding-bottom: 2px; }
  .ghead { display: flex; align-items: center; gap: 6px; font-size: 13px; font-weight: 550; color: var(--text); opacity: .85;
    white-space: nowrap; overflow: hidden; }
  .compact .ghead { font-size: 12.5px; padding-left: 8px; }
  .ghead span { overflow: hidden; text-overflow: ellipsis; }
  .gcheck { width: 20px; height: 20px; padding: 0; border-radius: 50%; border: 1.5px solid var(--muted); background: transparent;
    color: transparent; flex: none; opacity: 0; transition: opacity .15s; }
  .shead .gcheck { width: 24px; height: 24px; margin-bottom: 4px; }
  .shead:hover .gcheck, .ghead:hover .gcheck, .selecting .gcheck, .gcheck.on { opacity: 1; }
  .gcheck.on { background: var(--accent); border-color: var(--accent); color: var(--accent-text); }
  .scroller:not(.compact) .gcheck { position: absolute; left: -27px; }
  .scroller:not(.compact) .shead .gcheck { bottom: 14px; margin: 0; }
  .scroller:not(.compact) .ghead { overflow: visible; }
  .compact .gcheck { opacity: 0; width: 0; border-width: 0; margin: 0; }
  .compact.selecting .gcheck { opacity: 1; width: 20px; border-width: 1.5px; }

  .tile { cursor: pointer; border-radius: 3px; overflow: hidden; -webkit-touch-callout: none; user-select: none; -webkit-user-select: none;
    outline: none; }
  .compact .tile { border-radius: 0; }
  .frame { position: absolute; inset: 0; background: var(--panel-2); transition: transform .18s var(--ease), border-radius .18s; overflow: hidden; }
  .frame img { width: 100%; height: 100%; object-fit: cover; display: block; opacity: 0; transition: opacity .25s; }
  .frame :global(img.ok) { opacity: 1; }
  .shade { position: absolute; inset: 0; pointer-events: none; opacity: 0; transition: opacity .15s;
    background: linear-gradient(rgba(0,0,0,.45), rgba(0,0,0,0) 38%); }
  .tile:hover .shade, .selecting .shade { opacity: 1; }
  .tile:focus-visible { box-shadow: inset 0 0 0 2px var(--accent); }
  .tile.sel .frame { transform: scale(.86); border-radius: 8px; }
  .compact .tile.sel .frame { transform: scale(.82); }
  .tile.sel { background: var(--accent-soft); }
  /* The photo a jump landed on: a ring that fades out. */
  .tile.flash::after { content: ''; position: absolute; inset: 0; border: 3px solid var(--accent); border-radius: inherit; pointer-events: none;
    box-shadow: inset 0 0 0 1px rgba(0,0,0,.35); animation: flash 2.4s ease-out forwards; }
  @keyframes flash { 0% { opacity: 0; } 8%, 70% { opacity: 1; } 100% { opacity: 0; } }

  .check { position: absolute; top: 6px; left: 6px; width: 22px; height: 22px; padding: 0; border-radius: 50%;
    border: 2px solid rgba(255,255,255,.9); background: rgba(0,0,0,.2); color: transparent; opacity: 0; transition: opacity .15s, background .15s; }
  .tile:hover .check, .selecting .check { opacity: 1; }
  .check:hover { background: rgba(0,0,0,.4); }
  .check.on { background: var(--accent); border-color: var(--accent); color: var(--accent-text); opacity: 1; }
  .compact .check { top: 4px; left: 4px; width: 20px; height: 20px; }
  .compact:not(.selecting) .check { display: none; }

  .badges { position: absolute; top: 6px; right: 6px; display: flex; gap: 4px; pointer-events: none; }
  .b { display: inline-flex; align-items: center; gap: 3px; height: 18px; padding: 0 5px; border-radius: 5px; font-size: 10.5px;
    font-weight: 600; color: #fff; background: rgba(0,0,0,.5); backdrop-filter: blur(6px); font-variant-numeric: tabular-nums; }
  .b.live { letter-spacing: .04em; }
  .b.warn { background: var(--warn); color: #000; }
  .b.off { background: rgba(239,93,85,.9); }
  .compact .badges { top: 4px; right: 4px; }
  .compact .b { height: 16px; font-size: 9.5px; padding: 0 4px; }

  .ph { right: 0; border-radius: 6px;
    background: repeating-linear-gradient(90deg, var(--panel) 0 140px, transparent 140px 144px);
    opacity: .5; }
  .band { border: 1px solid var(--accent); background: var(--accent-soft); border-radius: 3px; pointer-events: none; z-index: 5; }
</style>

<script lang="ts">
  // Date scrubber for the grid. Desktop: a column of years on the right; hover shows the month,
  // drag or click jumps. Touch: a handle that appears while scrolling and can be dragged.
  import type { Section, Layout } from './gallery-layout';
  import { sectionAt } from './gallery-layout';
  import { ui } from './ui.svelte';

  let { sections, layout, scroller, scrollTop, viewH }: {
    sections: Section[];
    layout: Layout;
    scroller: HTMLDivElement;
    scrollTop: number;
    viewH: number;
  } = $props();

  let trackH = $state(0);
  let track: HTMLDivElement;
  const scrollable = $derived(Math.max(1, layout.height - viewH));

  function label(si: number) {
    const k = sections[si]?.key ?? '';
    const m = /^(\d{4})-(\d{2})$/.exec(k);
    return m ? `${m[1]} 年 ${Number(m[2])} 月` : (sections[si]?.title ?? '');
  }
  // Year marks positioned by where their first month starts in the scroll range.
  const years = $derived.by(() => {
    const out: { y: string; pos: number }[] = [];
    let last = '';
    let lastPos = -100;
    sections.forEach((s, i) => {
      const y = /^\d{4}/.exec(s.key)?.[0] ?? '?';
      if (y === last) return;
      last = y;
      const pos = Math.min(1, layout.secTop[i] / scrollable) * trackH;
      if (pos - lastPos < 18) return;
      lastPos = pos;
      out.push({ y, pos });
    });
    return out;
  });

  const thumbPos = $derived(Math.min(1, scrollTop / scrollable) * trackH);
  let hoverY = $state<number | null>(null);
  let dragging = $state(false);
  let active = $state(false);
  let hideTimer: ReturnType<typeof setTimeout>;
  let lastTop = 0;
  $effect(() => {
    if (Math.abs(scrollTop - lastTop) > 4) {
      active = true;
      clearTimeout(hideTimer);
      hideTimer = setTimeout(() => (active = false), 1400);
    }
    lastTop = scrollTop;
  });

  const bubbleY = $derived(dragging || hoverY === null ? thumbPos : hoverY);
  const bubbleLabel = $derived(label(sectionAt(layout, (bubbleY / Math.max(1, trackH)) * scrollable + 1)));

  function yOf(e: PointerEvent) {
    const r = track.getBoundingClientRect();
    return Math.min(trackH, Math.max(0, e.clientY - r.top));
  }
  function jumpTo(y: number) {
    scroller.scrollTop = (y / Math.max(1, trackH)) * scrollable;
  }
  function down(e: PointerEvent) {
    e.preventDefault();
    dragging = true;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    jumpTo(yOf(e));
  }
  function move(e: PointerEvent) {
    if (dragging) jumpTo(yOf(e));
    else if (e.pointerType === 'mouse') hoverY = yOf(e);
  }
  function up() {
    dragging = false;
  }
</script>

<div class="scrub" class:compact={ui.compact} class:show={active || dragging}>
  <div
    class="track"
    bind:this={track}
    bind:clientHeight={trackH}
    onpointerdown={down}
    onpointermove={move}
    onpointerup={up}
    onpointercancel={up}
    onpointerleave={() => (hoverY = null)}
    role="slider"
    aria-label="按时间跳转"
    aria-valuenow={Math.round(scrollTop)}
    tabindex="-1"
  >
    {#if !ui.compact}
      {#each years as y (y.y)}
        <span class="year" style:top="{y.pos}px">{y.y === '?' || y.y === 'unkn' ? '?' : y.y}</span>
      {/each}
      <span class="pos" style:top="{thumbPos}px"></span>
    {:else}
      <span class="handle" style:top="{thumbPos}px"><span></span></span>
    {/if}
    {#if hoverY !== null || dragging || (ui.compact && active)}
      <span class="bubble" class:hover={!dragging && hoverY !== null} style:top="{bubbleY}px">{bubbleLabel}</span>
    {/if}
  </div>
</div>

<style>
  .scrub { position: absolute; top: 12px; bottom: 12px; right: 0; width: 56px; z-index: 6; pointer-events: none; }
  .track { position: absolute; inset: 8px 0 8px 0; pointer-events: auto; cursor: row-resize; touch-action: none; }
  .year { position: absolute; right: 12px; transform: translateY(-50%); font-size: 11px; color: var(--muted);
    font-variant-numeric: tabular-nums; pointer-events: none; }
  .pos { position: absolute; right: 6px; width: 3px; height: 22px; border-radius: 3px; background: var(--accent);
    transform: translateY(-50%); transition: top .05s linear; }
  .bubble { position: absolute; right: 54px; transform: translateY(-50%); background: var(--panel-3); color: var(--text);
    padding: 5px 10px; border-radius: 8px; font-size: 12.5px; white-space: nowrap; box-shadow: var(--shadow); pointer-events: none;
    font-weight: 550; }
  .bubble.hover { background: var(--panel-2); }
  .compact { width: 44px; top: 8px; bottom: calc(8px + var(--sab)); }
  .compact .track { pointer-events: none; opacity: 0; transition: opacity .3s; }
  .compact.show .track { opacity: 1; }
  .handle { position: absolute; right: 2px; width: 40px; height: 52px; transform: translateY(-50%); display: grid; place-items: center;
    pointer-events: none; }
  .compact.show .handle { pointer-events: auto; }
  .handle span { width: 30px; height: 40px; border-radius: 20px 6px 6px 20px; background: var(--panel-3); box-shadow: var(--shadow);
    border: 1px solid var(--line-2); position: relative; }
  .handle span::before, .handle span::after { content: ''; position: absolute; left: 11px; right: 9px; height: 2px; border-radius: 2px;
    background: var(--muted); top: 16px; }
  .handle span::after { top: 22px; }
  .compact .bubble { right: 48px; }
</style>

<script lang="ts">
  import { thumbUrl, fmtDuration, type TimelineAsset } from './api';
  let {
    tile,
    onopen,
    selected = false,
    selecting = false,
    ontoggle
  }: {
    tile: { a: TimelineAsset; w: number; h: number };
    onopen: (id: number) => void;
    selected?: boolean;
    selecting?: boolean;
    ontoggle?: (id: number, shift: boolean) => void;
  } = $props();
  const a = $derived(tile.a);
</script>

<button
  class="tile"
  class:selected
  class:selecting
  style:width="{tile.w}px"
  style:height="{tile.h}px"
  onclick={(e) => (selecting || e.ctrlKey || e.metaKey || e.shiftKey ? ontoggle?.(a.id, e.shiftKey) : onopen(a.id))}
  title={a.taken ?? ''}
>
  {#if ontoggle}
    <span
      class="check"
      role="checkbox"
      aria-checked={selected}
      tabindex="-1"
      onclick={(e) => (e.stopPropagation(), ontoggle(a.id, e.shiftKey))}
      onkeydown={() => {}}>{selected ? '✓' : ''}</span
    >
  {/if}
  {#if a.thumb}
    <img src={thumbUrl(a.id)} alt="" loading="lazy" draggable="false" />
  {:else}
    <span class="nothumb">无预览</span>
  {/if}
  <span class="badges">
    {#if a.kind === 'video' || a.kind === 'pano360'}{#if a.duration_ms}<span>{fmtDuration(a.duration_ms)}</span>{/if}{/if}
    {#if a.kind === 'live'}<span>LIVE</span>{/if}
    {#if a.kind === 'pano360'}<span>360°</span>{/if}
    {#if a.date_source === 'mtime'}<span class="warn" title="时间来自文件修改时间，可能不准">?</span>{/if}
    {#if !a.online}<span class="off" title="所在硬盘未连接">离线</span>{/if}
  </span>
</button>

<style>
  .tile { position: relative; padding: 0; border: 0; border-radius: 2px; overflow: hidden; background: var(--panel-2); flex: none; }
  .tile:hover { outline: 2px solid var(--accent); }
  .tile.selected { outline: 3px solid var(--accent); outline-offset: -3px; }
  .tile.selected img { opacity: .75; }
  .check { position: absolute; top: 4px; left: 4px; width: 20px; height: 20px; border-radius: 50%; border: 2px solid #fff;
    background: rgba(0,0,0,.35); color: #fff; font-size: 13px; line-height: 16px; text-align: center; opacity: 0; z-index: 1; }
  .tile:hover .check, .tile.selecting .check { opacity: 1; }
  .tile.selected .check { background: var(--accent); border-color: var(--accent); opacity: 1; }
  img { width: 100%; height: 100%; object-fit: cover; display: block; }
  .nothumb { color: var(--muted); font-size: 12px; }
  .badges { position: absolute; top: 4px; right: 4px; display: flex; gap: 4px; }
  .badges span { background: rgba(0,0,0,.6); color: #fff; font-size: 11px; padding: 0 5px; border-radius: 3px; }
  .badges .warn { background: var(--warn); color: #000; }
  .badges .off { background: var(--bad); }
</style>

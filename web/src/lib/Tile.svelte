<script lang="ts">
  import { thumbUrl, fmtDuration, type TimelineAsset } from './api';
  let { tile, onopen }: { tile: { a: TimelineAsset; w: number; h: number }; onopen: (id: number) => void } = $props();
  const a = $derived(tile.a);
</script>

<button class="tile" style:width="{tile.w}px" style:height="{tile.h}px" onclick={() => onopen(a.id)} title={a.taken ?? ''}>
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
  img { width: 100%; height: 100%; object-fit: cover; display: block; }
  .nothumb { color: var(--muted); font-size: 12px; }
  .badges { position: absolute; top: 4px; right: 4px; display: flex; gap: 4px; }
  .badges span { background: rgba(0,0,0,.6); color: #fff; font-size: 11px; padding: 0 5px; border-radius: 3px; }
  .badges .warn { background: var(--warn); color: #000; }
  .badges .off { background: var(--bad); }
</style>

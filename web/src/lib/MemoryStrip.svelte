<script lang="ts">
  // This day in earlier years: one card per year. Opens in the viewer, or plays as a slideshow.
  import { api, thumbUrl, type Memories, type Memory } from './api';
  import { live } from './live.svelte';
  import { save, stored } from './ui.svelte';
  import { openViewer } from './viewer-state.svelte';
  import { playList } from './slideshow-state.svelte';
  import Play from '@lucide/svelte/icons/play';
  import X from '@lucide/svelte/icons/x';

  let { dismissable = false, onempty }: { /** Can be put away until tomorrow. */ dismissable?: boolean; onempty?: () => void } = $props();

  /** The user's calendar day, not the server's or UTC. */
  function today() {
    const d = new Date();
    return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
  }
  let day = $state(today());
  let data = $state.raw<Memories | null>(null);
  let away = $state(stored<string>('memoriesAway', ''));

  $effect(() => {
    // A page left open over midnight.
    const check = () => document.visibilityState === 'visible' && (day = today());
    document.addEventListener('visibilitychange', check);
    return () => document.removeEventListener('visibilitychange', check);
  });
  $effect(() => {
    live.tick;
    const d = day;
    api
      .memories(d)
      .then((m) => {
        if (d !== day) return;
        data = m;
        if (!m.years.length) onempty?.();
      })
      .catch(() => {});
  });
  const title = (m: Memory) => (data?.near ? `${m.year} 年` : `${Number(day.slice(0, 4)) - m.year} 年前`);
  function putAway() {
    away = day;
    save('memoriesAway', day);
  }
</script>

{#if data?.years.length && !(dismissable && away === day)}
  <section class="mem" aria-label="那年今日">
    <div class="mh">
      <b>{data.near ? '往年这几天' : '那年今日'}</b>
      {#if dismissable}<button class="icon" onclick={putAway} title="今天不再显示" aria-label="今天不再显示"><X size={15} /></button>{/if}
    </div>
    <div class="cards">
      {#each data.years as m (m.year)}
        <div class="card">
          <button class="pic" onclick={() => openViewer(m.cover, m.ids)} aria-label="{title(m)}，{m.ids.length} 项">
            <img src={thumbUrl(m.cover)} alt="" draggable="false" />
            <span class="cap"><b>{title(m)}</b><span class="tnum">{data.near ? '' : `${m.year} 年 · `}{m.ids.length.toLocaleString()} 项</span></span>
          </button>
          {#if m.ids.length > 1}<button class="play" onclick={() => playList(m.ids)} title="播放幻灯片" aria-label="播放{title(m)}的幻灯片"><Play size={15} fill="currentColor" /></button>{/if}
        </div>
      {/each}
    </div>
  </section>
{/if}

<style>
  .mem { margin: 4px 0 6px; }
  .mh { display: flex; align-items: center; gap: 6px; font-size: 15px; height: 32px; }
  .mh .icon { width: 28px; height: 28px; color: var(--muted); }
  .cards { display: flex; gap: 10px; overflow-x: auto; scrollbar-width: none; padding: 2px 0 6px; }
  .cards::-webkit-scrollbar { display: none; }
  .card { position: relative; flex: none; width: 150px; height: 190px; border-radius: 14px; overflow: hidden; }
  :global(.compact) .card { width: 124px; height: 160px; }
  .pic { width: 100%; height: 100%; padding: 0; border: 0; border-radius: 14px; }
  .pic img { width: 100%; height: 100%; object-fit: cover; transition: transform .4s var(--ease); }
  .pic:hover img { transform: scale(1.05); }
  .cap { position: absolute; inset: auto 0 0; display: flex; flex-direction: column; padding: 34px 12px 10px; text-align: left; color: #fff;
    background: linear-gradient(transparent, rgba(0, 0, 0, .65)); font-size: 12px; line-height: 1.4; }
  .cap b { font-size: 16px; }
  .play { position: absolute; right: 8px; top: 8px; width: 32px; height: 32px; padding: 0; border: 0; border-radius: 50%; color: #fff; background: rgba(0, 0, 0, .45); }
  .play:hover:not(:disabled) { background: rgba(0, 0, 0, .7); }
</style>

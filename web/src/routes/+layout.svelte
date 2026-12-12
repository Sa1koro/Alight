<script lang="ts">
  import '../app.css';
  import { page } from '$app/state';
  import { onMount } from 'svelte';
  import { api, type Status } from '$lib/api';
  import Viewer from '$lib/Viewer.svelte';
  import { viewer } from '$lib/viewer-state.svelte';
  import { live } from '$lib/live.svelte';

  let { children } = $props();
  let status = $state<Status | null>(null);

  const nav = [
    { href: '/', label: '时间轴' },
    { href: '/map', label: '地图' },
    { href: '/folders', label: '文件夹' },
    { href: '/duplicates', label: '重复文件' },
    { href: '/operations', label: '操作记录' },
    { href: '/settings', label: '素材文件夹' }
  ];

  onMount(() => {
    let alive = true;
    let lastSig = '';
    let lastBump = 0;
    const tick = async () => {
      try {
        status = await api.status();
        // Refresh open pages at most every 8 s while indexing, and once when it finishes.
        const c = status.counts;
        const sig = `${c.assets}:${c.with_gps}:${c.files}:${status.progress.running}`;
        if (lastSig && sig !== lastSig && (!status.progress.running || Date.now() - lastBump > 8000)) {
          live.tick++;
          lastBump = Date.now();
          lastSig = sig;
        } else if (!lastSig) lastSig = sig;
      } catch {}
      if (alive) setTimeout(tick, status?.progress.running ? 1000 : 5000);
    };
    tick();
    return () => (alive = false);
  });
</script>

<div class="shell">
  <aside>
    <div class="brand">栖光 <span class="en">Alight</span></div>
    <nav>
      {#each nav as n}
        <a href={n.href} class:active={page.url.pathname === n.href}>{n.label}</a>
      {/each}
    </nav>
    <div class="grow"></div>
    {#if status}
      <div class="status">
        {#if status.progress.running}
          <div>{status.progress.stage}</div>
          {#if status.progress.total > 0}
            <progress max={status.progress.total} value={status.progress.done}></progress>
            <div class="muted">{status.progress.done} / {status.progress.total}</div>
          {/if}
        {:else}
          <div class="muted">{status.counts.assets} 项 · {status.counts.files} 个文件</div>
        {/if}
      </div>
    {/if}
  </aside>
  <main>
    {@render children()}
  </main>
</div>

{#if viewer.id !== null}
  <Viewer />
{/if}

<style>
  .shell { display: flex; height: 100vh; }
  aside { width: 180px; flex: none; background: var(--panel); border-right: 1px solid var(--line);
    display: flex; flex-direction: column; padding: 16px 10px; }
  .brand { font-weight: 600; font-size: 16px; padding: 0 8px 16px; }
  .brand .en { font-weight: 400; color: var(--muted); font-size: 13px; }
  nav { display: flex; flex-direction: column; gap: 2px; }
  nav a { padding: 8px 10px; border-radius: 6px; color: var(--muted); }
  nav a:hover { background: var(--panel-2); color: var(--text); }
  nav a.active { background: var(--panel-2); color: var(--text); }
  .grow { flex: 1; }
  .status { font-size: 12px; padding: 8px; border-top: 1px solid var(--line); }
  progress { width: 100%; }
  main { flex: 1; min-width: 0; overflow: auto; position: relative; }
</style>

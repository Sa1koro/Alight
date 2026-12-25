<script lang="ts">
  // Cities the photos were taken in, by country. Opening one shows its photos in the timeline.
  import { goto } from '$app/navigation';
  import { api, thumbUrl, type City } from '$lib/api';
  import { filter } from '$lib/filter.svelte';
  import { live } from '$lib/live.svelte';
  import MapPinned from '@lucide/svelte/icons/map-pinned';
  import Search from '@lucide/svelte/icons/search';

  let cities = $state.raw<City[] | null>(null);
  let error = $state('');
  let find = $state('');
  let order = $state<'count' | 'last'>('count');

  async function load() {
    try {
      cities = await api.places();
      error = '';
    } catch (e) {
      error = String(e);
    }
  }
  $effect(() => {
    live.tick;
    load();
  });

  const countries = $derived.by(() => {
    const s = find.trim().toLowerCase();
    const by = new Map<string, City[]>();
    for (const c of cities ?? []) {
      if (s && !c.path.toLowerCase().includes(s)) continue;
      const list = by.get(c.country);
      if (list) list.push(c);
      else by.set(c.country, [c]);
    }
    const newest = (l: City[]) => l.reduce((m, c) => ((c.last ?? '') > m ? c.last! : m), '');
    const sum = (l: City[]) => l.reduce((n, c) => n + c.count, 0);
    return [...by]
      .map(([name, list]) => ({
        name,
        count: sum(list),
        last: newest(list),
        list: order === 'count' ? list : [...list].sort((a, b) => (b.last ?? '').localeCompare(a.last ?? ''))
      }))
      .sort((a, b) => (order === 'count' ? b.count - a.count : b.last.localeCompare(a.last)));
  });

  function open(path: string) {
    filter.f = { place: [path] };
    goto('/');
  }
</script>

<div class="page-pad">
  <div class="titlerow">
    <h1 class="page-title">地点</h1>
    <span class="grow"></span>
    {#if cities?.length}
      <label class="find"><Search size={15} /><input type="search" placeholder="查找城市或国家" bind:value={find} /></label>
      <div class="seg">
        <button class:on={order === 'count'} onclick={() => (order = 'count')}>照片最多</button>
        <button class:on={order === 'last'} onclick={() => (order = 'last')}>最近去过</button>
      </div>
    {/if}
  </div>
  {#if error}
    <p class="bad">{error} <button onclick={load}>重试</button></p>
  {:else if cities && !cities.length}
    <div class="none muted"><MapPinned size={40} strokeWidth={1.4} /><p>还没有能认出地点的照片。带定位的照片扫描完以后，会按城市出现在这里。</p></div>
  {:else if cities && !countries.length}
    <p class="muted">没有找到“{find}”。</p>
  {/if}

  {#each countries as c (c.name)}
    <h2><button class="country" onclick={() => open(c.name)} title="查看在{c.name}拍的所有照片">{c.name}</button><span class="muted tnum">{c.count.toLocaleString()} 项</span></h2>
    <div class="grid">
      {#each c.list as p (p.path)}
        <button class="city" onclick={() => open(p.path)}>
          <span class="cover"><img src={thumbUrl(p.cover)} alt="" loading="lazy" /></span>
          <span class="name">{p.city || p.state || '其他地方'}</span>
          <span class="muted small tnum">{p.city && p.state ? `${p.state} · ` : ''}{p.count.toLocaleString()} 项</span>
        </button>
      {/each}
    </div>
  {/each}
</div>

<style>
  .titlerow { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; margin-bottom: 6px; }
  .find { display: flex; align-items: center; gap: 6px; height: 36px; padding: 0 12px; background: var(--panel); border: 1px solid var(--line); border-radius: 10px; color: var(--muted); }
  .find input { border: 0; background: transparent; padding: 0; width: 150px; }
  .seg { display: inline-flex; background: var(--bg-2); border: 1px solid var(--line); border-radius: 10px; padding: 3px; gap: 2px; }
  .seg button { border: 0; background: transparent; padding: 5px 12px; border-radius: 7px; font-size: 13px; color: var(--muted); }
  .seg button.on { background: var(--panel-3); color: var(--text); }
  h2 { display: flex; align-items: baseline; gap: 10px; font-size: 17px; margin: 26px 0 12px; }
  h2 span { font-size: 13px; font-weight: 400; }
  .country { background: none; border: 0; padding: 0; font: inherit; color: inherit; }
  .country:hover:not(:disabled) { background: none; color: var(--accent); }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)); gap: 16px; }
  :global(.compact) .grid { grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 10px; }
  :global(.compact) .find { order: 3; flex: 1; }
  .city { flex-direction: column; align-items: stretch; gap: 3px; background: none; border: 0; padding: 0; text-align: left; min-width: 0; }
  .city:hover:not(:disabled) { background: none; }
  .cover { aspect-ratio: 1; border-radius: 14px; overflow: hidden; background: var(--panel); border: 1px solid var(--line); margin-bottom: 3px; }
  .cover img { width: 100%; height: 100%; object-fit: cover; transition: transform .3s var(--ease); display: block; }
  .city:hover img { transform: scale(1.04); }
  .name { font-weight: 600; font-size: 14px; }
  .name, .small { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; padding: 0 2px; }
  .none { display: flex; flex-direction: column; align-items: center; text-align: center; max-width: 380px; margin: 12vh auto 0; }
</style>

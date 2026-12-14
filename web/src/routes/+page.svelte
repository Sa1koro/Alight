<script lang="ts" module>
  import type { Section } from '$lib/gallery-layout';
  // Survives navigation: coming back from the map or folders lands where you left off.
  const cache: { query: string | null; sections: Section[]; scrollTop: number } = { query: null, sections: [], scrollTop: 0 };
</script>

<script lang="ts">
  import { onDestroy, tick, untrack } from 'svelte';
  import { page } from '$app/state';
  import { api, type Month } from '$lib/api';
  import { filter, filterQuery, activeCount } from '$lib/filter.svelte';
  import { live } from '$lib/live.svelte';
  import { openViewer } from '$lib/viewer-state.svelte';
  import { Selection } from '$lib/selection.svelte';
  import { ui, rowHeight, toast } from '$lib/ui.svelte';
  import { chrome, typing } from '$lib/chrome.svelte';
  import Gallery from '$lib/Gallery.svelte';
  import SelectionBar from '$lib/SelectionBar.svelte';
  import AssetMenu from '$lib/AssetMenu.svelte';
  import ActiveFilters from '$lib/ActiveFilters.svelte';
  import ZoomIn from '@lucide/svelte/icons/zoom-in';
  import ZoomOut from '@lucide/svelte/icons/zoom-out';
  import HardDrive from '@lucide/svelte/icons/hard-drive';
  import SearchX from '@lucide/svelte/icons/search-x';

  const query = $derived(filterQuery({ ...filter.f, dir: undefined }));
  let sections = $state.raw<Section[]>(cache.query !== null ? cache.sections : []);
  let scrollTop = $state(cache.query !== null ? cache.scrollTop : 0);
  let ready = $state(cache.query !== null);
  let error = $state('');
  const selection = new Selection();
  let bar: SelectionBar | undefined = $state();
  let sheet = $state<'tags' | 'album' | 'move' | 'more' | 'ai' | null>(null);
  let menu = $state<{ id: number; x: number; y: number } | null>(null);
  let scroller = $state<HTMLDivElement>();
  let gallery = $state<Gallery>();

  function monthTitle(ym: string) {
    if (ym === 'unknown') return '未知时间';
    const [y, m] = ym.split('-');
    return `${y} 年 ${Number(m)} 月`;
  }
  const toSections = (ms: Month[], keep: Section[] = []) => {
    const old = new Map(keep.map((s) => [s.key, s]));
    return ms.map((m) => {
      const o = old.get(m.month);
      return { key: m.month, title: monthTitle(m.month), subtitle: `${m.count.toLocaleString()} 项`, count: m.count, items: o && o.count === m.count ? o.items : null };
    });
  };

  let gen = 0;
  const loading = new Map<string, Promise<void>>();
  $effect(() => {
    const q = query;
    if (cache.query === q && sections.length) return; // restored from cache
    const my = ++gen;
    loading.clear();
    untrack(() => selection.clear());
    api
      .months(q)
      .then((m) => {
        if (my !== gen) return;
        sections = toSections(m);
        cache.query = q;
        if (scroller) scroller.scrollTop = 0;
        error = '';
        ready = true;
        jumpToDay();
      })
      .catch((e) => {
        error = String(e);
        ready = true;
      });
  });

  function need(si: number): Promise<void> {
    const s = sections[si];
    if (!s || s.items) return Promise.resolve();
    const busy = loading.get(s.key);
    if (busy) return busy;
    const my = gen;
    const job: Promise<void> = (async () => {
      try {
        const items = await api.month(s.key, query);
        if (my !== gen) return;
        const i = sections.findIndex((x) => x.key === s.key);
        if (i >= 0) sections = sections.with(i, { ...sections[i], items, count: items.length });
      } catch {
        // Leave the placeholder; it is retried when scrolled into view again.
      } finally {
        if (my === gen) loading.delete(s.key);
      }
    })();
    loading.set(s.key, job);
    return job;
  }

  // ---- "show this day" from a photo's details: /?day=YYYY-MM-DD&focus=<asset id> ----
  const dayParam = $derived(page.url.searchParams.get('day'));
  const focusParam = $derived(Number(page.url.searchParams.get('focus')) || undefined);
  let jump: { day: string; focus?: number } | null = null;
  $effect(() => {
    const day = dayParam;
    const focus = focusParam;
    if (!day) return;
    untrack(() => {
      jump = { day, focus };
      // The whole day, not just what the current filter lets through. Changing the filter reloads
      // the months, and the jump continues from there.
      if (activeCount() > 0) filter.f = {};
      else jumpToDay();
    });
  });
  async function jumpToDay() {
    const j = jump;
    if (!j || !ready || !sections.length) return;
    const si = sections.findIndex((s) => s.key === j.day.slice(0, 7));
    if (si < 0) {
      jump = null;
      toast('时间轴上没有找到这一天的照片');
      return;
    }
    await tick();
    if (!sections[si].items) {
      gallery?.reveal({ si });
      await need(si);
      await tick();
      if (jump !== j) return;
    }
    jump = null;
    if (!gallery?.reveal({ si, day: j.day, id: j.focus })) gallery?.reveal({ si, day: j.day }) || gallery?.reveal({ si });
  }

  // Library changed (scan running, or we edited metadata): refresh counts and loaded months in place.
  let firstTick = true;
  $effect(() => {
    live.tick;
    if (firstTick) return void (firstTick = false);
    untrack(() => refresh());
  });
  async function refresh(all = false) {
    const q = query;
    const my = gen;
    const m = await api.months(q);
    if (my !== gen) return;
    const loaded = sections.filter((s) => s.items).map((s) => s.key);
    sections = toSections(m, all ? [] : sections);
    for (const key of loaded) {
      if (!m.some((x) => x.month === key)) continue;
      api.month(key, q).then((items) => {
        if (my !== gen) return;
        const i = sections.findIndex((x) => x.key === key);
        if (i >= 0) sections = sections.with(i, { ...sections[i], items, count: items.length });
      });
    }
  }

  onDestroy(() => {
    cache.sections = sections;
    cache.scrollTop = scrollTop;
  });

  const allIds = $derived(sections.flatMap((s) => (s.items ?? []).map((a) => a.id)));
  const total = $derived(sections.reduce((n, s) => n + s.count, 0));

  function onkey(e: KeyboardEvent) {
    if (typing(e) || e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key === '+' || e.key === '=') rowHeight.set(rowHeight.get() * 1.2);
    else if (e.key === '-') rowHeight.set(rowHeight.get() / 1.2);
  }
</script>

<svelte:window onkeydown={onkey} />

{#if error}
  <div class="empty">
    <HardDrive size={40} strokeWidth={1.4} />
    <h2>连接不到后台服务</h2>
    <p class="muted">{error}</p>
    <button onclick={() => location.reload()}>重试</button>
  </div>
{:else if ready && sections.length === 0}
  <div class="empty">
    {#if activeCount() > 0}
      <SearchX size={40} strokeWidth={1.4} />
      <h2>没有符合条件的照片或视频</h2>
      <p class="muted">试试放宽筛选条件。</p>
      <div class="filters"><ActiveFilters albumName={chrome.albumName} /></div>
    {:else}
      <img src="/icon.svg" alt="" width="64" />
      <h2>还没有素材</h2>
      <p class="muted">添加硬盘上的文件夹并开始扫描。文件会留在原地，不会被复制或移动。</p>
      <a class="cta" href="/settings">添加素材文件夹</a>
    {/if}
  </div>
{:else}
  <Gallery
    bind:this={gallery}
    {sections}
    selection={selection}
    scrubber
    onneed={need}
    onopen={(id, order) => openViewer(id, order)}
    oncontext={(id, x, y) => (menu = { id, x, y })}
    bind:scrollTop
    bind:scroller
  >
    {#snippet header()}
      <div class="ghead">
        <div class="filters"><ActiveFilters albumName={chrome.albumName} /></div>
        {#if !ui.compact && ready}
          <div class="summary">
            <span class="muted tnum">{total.toLocaleString()} 项</span>
            <span class="grow"></span>
            <button class="icon" onclick={() => rowHeight.set(rowHeight.get() / 1.2)} title="缩小 (-)"><ZoomOut size={17} /></button>
            <input type="range" min="96" max="420" step="1" value={ui.rowDesktop} oninput={(e) => rowHeight.set(+e.currentTarget.value)} aria-label="缩略图大小" />
            <button class="icon" onclick={() => rowHeight.set(rowHeight.get() * 1.2)} title="放大 (+)"><ZoomIn size={17} /></button>
          </div>
        {/if}
      </div>
    {/snippet}
    {#snippet footer()}<div style:height="var(--bottom-safe)"></div>{/snippet}
  </Gallery>
{/if}

<SelectionBar bind:this={bar} bind:sheet {selection} all={allIds} onchanged={() => refresh(true)} />
{#if menu}
  <AssetMenu
    {menu}
    {selection}
    onopen={(id) => openViewer(id, allIds)}
    onsheet={(s) => (sheet = s)}
    onfavorite={(on) => bar?.favorite(on)}
    onclose={() => (menu = null)}
  />
{/if}

<style>
  .ghead { padding: 10px 76px 0 30px; }
  :global(.compact) .ghead { padding: 6px 12px 0; }
  .summary { display: flex; align-items: center; gap: 4px; margin-top: -2px; }
  .summary input { width: 110px; accent-color: var(--accent); }
  .summary .icon { width: 30px; height: 30px; color: var(--muted); }
  .empty { max-width: 440px; margin: 14vh auto 0; padding: 0 24px; text-align: center; display: flex; flex-direction: column; align-items: center; gap: 4px; color: var(--muted); }
  .empty h2 { color: var(--text); font-size: 19px; margin: 14px 0 0; }
  .empty p { margin: 4px 0 16px; }
  .cta { background: var(--accent); color: var(--accent-text); padding: 10px 22px; border-radius: 12px; font-weight: 600; }
  .empty .filters { display: flex; justify-content: center; }
</style>

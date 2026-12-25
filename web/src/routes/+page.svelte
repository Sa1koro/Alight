<script lang="ts" module>
  import type { Section } from '$lib/gallery-layout';
  // Survives navigation: coming back from the map or folders lands where you left off.
  let cache: { query: string; version: number; sections: Section[]; scrollTop: number } | null = null;
</script>

<script lang="ts">
  import { onDestroy, tick, untrack } from 'svelte';
  import { page } from '$app/state';
  import { api, type Month } from '$lib/api';
  import { filter, filterQuery, activeCount } from '$lib/filter.svelte';
  import { live } from '$lib/live.svelte';
  import { openViewer, viewer } from '$lib/viewer-state.svelte';
  import { Selection } from '$lib/selection.svelte';
  import { ui, rowHeight, toast } from '$lib/ui.svelte';
  import { chrome, typing } from '$lib/chrome.svelte';
  import Gallery from '$lib/Gallery.svelte';
  import SelectionBar from '$lib/SelectionBar.svelte';
  import AssetMenu from '$lib/AssetMenu.svelte';
  import MemoryStrip from '$lib/MemoryStrip.svelte';
  import ActiveFilters from '$lib/ActiveFilters.svelte';
  import ZoomIn from '@lucide/svelte/icons/zoom-in';
  import ZoomOut from '@lucide/svelte/icons/zoom-out';
  import HardDrive from '@lucide/svelte/icons/hard-drive';
  import CalendarSearch from '@lucide/svelte/icons/calendar-search';
  import Presentation from '@lucide/svelte/icons/presentation';
  import JumpSheet from '$lib/JumpSheet.svelte';
  import { playFilter } from '$lib/slideshow-state.svelte';
  import SearchX from '@lucide/svelte/icons/search-x';

  const query = $derived(filterQuery({ ...filter.f, dir: undefined }));
  const restored = untrack(() => (cache?.query === query ? cache : null));
  let currentQuery = restored?.query;
  let syncedVersion = restored?.version;
  let sections = $state.raw<Section[]>(restored?.sections ?? []);
  let scrollTop = $state(restored?.scrollTop ?? 0);
  let ready = $state(!!restored);
  let error = $state('');
  const selection = new Selection();
  let bar: SelectionBar | undefined = $state();
  let sheet = $state<'tags' | 'album' | 'move' | 'more' | 'ai' | 'edit' | null>(null);
  let menu = $state<{ id: number; x: number; y: number } | null>(null);
  let scroller = $state<HTMLDivElement>();
  let gallery = $state<Gallery>();

  function monthTitle(ym: string) {
    if (ym === 'unknown') return '未知时间';
    const [y, m] = ym.split('-');
    return `${y} 年 ${Number(m)} 月`;
  }
  function monthSection({ month, count }: Month, items: Section['items'] = null): Section {
    return { key: month, title: monthTitle(month), subtitle: `${count.toLocaleString()} 项`, count, items };
  }
  async function loadMonth(month: string, q: string) {
    const items = await api.month(month, q);
    return monthSection({ month, count: items.length }, items);
  }

  let gen = 0;
  const loading = new Map<string, Promise<void>>();
  $effect(() => {
    const q = query;
    const version = live.tick;
    if (q !== currentQuery || version !== syncedVersion) untrack(() => refresh(q, version));
  });

  async function refresh(q: string, version: number) {
    const my = ++gen;
    loading.clear();
    if (selection.loadingRange && q === currentQuery) toast('素材列表正在更新，请稍后重新连续选择');
    selection.cancelRange();
    error = '';
    if (q !== currentQuery) {
      currentQuery = q;
      syncedVersion = undefined;
      selection.clear();
      menu = null;
      sheet = null;
      sections = [];
      ready = false;
      scrollTop = 0;
      if (scroller) scroller.scrollTop = 0;
    }
    try {
      const months = await api.months(q);
      if (my !== gen) return;
      // Publish counts, loaded months and the corresponding selection together. A placeholder
      // alone cannot tell us whether an asset still matches the filter after an edit.
      const loaded = new Set(sections.filter((s) => s.items).map((s) => s.key));
      const updates = months.filter((m) => loaded.has(m.month));
      const refreshed = new Map<string, Section>();
      for (let i = 0; i < updates.length; i += 4) {
        const batch = await Promise.all(updates.slice(i, i + 4).map((m) => loadMonth(m.month, q)));
        if (my !== gen) return;
        for (const section of batch) refreshed.set(section.key, section);
      }
      // A scroll may have loaded another month while the refresh was in flight.
      for (const s of sections) {
        if (s.items && !loaded.has(s.key)) refreshed.set(s.key, s);
      }
      // Page loads started against the previous snapshot must not write into this one.
      gen++;
      loading.clear();
      sections = months.map((m) => refreshed.get(m.month) ?? monthSection(m));
      syncedVersion = version;
      ready = true;
      selection.retain(allIds);
      if (!selection.active) {
        menu = null;
        sheet = null;
      }
      jumpToDay();
    } catch (e) {
      if (my !== gen) return;
      selection.clear();
      menu = null;
      sheet = null;
      syncedVersion = undefined;
      error = String(e);
    }
  }

  function need(si: number): Promise<void> {
    const s = sections[si];
    if (!s || s.items) return Promise.resolve();
    const busy = loading.get(s.key);
    if (busy) return busy;
    const my = gen;
    const job: Promise<void> = (async () => {
      try {
        const section = await loadMonth(s.key, query);
        if (my !== gen) return;
        const i = sections.findIndex((x) => x.key === s.key);
        if (i >= 0) sections = sections.with(i, section);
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
    if (!j || !ready || !sections.length || currentQuery !== query || syncedVersion !== live.tick) return;
    const my = gen;
    const si = sections.findIndex((s) => s.key === j.day.slice(0, 7));
    if (si < 0) {
      jump = null;
      toast('时间轴上没有找到这一天的照片');
      return;
    }
    await tick();
    if (jump !== j || my !== gen) return;
    if (!sections[si].items) {
      gallery?.reveal({ si });
      try {
        await need(si);
      } catch (e) {
        if (my === gen) toast(String(e), 'error');
        return;
      }
      await tick();
      if (jump !== j || my !== gen) return;
    }
    jump = null;
    if (!gallery?.reveal({ si, day: j.day, id: j.focus })) gallery?.reveal({ si, day: j.day }) || gallery?.reveal({ si });
  }

  onDestroy(() => {
    gen++;
    if (currentQuery !== undefined && syncedVersion !== undefined) {
      cache = { query: currentQuery, version: syncedVersion, sections, scrollTop };
    }
  });

  const allIds = $derived(sections.flatMap((s) => (s.items ?? []).map((a) => a.id)));
  const total = $derived(sections.reduce((n, s) => n + s.count, 0));

  // ---- moving through time with the keyboard ----
  let jumpOpen = $state(false);
  let stepping = false;
  /** 1 = down the page, to older days. */
  async function stepDay(dir: 1 | -1) {
    if (stepping) return;
    stepping = true;
    try {
      // The next day may be in a month that is not loaded yet.
      for (let i = 0; i < 3; i++) {
        const r = gallery?.stepDay(dir);
        if (typeof r !== 'number') break;
        await need(r);
        await tick();
      }
    } catch (e) {
      toast(String(e), 'error');
    }
    stepping = false;
  }
  function stepSection(dir: 1 | -1, unit: 4 | 7) {
    const top = gallery?.topSection();
    if (!top) return;
    const key = (i: number) => sections[i]?.key.slice(0, unit);
    const first = (i: number) => {
      while (i > 0 && key(i - 1) === key(i)) i--;
      return i;
    };
    let si = top.si;
    if (dir > 0) {
      while (si < sections.length && key(si) === key(top.si)) si++;
    } else {
      si = first(top.si);
      if (si === top.si && top.atStart) si = first(Math.max(0, si - 1));
    }
    if (si < sections.length) gallery?.reveal({ si });
  }
  /** To a day, or to the closest one that has something. */
  async function jumpNear(day: string) {
    jumpOpen = false;
    // Newest first: the first month that is not later, otherwise the oldest there is.
    let si = sections.findIndex((s) => s.key !== 'unknown' && s.key <= day.slice(0, 7));
    if (si < 0) si = sections.findLastIndex((s) => s.key !== 'unknown');
    if (si < 0) return toast('时间轴上没有带日期的照片');
    gallery?.reveal({ si });
    if (day.length < 10) return;
    try {
      await need(si);
    } catch (e) {
      return toast(String(e), 'error');
    }
    await tick();
    const at = (d: string) => +new Date(d + 'T00:00:00');
    const days = [...new Set((sections[si]?.items ?? []).map((a) => a.taken?.slice(0, 10) ?? ''))].filter(Boolean);
    const best = days.sort((a, b) => Math.abs(at(a) - at(day)) - Math.abs(at(b) - at(day)))[0];
    if (!best) return;
    gallery?.reveal({ si, day: best });
    if (best !== day) toast(`${day} 没有照片，已跳到最近的 ${best}`);
  }

  function onkey(e: KeyboardEvent) {
    if (typing(e) || e.ctrlKey || e.metaKey || e.altKey) return;
    if (viewer.id !== null || sheet || menu || jumpOpen || chrome.helpOpen) return;
    const k = e.key.toLowerCase();
    const dir = e.shiftKey ? -1 : 1;
    if (k === 'd') return void stepDay(dir);
    if (k === 'm') return stepSection(dir, 7);
    if (k === 'y') return stepSection(dir, 4);
    if (k === 'g' && sections.length) {
      e.preventDefault();
      jumpOpen = true;
      return;
    }
    if (k === 'p' && total) return playFilter();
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
    <button onclick={() => refresh(query, live.tick)}>重试</button>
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
        {#if ready && !activeCount()}<MemoryStrip dismissable />{/if}
        {#if !ui.compact && ready}
          <div class="summary">
            <span class="muted tnum">{total.toLocaleString()} 项</span>
            <span class="grow"></span>
            <button class="icon" onclick={() => (jumpOpen = true)} title="跳到日期 (G)" aria-label="跳到日期"><CalendarSearch size={17} /></button>
            <button class="icon" onclick={playFilter} title="把这里的照片播放成幻灯片 (P)" aria-label="播放幻灯片"><Presentation size={17} /></button>
            <span class="gap"></span>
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

{#if jumpOpen}<JumpSheet months={sections} at={sections[gallery?.topSection().si ?? 0]?.key} onjump={jumpNear} onclose={() => (jumpOpen = false)} />{/if}

<SelectionBar bind:this={bar} bind:sheet {selection} all={allIds} />
{#if menu}
  <AssetMenu
    {menu}
    {selection}
    onopen={(id) => openViewer(id, allIds)}
    onsheet={(s) => (sheet = s)}
    onfavorite={(on) => bar?.favorite(on)}
    onhide={(on) => bar?.hide(on)}
    ondelete={() => bar?.remove()} onturn={(by) => bar?.turn(by)} onplay={() => bar?.play()}
    onclose={() => (menu = null)}
  />
{/if}

<style>
  .ghead { padding: 10px 76px 0 30px; }
  :global(.compact) .ghead { padding: 6px 12px 0; }
  .summary { display: flex; align-items: center; gap: 4px; margin-top: -2px; }
  .summary .gap { width: 12px; }
  .summary input { width: 110px; accent-color: var(--accent); }
  .summary .icon { width: 30px; height: 30px; color: var(--muted); }
  .empty { max-width: 440px; margin: 14vh auto 0; padding: 0 24px; text-align: center; display: flex; flex-direction: column; align-items: center; gap: 4px; color: var(--muted); }
  .empty h2 { color: var(--text); font-size: 19px; margin: 14px 0 0; }
  .empty p { margin: 4px 0 16px; }
  .cta { background: var(--accent); color: var(--accent-text); padding: 10px 22px; border-radius: 12px; font-weight: 600; }
  .empty .filters { display: flex; justify-content: center; }
</style>

<script lang="ts">
  import { page } from '$app/state';
  import { api, thumbUrl, type Folder } from '$lib/api';
  import { filter, filterQuery } from '$lib/filter.svelte';
  import { openViewer } from '$lib/viewer-state.svelte';
  import { chrome } from '$lib/chrome.svelte';
  import { ui } from '$lib/ui.svelte';
  import { live } from '$lib/live.svelte';
  import { Selection } from '$lib/selection.svelte';
  import Gallery from '$lib/Gallery.svelte';
  import SelectionBar from '$lib/SelectionBar.svelte';
  import AssetMenu from '$lib/AssetMenu.svelte';
  import ActiveFilters from '$lib/ActiveFilters.svelte';
  import type { Section } from '$lib/gallery-layout';
  import FolderIcon from '@lucide/svelte/icons/folder';
  import HardDrive from '@lucide/svelte/icons/hard-drive';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import { tick, untrack } from 'svelte';

  const PAGE = 400;

  const vol = $derived(page.url.searchParams.get('vol'));
  const dir = $derived(page.url.searchParams.get('dir') ?? '');
  $effect(() => {
    chrome.filterScope = vol ? { dir: `${vol}:${dir}` } : {};
    return () => (chrome.filterScope = {});
  });

  let roots = $state<Folder[]>([]);
  let children = $state<Folder[]>([]);
  let here = $state(0);
  let total = $state(0);
  let sections = $state.raw<Section[]>([]);
  let order = $state<'name' | 'taken'>('name');
  let sub = $state(false);
  let error = $state('');
  let ready = $state(false);
  const selection = new Selection();
  let sheet = $state<'tags' | 'album' | 'move' | 'more' | 'ai' | 'edit' | null>(null);
  let menu = $state<{ id: number; x: number; y: number } | null>(null);
  let bar: SelectionBar | undefined = $state();
  let scroller = $state<HTMLDivElement>();
  let gallery = $state<Gallery>();
  /** "Show in folder" from a photo's details: /folders?vol=..&dir=..&focus=<asset id>. */
  const focus = $derived(Number(page.url.searchParams.get('focus')) || null);
  let focusDone = '';

  const baseQuery = $derived(filterQuery({ ...filter.f, dir: undefined }));
  const listQuery = (offset: number) =>
    filterQuery(filter.f, { dir: `${vol}:${dir}`, sub: sub ? '1' : '0', order, limit: String(PAGE), offset: String(offset) });

  let gen = 0;
  const loading = new Map<number, Promise<void>>();
  $effect(() => {
    const q = baseQuery;
    const v = vol;
    const d = dir;
    order;
    sub;
    live.tick;
    const my = ++gen;
    loading.clear();
    sections = [];
    ready = false;
    menu = null;
    sheet = null;
    error = '';
    untrack(() => selection.clear());
    (async () => {
      try {
        const top = await api.folders(q);
        if (my !== gen) return;
        roots = top.children;
        if (!v) {
          children = top.children;
          here = 0;
          total = 0;
          sections = [];
          ready = true;
          return;
        }
        const res = await api.folders(filterQuery({ ...filter.f, dir: undefined }, { vol: v, dir: d }));
        if (my !== gen) return;
        children = res.children;
        here = res.here;
        const first = await api.list(untrack(() => listQuery(0)));
        if (my !== gen) return;
        total = first.total;
        const n = Math.ceil(first.total / PAGE);
        sections = Array.from({ length: n }, (_, i) => ({
          key: `p${i}`,
          count: Math.min(PAGE, first.total - i * PAGE),
          items: i === 0 ? first.items : null
        }));
        if (scroller) scroller.scrollTop = 0;
        ready = true;
        revealFocus(my);
      } catch (e) {
        if (my === gen) error = String(e);
      }
    })();
  });

  function need(si: number): Promise<void> {
    if (!sections[si] || sections[si].items) return Promise.resolve();
    const running = loading.get(si);
    if (running) return running;
    const my = gen;
    const job = (async () => {
      try {
        const res = await api.list(listQuery(si * PAGE));
        if (my === gen) sections = sections.with(si, { ...sections[si], items: res.items });
      } finally {
        if (my === gen) loading.delete(si);
      }
    })();
    loading.set(si, job);
    return job;
  }

  // Same folder, another photo: nothing reloads, so reveal from here.
  $effect(() => {
    focus;
    if (ready) untrack(() => revealFocus(gen));
  });
  /** Scroll to the photo we came from and flash it. Big folders load page by page until it turns up. */
  async function revealFocus(my: number) {
    const f = untrack(() => focus);
    const key = `${vol}:${dir}:${f}`;
    if (!f || focusDone === key) return;
    focusDone = key;
    for (let i = 0; i < sections.length && i < 25; i++) {
      await need(i).catch(() => {});
      if (my !== gen) return;
      if (sections[i]?.items?.some((a) => a.id === f)) {
        await tick();
        gallery?.reveal({ id: f });
        return;
      }
    }
  }

  // Breadcrumb: library root, then each folder below it.
  const crumbs = $derived.by(() => {
    if (!vol) return [];
    const root = roots
      .filter((r) => String(r.vol) === vol && (r.dir === '' || dir === r.dir || dir.startsWith(r.dir + '/')))
      .sort((a, b) => b.dir.length - a.dir.length)[0];
    const out: { name: string; href: string }[] = [];
    let base = '';
    if (root) {
      out.push({ name: root.name, href: `/folders?vol=${vol}&dir=${encodeURIComponent(root.dir)}` });
      base = root.dir;
    }
    const rest = base ? dir.slice(base.length).replace(/^\//, '') : dir;
    let acc = base;
    for (const part of rest.split('/').filter(Boolean)) {
      acc = acc ? `${acc}/${part}` : part;
      out.push({ name: part, href: `/folders?vol=${vol}&dir=${encodeURIComponent(acc)}` });
    }
    return out;
  });
  const href = (f: Folder) => `/folders?vol=${f.vol}&dir=${encodeURIComponent(f.dir)}`;
  const allIds = $derived(sections.flatMap((s) => (s.items ?? []).map((a) => a.id)));
</script>

<Gallery
  bind:this={gallery}
  {sections}
  groupByDay={false}
  sectionHeader={false}
  {selection}
  onneed={need}
  onopen={(id, o) => openViewer(id, o)}
  oncontext={(id, x, y) => (menu = { id, x, y })}
  bind:scroller
>
  {#snippet header()}
    <div class="head">
      <nav class="crumbs">
        <a href="/folders" class:cur={!vol}><HardDrive size={15} />素材文件夹</a>
        {#each crumbs as c, i}
          <ChevronRight size={14} class="sep" />
          <a href={c.href} class:cur={i === crumbs.length - 1}>{c.name}</a>
        {/each}
      </nav>
      <ActiveFilters />
      {#if error}<p class="bad">{error}</p>{/if}
      {#if ready && !vol && roots.length === 0}
        <p class="muted">还没有添加素材文件夹。到 <a class="link" href="/settings">素材与设置</a> 添加。</p>
      {/if}

      {#if children.length}
        <div class="folders">
          {#each children as f (f.vol + ':' + f.dir)}
            <a class="folder" href={href(f)} class:empty={f.count === 0}>
              <div class="cover">
                {#if f.cover}<img src={thumbUrl(f.cover)} alt="" loading="lazy" />{:else}<FolderIcon size={30} strokeWidth={1.4} />{/if}
              </div>
              <div class="meta">
                <div class="fname" title={f.name}>{f.name}</div>
                <div class="muted small tnum">{f.count.toLocaleString()} 项{#if f.online === false} · 离线{/if}</div>
              </div>
            </a>
          {/each}
        </div>
      {/if}

      {#if vol}
        <div class="listhead">
          <span class="muted small tnum">
            {#if sub}这里和子文件夹里共 {total.toLocaleString()} 项{:else}这个文件夹里有 {here.toLocaleString()} 项{/if}
          </span>
          <span class="grow"></span>
          <label class="toggle"><input type="checkbox" bind:checked={sub} /> 含子文件夹</label>
          <div class="seg">
            <button class:on={order === 'taken'} onclick={() => (order = 'taken')}>按时间</button>
            <button class:on={order === 'name'} onclick={() => (order = 'name')}>按文件名</button>
          </div>
        </div>
      {/if}
    </div>
  {/snippet}
  {#snippet footer()}<div style:height="var(--bottom-safe)"></div>{/snippet}
</Gallery>

<SelectionBar bind:this={bar} bind:sheet {selection} all={allIds} />
{#if menu}
  <AssetMenu {menu} {selection} onopen={(id) => openViewer(id, allIds)} onsheet={(s) => (sheet = s)} onfavorite={(on) => bar?.favorite(on)} onhide={(on) => bar?.hide(on)} ondelete={() => bar?.remove()} onturn={(by) => bar?.turn(by)} onplay={() => bar?.play()} onclose={() => (menu = null)} />
{/if}

<style>
  .head { padding: 14px 20px 6px; }
  :global(.compact) .head { padding: 8px 12px 4px; }
  .crumbs { display: flex; align-items: center; gap: 4px; overflow-x: auto; white-space: nowrap; scrollbar-width: none; padding-bottom: 10px; font-size: 14px; }
  .crumbs::-webkit-scrollbar { display: none; }
  .crumbs a { display: inline-flex; align-items: center; gap: 6px; color: var(--muted); padding: 4px 8px; border-radius: 8px; }
  .crumbs a:hover { background: var(--panel); color: var(--text); }
  .crumbs a.cur { color: var(--text); font-weight: 600; }
  .crumbs :global(.sep) { color: var(--faint); flex: none; }
  .folders { display: grid; grid-template-columns: repeat(auto-fill, minmax(170px, 1fr)); gap: 14px; margin: 6px 0 18px; }
  :global(.compact) .folders { grid-template-columns: repeat(auto-fill, minmax(140px, 1fr)); gap: 10px; }
  .folder { display: flex; flex-direction: column; gap: 8px; border-radius: 14px; padding: 6px; transition: background .15s; }
  .folder:hover { background: var(--panel); }
  .folder.empty { opacity: .5; }
  .cover { aspect-ratio: 1; border-radius: 10px; overflow: hidden; background: var(--panel-2); display: grid; place-items: center; color: var(--faint); }
  .cover img { width: 100%; height: 100%; object-fit: cover; transition: transform .3s var(--ease); }
  .folder:hover .cover img { transform: scale(1.04); }
  .meta { padding: 0 4px; }
  .fname { font-size: 13.5px; font-weight: 550; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .listhead { display: flex; gap: 12px; align-items: center; margin: 4px 0 12px; flex-wrap: wrap; }
  .toggle { display: flex; align-items: center; gap: 6px; font-size: 13px; color: var(--muted); cursor: pointer; }
  .seg { display: inline-flex; background: var(--bg-2); border: 1px solid var(--line); border-radius: 10px; padding: 3px; gap: 2px; }
  .seg button { border: 0; background: transparent; padding: 4px 12px; border-radius: 7px; font-size: 13px; color: var(--muted); }
  .seg button.on { background: var(--panel-3); color: var(--text); }
</style>

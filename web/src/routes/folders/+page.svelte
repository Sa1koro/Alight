<script lang="ts">
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { api, thumbUrl, type Folder, type TimelineAsset } from '$lib/api';
  import { justify } from '$lib/justify';
  import Tile from '$lib/Tile.svelte';
  import FilterBar from '$lib/FilterBar.svelte';
  import { filter, filterQuery } from '$lib/filter.svelte';
  import { openViewer } from '$lib/viewer-state.svelte';

  const ROW_H = 170;
  const PAGE = 300;

  const vol = $derived(page.url.searchParams.get('vol'));
  const dir = $derived(page.url.searchParams.get('dir') ?? '');
  const scope = $derived(vol ? { dir: `${vol}:${dir}` } : {});

  let roots = $state<Folder[]>([]);
  let children = $state<Folder[]>([]);
  let here = $state(0);
  let items = $state<TimelineAsset[]>([]);
  let total = $state(0);
  let order = $state<'name' | 'taken'>('name');
  let sub = $state(false);
  let width = $state(1000);
  let error = $state('');
  let busy = $state(false);

  const baseQuery = $derived(filterQuery({ ...filter.f, dir: undefined }));

  let gen = 0;
  $effect(() => {
    const q = baseQuery;
    const v = vol;
    const d = dir;
    const o = order;
    const s = sub;
    const my = ++gen;
    error = '';
    (async () => {
      try {
        const top = await api.folders(q);
        if (my !== gen) return;
        roots = top.children;
        if (!v) {
          children = top.children;
          here = 0;
          items = [];
          total = 0;
          return;
        }
        const res = await api.folders(filterQuery({ ...filter.f, dir: undefined }, { vol: v, dir: d }));
        if (my !== gen) return;
        children = res.children;
        here = res.here;
        const list = await api.list(
          filterQuery(filter.f, { dir: `${v}:${d}`, sub: s ? '1' : '0', order: o, limit: String(PAGE), offset: '0' })
        );
        if (my !== gen) return;
        items = list.items;
        total = list.total;
      } catch (e) {
        if (my === gen) error = String(e);
      }
    })();
  });

  async function more() {
    busy = true;
    try {
      const list = await api.list(
        filterQuery(filter.f, {
          dir: `${vol}:${dir}`,
          sub: sub ? '1' : '0',
          order,
          limit: String(PAGE),
          offset: String(items.length)
        })
      );
      items = [...items, ...list.items];
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }

  function open(f: Folder) {
    goto(`/folders?vol=${f.vol}&dir=${encodeURIComponent(f.dir)}`);
  }

  // Breadcrumb: library root, then each folder below it.
  const crumbs = $derived.by(() => {
    if (!vol) return [];
    const root = roots
      .filter((r) => String(r.vol) === vol && (r.dir === '' || dir === r.dir || dir.startsWith(r.dir + '/')))
      .sort((a, b) => b.dir.length - a.dir.length)[0];
    const out: { name: string; vol: string; dir: string }[] = [];
    let base = '';
    if (root) {
      out.push({ name: root.name, vol, dir: root.dir });
      base = root.dir;
    }
    const rest = base ? dir.slice(base.length).replace(/^\//, '') : dir;
    let acc = base;
    for (const part of rest.split('/').filter(Boolean)) {
      acc = acc ? `${acc}/${part}` : part;
      out.push({ name: part, vol, dir: acc });
    }
    return out;
  });

  const ids = $derived(items.map((a) => a.id));
</script>

<div class="page" bind:clientWidth={width}>
  <div class="head">
    <nav class="crumbs">
      <a href="/folders">全部素材文件夹</a>
      {#each crumbs as c, i}
        <span class="sep">›</span>
        {#if i === crumbs.length - 1}<b>{c.name}</b>{:else}<a href={`/folders?vol=${c.vol}&dir=${encodeURIComponent(c.dir)}`}>{c.name}</a>{/if}
      {/each}
    </nav>
    <FilterBar {scope} />
  </div>

  {#if error}<p class="bad">{error}</p>{/if}

  {#if !vol && roots.length === 0}
    <p class="muted">还没有添加素材文件夹。到 <a href="/settings">素材文件夹</a> 设置页添加。</p>
  {/if}

  {#if children.length}
    <div class="folders">
      {#each children as f (f.dir + f.vol)}
        <button class="folder" onclick={() => open(f)} disabled={f.count === 0}>
          <div class="cover">
            {#if f.cover}<img src={thumbUrl(f.cover)} alt="" loading="lazy" />{:else}<span>📁</span>{/if}
          </div>
          <div class="fname" title={f.name}>{f.name}</div>
          <div class="muted small">{f.count.toLocaleString()} 项{#if f.online === false} · 离线{/if}</div>
        </button>
      {/each}
    </div>
  {/if}

  {#if vol}
    <div class="listhead">
      <span class="muted">
        {#if sub}这里和子文件夹里共 {total.toLocaleString()} 项{:else}这个文件夹里有 {here.toLocaleString()} 项{/if}
      </span>
      <span class="grow"></span>
      <label class="small"><input type="checkbox" bind:checked={sub} /> 包含子文件夹</label>
      <select bind:value={order}>
        <option value="name">按文件名</option>
        <option value="taken">按拍摄时间</option>
      </select>
    </div>
    {#each justify(items, width - 8, ROW_H) as row}
      <div class="row">
        {#each row as t (t.a.id)}
          <Tile tile={t} onopen={(id) => openViewer(id, ids)} />
        {/each}
      </div>
    {/each}
    {#if items.length < total}
      <button class="more" disabled={busy} onclick={more}>再显示 {Math.min(PAGE, total - items.length)} 项</button>
    {/if}
  {/if}
</div>

<style>
  .page { padding: 8px 16px 64px; }
  .head { position: sticky; top: 0; z-index: 3; background: var(--bg); margin: 0 -16px; padding: 8px 16px 0;
    border-bottom: 1px solid var(--line); }
  .crumbs { font-size: 14px; display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }
  .crumbs a { color: var(--accent); }
  .sep { color: var(--muted); }
  .folders { display: grid; grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)); gap: 12px; margin: 16px 0; }
  .folder { background: var(--panel); border: 1px solid var(--line); border-radius: 8px; padding: 6px; text-align: left; }
  .folder:hover:not(:disabled) { border-color: var(--accent); }
  .cover { aspect-ratio: 4 / 3; border-radius: 4px; overflow: hidden; background: var(--panel-2); display: grid; place-items: center; font-size: 32px; }
  .cover img { width: 100%; height: 100%; object-fit: cover; }
  .fname { margin-top: 6px; font-size: 13px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .small { font-size: 12px; }
  .listhead { display: flex; gap: 12px; align-items: center; margin: 16px 0 8px; }
  .grow { flex: 1; }
  .row { display: flex; gap: 4px; margin-bottom: 4px; }
  .more { margin: 16px auto; display: block; }
  .bad { color: var(--bad); }
</style>

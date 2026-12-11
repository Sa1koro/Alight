<script lang="ts">
  import { api, type Facet } from './api';
  import { filter, filterQuery, activeCount, kindNames, type Filter } from './filter.svelte';

  // Extra fixed query fields (e.g. the folder being viewed) so counts match what is on screen.
  let { scope = {} }: { scope?: Record<string, string | undefined> } = $props();

  type ListKey = 'kind' | 'model' | 'lens' | 'ext';
  const lists: { key: ListKey; label: string }[] = [
    { key: 'kind', label: '类型' },
    { key: 'model', label: '相机' },
    { key: 'lens', label: '镜头' },
    { key: 'ext', label: '格式' }
  ];

  let open = $state<string | null>(null);
  let facets = $state<Record<string, Facet[]> | null>(null);
  let loading = $state(false);
  let search = $state('');
  let q = $state(filter.f.q ?? '');
  let bar: HTMLDivElement;

  let seq = 0;
  async function loadFacets() {
    const my = ++seq;
    loading = true;
    try {
      const f = await api.facets(filterQuery(filter.f, scope));
      if (my === seq) facets = f;
    } catch {}
    if (my === seq) loading = false;
  }

  function toggleOpen(name: string) {
    open = open === name ? null : name;
    search = '';
    if (open) loadFacets();
  }

  function set(patch: Partial<Filter>) {
    filter.f = { ...filter.f, ...patch };
    if (open) loadFacets();
  }

  function toggleValue(key: ListKey, v: string) {
    const cur = filter.f[key] ?? [];
    set({ [key]: cur.includes(v) ? cur.filter((x) => x !== v) : [...cur, v] });
  }

  let qTimer: ReturnType<typeof setTimeout>;
  function onSearch() {
    clearTimeout(qTimer);
    qTimer = setTimeout(() => set({ q: q.trim() || undefined }), 350);
  }

  function clearAll() {
    filter.f = filter.f.dir ? { dir: filter.f.dir } : {};
    q = '';
    if (open) loadFacets();
  }

  function labelOf(key: ListKey, v: string) {
    if (key === 'kind') return kindNames[v] ?? v;
    if (v === '(none)') return '未知';
    return facets?.[key]?.find((x) => x.value === v)?.label ?? v;
  }

  function summary(key: ListKey) {
    const v = filter.f[key] ?? [];
    if (!v.length) return '';
    return v.length === 1 ? labelOf(key, v[0]) : `${v.length} 项`;
  }

  const timeSummary = $derived.by(() => {
    const { from, to } = filter.f;
    if (!from && !to) return '';
    if (from && to && from === to) return from;
    return `${from ?? '…'} ~ ${to ?? '…'}`;
  });

  function shown(key: string): Facet[] {
    const all = facets?.[key] ?? [];
    const s = search.trim().toLowerCase();
    return s ? all.filter((x) => x.label.toLowerCase().includes(s)) : all;
  }

  function onDocClick(e: MouseEvent) {
    if (open && bar && !bar.contains(e.target as Node)) open = null;
  }
</script>

<svelte:document onclick={onDocClick} />

<div class="fbar" bind:this={bar}>
  <input class="search" type="search" placeholder="搜索文件名或路径" bind:value={q} oninput={onSearch} />

  {#each lists as l}
    <div class="pop">
      <button class="pill" class:on={(filter.f[l.key] ?? []).length > 0} onclick={() => toggleOpen(l.key)}>
        {l.label}{#if summary(l.key)}<span class="val">· {summary(l.key)}</span>{/if} ▾
      </button>
      {#if open === l.key}
        <div class="panel">
          {#if (facets?.[l.key]?.length ?? 0) > 8}
            <input class="psearch" placeholder="查找…" bind:value={search} />
          {/if}
          {#if !facets && loading}<div class="muted pad">正在统计…</div>{/if}
          <div class="opts">
            {#each shown(l.key) as o (o.value)}
              <label class="opt">
                <input
                  type="checkbox"
                  checked={(filter.f[l.key] ?? []).includes(o.value)}
                  onchange={() => toggleValue(l.key, o.value)}
                />
                <span class="lab">{l.key === 'kind' ? (kindNames[o.value] ?? o.label) : o.label}</span>
                <span class="cnt">{o.count.toLocaleString()}</span>
              </label>
            {:else}
              {#if facets}<div class="muted pad">没有可选项</div>{/if}
            {/each}
          </div>
          {#if (filter.f[l.key] ?? []).length}
            <button class="link" onclick={() => set({ [l.key]: [] })}>清除{l.label}</button>
          {/if}
        </div>
      {/if}
    </div>
  {/each}

  <div class="pop">
    <button class="pill" class:on={!!timeSummary} onclick={() => toggleOpen('time')}>
      时间{#if timeSummary}<span class="val">· {timeSummary}</span>{/if} ▾
    </button>
    {#if open === 'time'}
      <div class="panel wide">
        <div class="years">
          {#each facets?.year ?? [] as y (y.value)}
            <button
              class="chip"
              class:on={filter.f.from === y.value && filter.f.to === y.value}
              onclick={() => set({ from: y.value === '(none)' ? undefined : y.value, to: y.value === '(none)' ? undefined : y.value })}
              >{y.value === '(none)' ? '未知' : y.value} <span class="cnt">{y.count.toLocaleString()}</span></button
            >
          {/each}
        </div>
        <div class="range">
          <label>从 <input type="date" value={filter.f.from ?? ''} onchange={(e) => set({ from: e.currentTarget.value || undefined })} /></label>
          <label>到 <input type="date" value={filter.f.to ?? ''} onchange={(e) => set({ to: e.currentTarget.value || undefined })} /></label>
        </div>
        {#if timeSummary}<button class="link" onclick={() => set({ from: undefined, to: undefined })}>清除时间</button>{/if}
      </div>
    {/if}
  </div>

  <div class="pop">
    <button class="pill" class:on={!!filter.f.gps || !!filter.f.date || !!filter.f.favorite} onclick={() => toggleOpen('more')}>
      更多{#if filter.f.gps || filter.f.date || filter.f.favorite}<span class="val">· 已设</span>{/if} ▾
    </button>
    {#if open === 'more'}
      <div class="panel">
        <div class="group">位置</div>
        {#each [['', '全部'], ['yes', '有位置'], ['no', '无位置']] as [v, t]}
          <label class="opt">
            <input type="radio" name="gps" checked={(filter.f.gps ?? '') === v} onchange={() => set({ gps: v || undefined })} />
            <span class="lab">{t}</span>
            <span class="cnt">{v ? (facets?.gps?.find((x) => x.value === v)?.count ?? '').toLocaleString() : ''}</span>
          </label>
        {/each}
        <div class="group">拍摄时间来源</div>
        {#each [['', '全部'], ['exact', '照片自带的拍摄时间'], ['guess', '根据文件名或修改时间推测']] as [v, t]}
          <label class="opt">
            <input type="radio" name="date" checked={(filter.f.date ?? '') === v} onchange={() => set({ date: v || undefined })} />
            <span class="lab">{t}</span>
          </label>
        {/each}
        <div class="group">其他</div>
        <label class="opt">
          <input type="checkbox" checked={!!filter.f.favorite} onchange={(e) => set({ favorite: e.currentTarget.checked || undefined })} />
          <span class="lab">只看收藏</span>
        </label>
      </div>
    {/if}
  </div>

  {#if activeCount() > 0}
    <button class="link clear" onclick={clearAll}>清除筛选</button>
  {/if}
</div>

<style>
  .fbar { display: flex; flex-wrap: wrap; gap: 6px; align-items: center; padding: 8px 0; }
  .search { width: 200px; }
  .pop { position: relative; }
  .pill { border-radius: 999px; padding: 4px 12px; font-size: 13px; white-space: nowrap; }
  .pill.on { border-color: var(--accent); color: var(--accent); }
  .val { margin-left: 4px; max-width: 160px; overflow: hidden; text-overflow: ellipsis; display: inline-block; vertical-align: bottom; }
  .panel { position: absolute; top: calc(100% + 6px); left: 0; z-index: 30; min-width: 240px; max-width: 360px;
    background: var(--panel); border: 1px solid var(--line); border-radius: 8px; padding: 8px;
    box-shadow: 0 8px 24px rgba(0,0,0,.4); }
  .panel.wide { min-width: 340px; }
  .opts { max-height: 320px; overflow: auto; }
  .opt { display: flex; align-items: center; gap: 8px; padding: 4px 6px; border-radius: 4px; cursor: pointer; font-size: 13px; }
  .opt:hover { background: var(--panel-2); }
  .lab { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .cnt { color: var(--muted); font-size: 12px; font-variant-numeric: tabular-nums; }
  .psearch { width: 100%; box-sizing: border-box; margin-bottom: 6px; }
  .group { font-size: 12px; color: var(--muted); margin: 8px 6px 2px; }
  .years { display: flex; flex-wrap: wrap; gap: 4px; max-height: 160px; overflow: auto; }
  .chip { font-size: 12px; padding: 2px 8px; border-radius: 999px; }
  .chip.on { border-color: var(--accent); color: var(--accent); }
  .range { display: flex; gap: 8px; margin-top: 8px; font-size: 13px; color: var(--muted); }
  .link { background: none; border: 0; color: var(--accent); font-size: 13px; padding: 6px; }
  .pad { padding: 6px; }
</style>

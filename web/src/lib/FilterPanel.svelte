<script lang="ts">
  // All filters in one panel (drawer on desktop, bottom sheet on phones). Counts update live.
  import { untrack } from 'svelte';
  import { api, faceUrl, type Facet } from './api';
  import { filter, filterQuery, activeCount, kindNames, type Filter } from './filter.svelte';
  import { people, loadPeople } from './people.svelte';
  import Star from '@lucide/svelte/icons/star';
  import Search from '@lucide/svelte/icons/search';

  let { scope = {} }: { scope?: Record<string, string | undefined> } = $props();

  let facets = $state<Record<string, Facet[]> | null>(null);
  let error = $state('');
  let retry = $state(0);
  const query = $derived(filterQuery(filter.f, scope));
  $effect(() => {
    const q = query;
    retry;
    error = '';
    let cancelled = false;
    const delay = untrack(() => (facets ? 200 : 0));
    const timer = setTimeout(async () => {
      try {
        const f = await api.facets(q);
        if (!cancelled) facets = f;
      } catch (e) {
        if (!cancelled) error = String(e);
      }
    }, delay);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  });

  function set(patch: Partial<Filter>) {
    filter.f = { ...filter.f, ...patch };
  }
  type ListKey = 'kind' | 'model' | 'lens' | 'ext' | 'tag' | 'place' | 'person';
  function toggle(key: ListKey, v: string) {
    const cur = filter.f[key] ?? [];
    set({ [key]: cur.includes(v) ? cur.filter((x) => x !== v) : [...cur, v] });
  }
  const on = (key: ListKey, v: string) => (filter.f[key] ?? []).includes(v);

  // Where the choices come from, and the filter field they set.
  const lists: { key: string; field: ListKey; label: string }[] = [
    { key: 'country', field: 'place', label: '国家和地区' },
    { key: 'city', field: 'place', label: '城市' },
    { key: 'model', field: 'model', label: '相机与设备' },
    { key: 'lens', field: 'lens', label: '镜头' },
    { key: 'ext', field: 'ext', label: '文件格式' }
  ];
  let expanded = $state<Record<string, boolean>>({});
  loadPeople();
  const faces = $derived(expanded.person ? people.list : people.list.filter((p, i) => i < 10 || on('person', String(p.id))));
  let find = $state<Record<string, string>>({});
  function shown(key: string) {
    let all = facets?.[key] ?? [];
    const s = (find[key] ?? '').trim().toLowerCase();
    if (s) all = all.filter((x) => (x.label || x.value).toLowerCase().includes(s));
    return expanded[key] || s ? all : all.slice(0, 8);
  }
  const label = (o: Facet) => (o.value === '(none)' ? '未知' : o.label || o.value);

  const yearOn = (y: string) => filter.f.from === y && filter.f.to === y;
</script>

<div class="fp">
  <section>
    <h3>类型</h3>
    <div class="chips">
      {#each facets?.kind ?? [] as o (o.value)}
        <button class="chip" class:on={on('kind', o.value)} onclick={() => toggle('kind', o.value)}>
          {kindNames[o.value] ?? o.label}<span class="cnt">{o.count.toLocaleString()}</span>
        </button>
      {/each}
      <button class="chip" class:on={!!filter.f.favorite} onclick={() => set({ favorite: filter.f.favorite ? undefined : true })}>♥ 收藏</button>
    </div>
  </section>

  <section>
    <h3>时间</h3>
    <div class="chips scroll">
      {#each facets?.year ?? [] as y (y.value)}
        {#if y.value !== '(none)'}
          <button class="chip" class:on={yearOn(y.value)} onclick={() => (yearOn(y.value) ? set({ from: undefined, to: undefined }) : set({ from: y.value, to: y.value }))}>
            {y.value}<span class="cnt">{y.count.toLocaleString()}</span>
          </button>
        {/if}
      {/each}
    </div>
    <div class="range">
      <label><span>从</span><input type="date" value={filter.f.from?.length === 10 ? filter.f.from : ''} onchange={(e) => set({ from: e.currentTarget.value || undefined })} /></label>
      <label><span>到</span><input type="date" value={filter.f.to?.length === 10 ? filter.f.to : ''} onchange={(e) => set({ to: e.currentTarget.value || undefined })} /></label>
    </div>
  </section>

  {#if people.list.length}
    <section>
      <h3>人物 <span class="faint">选几个人就找他们同时在的照片</span></h3>
      <div class="faces">
        {#each faces as p (p.id)}
          <button class="face" class:on={on('person', String(p.id))} onclick={() => toggle('person', String(p.id))} title={p.name || '未命名'} aria-pressed={on('person', String(p.id))}>
            {#if p.face}<img src={faceUrl(p.face)} alt="" loading="lazy" />{/if}
            <span>{p.name || '未命名'}</span>
          </button>
        {/each}
      </div>
      {#if people.list.length > 10}<button class="link" onclick={() => (expanded.person = !expanded.person)}>{expanded.person ? '收起' : `显示全部 ${people.list.length} 人`}</button>{/if}
    </section>
  {/if}

  {#if (facets?.tag?.length ?? 0) > 0}
    <section>
      <h3>标签</h3>
      <div class="chips">
        {#each facets?.tag ?? [] as o (o.value)}
          <button class="chip" class:on={on('tag', o.value)} onclick={() => toggle('tag', o.value)}>
            {o.value === '(none)' ? '无标签' : '# ' + o.label}<span class="cnt">{o.count.toLocaleString()}</span>
          </button>
        {/each}
      </div>
    </section>
  {/if}

  <section>
    <h3>评分</h3>
    <div class="seg">
      {#each ['', '1', '2', '3', '4', '5'] as r}
        <button class:on={(filter.f.rating ?? '') === r} onclick={() => set({ rating: r || undefined })}>
          {#if r}{r}<Star size={12} fill="currentColor" />{#if r !== '5'}+{/if}{:else}全部{/if}
        </button>
      {/each}
    </div>
  </section>

  {#each lists as l (l.key)}
    {@const all = facets?.[l.key] ?? []}
    {#if all.length}
      <section>
        <h3>{l.label} <span class="faint">{all.length}</span></h3>
        {#if all.length > 8}
          <label class="find"><Search size={14} /><input placeholder="查找{l.label}" bind:value={find[l.key]} /></label>
        {/if}
        <div class="opts">
          {#each shown(l.key) as o (o.value)}
            <label class="opt">
              <input type="checkbox" checked={on(l.field, o.value)} onchange={() => toggle(l.field, o.value)} />
              <span class="lab">{label(o)}</span>
              <span class="cnt">{o.count.toLocaleString()}</span>
            </label>
          {/each}
        </div>
        {#if all.length > 8 && !(find[l.key] ?? '').trim()}
          <button class="link" onclick={() => (expanded[l.key] = !expanded[l.key])}>{expanded[l.key] ? '收起' : `显示全部 ${all.length} 项`}</button>
        {/if}
      </section>
    {/if}
  {/each}

  <section>
    <h3>位置信息</h3>
    <div class="seg">
      {#each [['', '全部'], ['yes', '有位置'], ['no', '无位置']] as [v, t]}
        <button class:on={(filter.f.gps ?? '') === v} onclick={() => set({ gps: v || undefined })}>{t}</button>
      {/each}
    </div>
  </section>

  <section>
    <h3>拍摄时间来源</h3>
    <div class="seg">
      {#each [['', '全部'], ['exact', '照片自带'], ['guess', '推测的']] as [v, t]}
        <button class:on={(filter.f.date ?? '') === v} onclick={() => set({ date: v || undefined })}>{t}</button>
      {/each}
    </div>
  </section>

  {#if error}
    <p class="bad" role="alert">{error} <button onclick={() => retry++}>重试</button></p>
  {:else if !facets}
    <p class="muted">正在统计…</p>
  {/if}
  {#if activeCount() > 0}<p class="muted small">{activeCount()} 个条件生效中</p>{/if}
</div>

<style>
  .fp { display: flex; flex-direction: column; gap: 4px; }
  section { padding: 10px 0 12px; border-bottom: 1px solid var(--line); }
  section:last-of-type { border-bottom: 0; }
  h3 { font-size: 13px; font-weight: 600; color: var(--muted); margin: 0 0 10px; }
  .chips { display: flex; flex-wrap: wrap; gap: 6px; }
  .chips.scroll { max-height: 112px; overflow: auto; }
  .faces { display: grid; grid-template-columns: repeat(auto-fill, minmax(58px, 1fr)); gap: 10px 6px; }
  .face { flex-direction: column; gap: 4px; padding: 0; border: 0; background: none; font-size: 12px; min-width: 0; color: var(--muted); }
  .face:hover:not(:disabled) { background: none; color: var(--text); }
  .face img { width: 48px; height: 48px; border-radius: 50%; object-fit: cover; outline: 2px solid transparent; outline-offset: 2px; }
  .face.on { color: var(--accent); font-weight: 600; } .face.on img { outline-color: var(--accent); }
  .face span { max-width: 100%; overflow: hidden; text-overflow: ellipsis; }
  .range { display: flex; gap: 8px; margin-top: 10px; }
  .range label { flex: 1; display: flex; align-items: center; gap: 6px; font-size: 13px; color: var(--muted); }
  .range input { flex: 1; width: 100%; }
  .seg { display: inline-flex; background: var(--bg-2); border: 1px solid var(--line); border-radius: 10px; padding: 3px; gap: 2px; flex-wrap: wrap; }
  .seg button { border: 0; background: transparent; padding: 5px 12px; border-radius: 7px; font-size: 13px; color: var(--muted); gap: 2px; }
  .seg button.on { background: var(--panel-3); color: var(--text); box-shadow: 0 1px 3px rgba(0,0,0,.2); }
  .find { display: flex; align-items: center; gap: 6px; background: var(--bg-2); border: 1px solid var(--line); border-radius: 8px;
    padding: 0 10px; margin-bottom: 6px; color: var(--muted); }
  .find input { border: 0; background: transparent; padding: 7px 0; flex: 1; }
  .opts { display: flex; flex-direction: column; }
  .opt { display: flex; align-items: center; gap: 10px; padding: 7px 6px; border-radius: 6px; cursor: pointer; font-size: 13.5px; }
  .opt:hover { background: var(--panel-2); }
  .lab { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .cnt { color: var(--muted); font-size: 12px; font-variant-numeric: tabular-nums; }
</style>

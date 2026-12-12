<script lang="ts">
  import { api, ops, type Month, type OpView, type Root, type TimelineAsset } from '$lib/api';
  import OpDialog from '$lib/OpDialog.svelte';
  import FilterBar from '$lib/FilterBar.svelte';
  import { filter, filterQuery, activeCount } from '$lib/filter.svelte';
  import { live } from '$lib/live.svelte';
  import { untrack } from 'svelte';
  import { justify } from '$lib/justify';
  import Tile from '$lib/Tile.svelte';
  import { openViewer } from '$lib/viewer-state.svelte';

  const ROW_H = 180;
  let months = $state<Month[]>([]);
  let loaded = $state<Record<string, TimelineAsset[]>>({});
  let width = $state(1000);
  let error = $state('');
  let ready = $state(false);

  // Reload whenever the shared filter changes. The timeline itself never shows a folder scope.
  const query = $derived(filterQuery({ ...filter.f, dir: undefined }));
  let gen = 0;
  let epoch = $state(0); // re-mounts month sections (and their observers) after a filter change
  $effect(() => {
    const q = query;
    const my = ++gen;
    loading.clear();
    api
      .months(q)
      .then((m) => {
        if (my !== gen) return;
        loaded = {};
        months = m;
        epoch++;
        error = '';
        ready = true;
      })
      .catch((e) => {
        error = String(e);
        ready = true;
      });
  });

  // Library changed during a scan: refresh month counts and the months already on screen, in place.
  let firstTick = true;
  $effect(() => {
    live.tick;
    if (firstTick) {
      firstTick = false;
      return;
    }
    untrack(() => refreshInPlace());
  });
  async function refreshInPlace() {
    const q = query;
    const my = gen;
    const m = await api.months(q);
    if (my !== gen) return;
    months = m;
    for (const ym of Object.keys(loaded)) {
      if (!m.some((x) => x.month === ym)) continue;
      api.month(ym, q).then((items) => {
        if (my === gen) loaded[ym] = items;
      });
    }
  }

  const loading = new Set<string>();
  async function load(ym: string) {
    if (loaded[ym] || loading.has(ym)) return;
    const my = gen;
    loading.add(ym);
    try {
      const items = await api.month(ym, query);
      if (my === gen) loaded[ym] = items;
    } finally {
      loading.delete(ym);
    }
  }

  function observe(node: HTMLElement, ym: string) {
    const io = new IntersectionObserver((es) => es.some((e) => e.isIntersecting) && load(ym), { rootMargin: '1500px 0px' });
    io.observe(node);
    return { destroy: () => io.disconnect() };
  }

  function estimate(count: number) {
    const perRow = Math.max(1, Math.floor(width / (ROW_H * 1.2)));
    return Math.ceil(count / perRow) * (ROW_H + 4) + 40;
  }

  function byDay(items: TimelineAsset[]) {
    const days: { day: string; items: TimelineAsset[] }[] = [];
    for (const a of items) {
      const d = a.taken?.slice(0, 10) ?? '未知日期';
      if (days.at(-1)?.day !== d) days.push({ day: d, items: [] });
      days.at(-1)!.items.push(a);
    }
    return days;
  }

  const allIds = $derived(months.flatMap((m) => (loaded[m.month] ?? []).map((a) => a.id)));
  const years = $derived([...new Set(months.map((m) => m.month.slice(0, 4)))]);

  // Selection: click the corner check (or Ctrl/Shift-click) to select; Shift extends a range.
  let selected = $state(new Set<number>());
  let lastPick: number | null = null;
  const selecting = $derived(selected.size > 0);
  function toggle(id: number, shift: boolean) {
    const next = new Set(selected);
    if (shift && lastPick !== null) {
      const a = allIds.indexOf(lastPick);
      const b = allIds.indexOf(id);
      if (a >= 0 && b >= 0) for (const x of allIds.slice(Math.min(a, b), Math.max(a, b) + 1)) next.add(x);
    } else if (next.has(id)) next.delete(id);
    else next.add(id);
    lastPick = id;
    selected = next;
  }
  function clearSel() {
    selected = new Set();
    lastPick = null;
  }

  let moveOpen = $state(false);
  let dest = $state('');
  let note = $state('');
  let roots = $state<Root[]>([]);
  let planning = $state(false);
  let moveError = $state('');
  let plan = $state<OpView | null>(null);
  async function openMove() {
    moveOpen = true;
    moveError = '';
    roots = await api.roots().catch(() => []);
    if (!dest && roots.length) dest = roots[0].path;
  }
  async function planMove() {
    planning = true;
    moveError = '';
    try {
      plan = await ops.planMove([...selected], dest.trim(), note.trim() || undefined);
      moveOpen = false;
    } catch (e) {
      moveError = String(e);
    }
    planning = false;
  }
  async function reloadLoaded() {
    months = await api.months(query);
    const keys = Object.keys(loaded);
    loaded = {};
    for (const k of keys) load(k);
  }

  function monthTitle(ym: string) {
    if (ym === 'unknown') return '未知时间';
    const [y, m] = ym.split('-');
    return `${y} 年 ${Number(m)} 月`;
  }
  function dayTitle(d: string) {
    const dt = new Date(d + 'T00:00:00');
    if (isNaN(+dt)) return d;
    return dt.toLocaleDateString('zh-CN', { month: 'long', day: 'numeric', weekday: 'short' });
  }
  function jump(y: string) {
    const m = months.find((x) => x.month.startsWith(y));
    if (m) document.getElementById('m-' + m.month)?.scrollIntoView();
  }
</script>

<div class="page">
  <div class="content" bind:clientWidth={width}>
    {#if selecting}
      <div class="selbar">
        <button onclick={clearSel}>✕</button>
        <span>已选 <b>{selected.size}</b> 项</span>
        <span class="grow"></span>
        <button class="primary" onclick={openMove}>移动到文件夹…</button>
      </div>
    {/if}
    {#if !selecting}<div class="filters"><FilterBar /></div>{/if}
    {#if error}
      <p class="muted">无法连接后台服务：{error}</p>
    {:else if ready && months.length === 0 && activeCount() > 0}
      <div class="empty"><p class="muted">没有符合筛选条件的照片或视频。</p></div>
    {:else if ready && months.length === 0}
      <div class="empty">
        <h2>还没有素材</h2>
        <p class="muted">到 <a href="/settings">素材文件夹</a> 添加硬盘上的文件夹并开始扫描。文件会留在原地，不会被复制或移动。</p>
      </div>
    {/if}
    {#key epoch}
    {#each months as m (m.month)}
      <section id={'m-' + m.month} use:observe={m.month} style:min-height={loaded[m.month] ? null : estimate(m.count) + 'px'}>
        <h2>{monthTitle(m.month)} <span class="muted">{m.count}</span></h2>
        {#if loaded[m.month]}
          {#each byDay(loaded[m.month]) as d (d.day)}
            <h3>{dayTitle(d.day)}</h3>
            {#each justify(d.items, width - 8, ROW_H) as row}
              <div class="row">
                {#each row as t (t.a.id)}
                  <Tile
                    tile={t}
                    onopen={(id) => openViewer(id, allIds)}
                    selected={selected.has(t.a.id)}
                    {selecting}
                    ontoggle={toggle}
                  />
                {/each}
              </div>
            {/each}
          {/each}
        {/if}
      </section>
    {/each}
    {/key}
  </div>
  {#if years.length > 1}
    <div class="scrubber">
      {#each years as y}
        <button onclick={() => jump(y)}>{y === 'unkn' ? '?' : y}</button>
      {/each}
    </div>
  {/if}
</div>

{#if moveOpen}
  <div class="backdrop">
    <div class="dialog">
      <h2>移动 {selected.size} 项到文件夹</h2>
      <p class="muted">
        目标文件夹必须在已添加的素材文件夹里，且和原文件在同一块硬盘上。Live Photo、RAW+JPG、XMP 等配套文件会一起移动；
        同名不会覆盖，会自动加 (1)、(2)。下一步会先列出计划，确认后才动硬盘。
      </p>
      <label>目标文件夹<input bind:value={dest} list="roots" placeholder="例如 E:\照片\2023 旅行" /></label>
      <datalist id="roots">{#each roots as r}<option value={r.path}></option>{/each}</datalist>
      <label>备注（可选）<input bind:value={note} placeholder="例如 整理 2023 年旅行照片" /></label>
      {#if moveError}<p class="bad">{moveError}</p>{/if}
      <div class="actions">
        <button onclick={() => (moveOpen = false)}>取消</button>
        <button class="primary" disabled={planning || !dest.trim()} onclick={planMove}>生成计划</button>
      </div>
    </div>
  </div>
{/if}
{#if plan}
  <OpDialog
    {plan}
    onclose={(changed) => {
      plan = null;
      if (changed) {
        clearSel();
        reloadLoaded();
      }
    }}
  />
{/if}

<style>
  .filters { position: sticky; top: 0; z-index: 3; background: var(--bg); margin: 0 -16px; padding: 0 16px;
    border-bottom: 1px solid var(--line); }
  .selbar { position: sticky; top: 0; z-index: 2; display: flex; gap: 12px; align-items: center; padding: 8px 12px;
    margin: 0 -16px; background: var(--panel); border-bottom: 1px solid var(--line); }
  .selbar .grow { flex: 1; }
  .backdrop { position: fixed; inset: 0; background: rgba(0,0,0,.6); display: grid; place-items: center; z-index: 50; }
  .dialog { background: var(--panel); border: 1px solid var(--line); border-radius: 8px; padding: 20px; width: min(560px, 92vw); }
  .dialog label { display: block; margin: 12px 0; font-size: 13px; color: var(--muted); }
  .dialog input { display: block; width: 100%; margin-top: 4px; box-sizing: border-box; }
  .actions { display: flex; justify-content: flex-end; gap: 8px; margin-top: 16px; }
  .bad { color: var(--bad); }
  .page { display: flex; }
  .content { flex: 1; min-width: 0; padding: 8px 16px 64px; }
  section h2 { font-size: 18px; font-weight: 600; margin: 20px 0 4px; }
  h3 { font-size: 13px; font-weight: 500; color: var(--muted); margin: 12px 0 6px; }
  .row { display: flex; gap: 4px; margin-bottom: 4px; }
  .scrubber { position: sticky; top: 0; height: 100vh; width: 56px; flex: none; display: flex; flex-direction: column;
    gap: 2px; padding: 12px 4px; overflow: auto; border-left: 1px solid var(--line); }
  .scrubber button { background: none; border: 0; color: var(--muted); font-size: 12px; padding: 2px; }
  .scrubber button:hover { color: var(--text); }
  .empty { max-width: 520px; margin: 15vh auto; text-align: center; }
  .empty a { color: var(--accent); }
</style>

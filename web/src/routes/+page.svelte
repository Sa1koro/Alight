<script lang="ts">
  import { onMount } from 'svelte';
  import { api, type Month, type TimelineAsset } from '$lib/api';
  import { justify } from '$lib/justify';
  import Tile from '$lib/Tile.svelte';
  import { openViewer } from '$lib/viewer-state.svelte';

  const ROW_H = 180;
  let months = $state<Month[]>([]);
  let loaded = $state<Record<string, TimelineAsset[]>>({});
  let width = $state(1000);
  let error = $state('');
  let ready = $state(false);

  onMount(async () => {
    try {
      months = await api.months();
    } catch (e) {
      error = String(e);
    }
    ready = true;
  });

  const loading = new Set<string>();
  async function load(ym: string) {
    if (loaded[ym] || loading.has(ym)) return;
    loading.add(ym);
    try {
      loaded[ym] = await api.month(ym);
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
    {#if error}
      <p class="muted">无法连接后台服务：{error}</p>
    {:else if ready && months.length === 0}
      <div class="empty">
        <h2>还没有素材</h2>
        <p class="muted">到 <a href="/settings">素材文件夹</a> 添加硬盘上的文件夹并开始扫描。文件会留在原地，不会被复制或移动。</p>
      </div>
    {/if}
    {#each months as m (m.month)}
      <section id={'m-' + m.month} use:observe={m.month} style:min-height={loaded[m.month] ? null : estimate(m.count) + 'px'}>
        <h2>{monthTitle(m.month)} <span class="muted">{m.count}</span></h2>
        {#if loaded[m.month]}
          {#each byDay(loaded[m.month]) as d (d.day)}
            <h3>{dayTitle(d.day)}</h3>
            {#each justify(d.items, width - 8, ROW_H) as row}
              <div class="row">
                {#each row as t (t.a.id)}
                  <Tile tile={t} onopen={(id) => openViewer(id, allIds)} />
                {/each}
              </div>
            {/each}
          {/each}
        {/if}
      </section>
    {/each}
  </div>
  {#if years.length > 1}
    <div class="scrubber">
      {#each years as y}
        <button onclick={() => jump(y)}>{y === 'unkn' ? '?' : y}</button>
      {/each}
    </div>
  {/if}
</div>

<style>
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

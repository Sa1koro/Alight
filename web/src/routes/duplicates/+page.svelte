<script lang="ts">
  import { onMount } from 'svelte';
  import { api, ops, fmtBytes, thumbUrl, type OpView } from '$lib/api';
  import { openViewer } from '$lib/viewer-state.svelte';
  import OpDialog from '$lib/OpDialog.svelte';
  import { ui } from '$lib/ui.svelte';
  import Check from '@lucide/svelte/icons/check';
  import ChevronLeft from '@lucide/svelte/icons/chevron-left';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import ShieldCheck from '@lucide/svelte/icons/shield-check';

  let data = $state<any>(null);
  let offset = $state(0);
  let selected = $state<Record<number, boolean>>({});
  let plan = $state<OpView | null>(null);
  let error = $state('');

  async function load() {
    try {
      data = await api.duplicates(offset);
      const s: Record<number, boolean> = {};
      for (const g of data.groups) for (const m of g.members) s[m.file_id] = !m.suggested_keep && m.online;
      selected = s;
      error = '';
    } catch (e) {
      error = String(e);
    }
  }
  onMount(load);

  const chosen = $derived(Object.entries(selected).filter(([, v]) => v).map(([k]) => Number(k)));
  const chosenBytes = $derived(
    data ? data.groups.reduce((n: number, g: any) => n + g.size * g.members.filter((m: any) => selected[m.file_id]).length, 0) : 0
  );

  async function planIt() {
    error = '';
    try {
      plan = await ops.planQuarantine(chosen, '清理完全相同的重复文件');
    } catch (e) {
      error = String(e);
    }
  }
  function page(d: number) {
    offset = Math.max(0, offset + d * 100);
    load();
    document.querySelector('main')?.scrollTo({ top: 0 });
  }
  // Split a path into folder and file name so the name stands out.
  const split = (p: string) => {
    const i = Math.max(p.lastIndexOf('\\'), p.lastIndexOf('/'));
    return [p.slice(0, i + 1), p.slice(i + 1)];
  };
</script>

<div class="page-pad">
  <h1 class="page-title">重复文件</h1>
  {#if error}<p class="bad">{error}</p>{/if}
  {#if data}
    <p class="muted lead">
      找到 <b>{data.total.toLocaleString()}</b> 组内容完全相同的文件，多出来的副本共占 <b>{fmtBytes(data.wasted_bytes)}</b>。
      已默认勾选建议清理的副本。清理是把文件移进所在素材文件夹的隔离区，不会删除，可以在「操作记录」里撤销。
      隔离区里的文件仍然占着空间，确认不要了再到<a href="/quarantine">隔离区</a>永久删除。
    </p>

    {#each data.groups as g (g.id)}
      <div class="group card">
        {#if g.members[0]?.asset_id}
          <button class="thumb" onclick={() => openViewer(g.members[0].asset_id, [g.members[0].asset_id])}>
            <img src={thumbUrl(g.members[0].asset_id)} alt="" loading="lazy" />
          </button>
        {/if}
        <div class="members">
          <div class="muted small tnum">{fmtBytes(g.size)} × {g.members.length} 份</div>
          {#each g.members as m (m.file_id)}
            {@const [folder, name] = split(m.path)}
            <label class="m" class:on={selected[m.file_id]} class:off={!m.online}>
              <input type="checkbox" bind:checked={selected[m.file_id]} disabled={!m.online} />
              <div class="p">
                <div class="name">
                  {name}
                  {#if m.suggested_keep}<span class="tag keep"><ShieldCheck size={12} />建议保留</span>{/if}
                  {#if !m.online}<span class="tag offl">离线</span>{/if}
                </div>
                <div class="mono folder">{folder}</div>
              </div>
            </label>
          {/each}
        </div>
      </div>
    {:else}
      <div class="none"><Check size={32} /><p>没有发现重复文件。</p></div>
    {/each}

    {#if data.total > 100}
      <div class="pager">
        <button disabled={offset === 0} onclick={() => page(-1)}><ChevronLeft size={16} />上一页</button>
        <span class="muted tnum">{offset + 1} – {Math.min(offset + 100, data.total)} / {data.total.toLocaleString()}</span>
        <button disabled={offset + 100 >= data.total} onclick={() => page(1)}>下一页<ChevronRight size={16} /></button>
      </div>
    {/if}
  {:else if !error}
    <p class="muted">正在加载…</p>
  {/if}
</div>

{#if data?.total}
  <div class="action glass" class:compact={ui.compact}>
    <span class="tnum">已选 <b>{chosen.length}</b> 个副本 · {fmtBytes(chosenBytes)}</span>
    <span class="grow"></span>
    <button class="primary" disabled={!chosen.length} onclick={planIt}>移入隔离区…</button>
  </div>
{/if}

{#if plan}
  <OpDialog {plan} onclose={(changed) => ((plan = null), changed && load())} />
{/if}

<style>
  .lead { max-width: 760px; line-height: 1.7; margin-bottom: 20px; }
  .lead a { color: var(--accent); }
  .lead a:hover { text-decoration: underline; }
  .group { display: flex; gap: 16px; padding: 14px; margin-bottom: 12px; }
  .thumb { padding: 0; border: 0; width: 120px; height: 120px; flex: none; border-radius: 10px; overflow: hidden; background: var(--panel-2); }
  .thumb img { width: 100%; height: 100%; object-fit: cover; }
  .members { min-width: 0; flex: 1; display: flex; flex-direction: column; gap: 6px; }
  .m { display: flex; gap: 12px; align-items: flex-start; cursor: pointer; padding: 8px 10px; border-radius: 10px; border: 1px solid transparent; }
  .m:hover { background: var(--panel-2); }
  .m.on { border-color: rgba(239,93,85,.4); background: rgba(239,93,85,.07); }
  .m.off { opacity: .55; }
  .m input { margin-top: 3px; flex: none; }
  .p { min-width: 0; }
  .name { font-weight: 550; display: flex; gap: 8px; align-items: center; flex-wrap: wrap; word-break: break-all; }
  .folder { color: var(--muted); word-break: break-all; margin-top: 2px; }
  .tag { display: inline-flex; gap: 3px; align-items: center; font-size: 11px; padding: 1px 7px; border-radius: 5px; font-weight: 600; }
  .keep { background: rgba(68,192,138,.18); color: var(--good); }
  .offl { background: rgba(239,93,85,.18); color: var(--bad); }
  .none { text-align: center; color: var(--good); margin-top: 10vh; }
  .pager { display: flex; gap: 12px; align-items: center; justify-content: center; margin: 20px 0; }
  .action { position: fixed; z-index: 30; left: calc(var(--side-w) + 24px); right: 24px; bottom: 20px; max-width: 760px; margin: 0 auto;
    display: flex; align-items: center; gap: 12px; padding: 10px 10px 10px 20px; border-radius: 16px; box-shadow: var(--shadow); }
  .action.compact { left: 10px; right: 10px; bottom: calc(72px + var(--sab)); }
  @media (max-width: 760px) {
    .group { flex-direction: column; padding: 10px; }
    .thumb { width: 100%; height: 160px; }
  }
</style>

<script lang="ts">
  // The quarantine: files set aside by duplicate cleanup and cross-drive moves. They still take
  // disk space; here they can be reviewed, put back (undo of their operation) or deleted for good.
  import { onMount } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import { ApiError, ops, fmtBytes, opStatusLabel, type OpView, type QuarantineBatch, type QuarantineView } from '$lib/api';
  import { toast } from '$lib/ui.svelte';
  import OpDialog from '$lib/OpDialog.svelte';
  import PurgeDialog from '$lib/PurgeDialog.svelte';
  import Trash from '@lucide/svelte/icons/trash-2';
  import HardDrive from '@lucide/svelte/icons/hard-drive';
  import ShieldCheck from '@lucide/svelte/icons/shield-check';
  import Check from '@lucide/svelte/icons/check';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import RotateCw from '@lucide/svelte/icons/rotate-cw';

  let view = $state<QuarantineView | null>(null);
  let error = $state('');
  let missing = $state(false);
  let loading = $state(false);
  /** Picked batches, by folder name. */
  const picked = new SvelteSet<string>();
  let purge = $state<{ op_ids?: number[]; all?: boolean } | null>(null);
  let open = $state<OpView | null>(null);

  async function refresh() {
    loading = true;
    try {
      const v = await ops.quarantine();
      // An older server has no such endpoint (and may answer with something else entirely).
      if (!Array.isArray(v?.batches)) throw new ApiError('', 404);
      view = v;
      error = '';
      missing = false;
      // Batches that are gone (emptied, restored) drop out of the selection.
      const names = new Set(v.batches.map((b) => b.name));
      for (const n of [...picked]) if (!names.has(n)) picked.delete(n);
      // A folder without an operation number only goes along with everything; if something new
      // turned up that is not picked, it cannot stay picked.
      if (!allPicked) for (const b of v.batches) if (!numeric(b)) picked.delete(b.name);
    } catch (e) {
      if (view === null && e instanceof ApiError && (e.status === 404 || e.status === 405)) missing = true;
      else error = String(e);
    }
    loading = false;
  }
  onMount(refresh);

  const numeric = (b: QuarantineBatch) => /^\d+$/.test(b.name);
  /** Something can be deleted from it now. */
  const usable = (b: QuarantineBatch) => b.online && b.files > 0;
  // A batch folder that only holds its manifest (everything was put back) takes no space: not listed.
  const batches = $derived((view?.batches ?? []).filter((b) => b.files > 0 || !b.online));
  const usableAll = $derived(batches.filter(usable));
  const chosen = $derived(batches.filter((b) => picked.has(b.name)));
  const allPicked = $derived(usableAll.length > 0 && usableAll.every((b) => picked.has(b.name)));
  const chosenFiles = $derived(chosen.reduce((n, b) => n + b.files, 0));
  const chosenBytes = $derived(chosen.reduce((n, b) => n + b.bytes, 0));

  /** A folder that is not named after an operation cannot be addressed on its own: it only goes along with everything. */
  const pickable = (b: QuarantineBatch) => usable(b) && (numeric(b) || usableAll.every((o) => o === b || picked.has(o.name)));
  function toggle(b: QuarantineBatch) {
    if (picked.has(b.name)) {
      picked.delete(b.name);
      for (const o of batches) if (!numeric(o)) picked.delete(o.name);
    } else if (pickable(b)) picked.add(b.name);
  }
  function toggleAll() {
    if (allPicked) picked.clear();
    else for (const b of usableAll) picked.add(b.name);
  }
  function startPurge() {
    if (!chosen.length) return;
    // Batches are addressed by operation number; "everything" is only sent when everything is really picked.
    if (chosen.every(numeric)) purge = { op_ids: chosen.map((b) => Number(b.name)) };
    else if (allPicked) purge = { all: true };
    else toast('有一批不是按操作编号存放的，只能在全选时一起清理。请全选，或者取消勾选它。', 'error');
  }
  async function show(b: QuarantineBatch) {
    if (b.op_id === null) return;
    try {
      open = await ops.get(b.op_id);
    } catch (e) {
      toast(String(e), 'error');
    }
  }

  const fmtTime = (s: string | null) => (s ? new Date(s).toLocaleString('zh-CN', { dateStyle: 'medium', timeStyle: 'short' }) : '');
  const what = (b: QuarantineBatch) =>
    b.kind === 'quarantine' ? '查重清理移出的重复文件' : b.kind === 'move' ? '跨盘移动后留下的原件' : b.kind === 'undo' ? '撤销移动后留下的副本' : '来源不明的文件';
</script>

<div class="page-pad">
  <h1 class="page-title">隔离区</h1>
  <p class="muted lead">
    清理重复文件、跨硬盘移动时，被替换下来的文件不会直接删除，而是先放进所在素材文件夹里的 <code>.alight-quarantine</code>，仍然占着硬盘空间。
    确认不再需要后，可以在这里永久删除，把空间腾出来；想找回来，打开那一批点“撤销”就能放回原处。
  </p>

  {#if missing}
    <p class="muted">当前运行的后台版本还不支持清理隔离区，更新栖光后这里会列出隔离区里的文件。</p>
  {:else if error}
    <p class="bad">{error}</p>
  {/if}

  {#if view}
    <div class="summary">
      <div class="card total">
        <span class="ic"><Trash size={20} /></span>
        <div>
          <div class="big tnum">{fmtBytes(view.bytes)}</div>
          <div class="muted small tnum">{view.files.toLocaleString()} 个文件 · {batches.length.toLocaleString()} 批</div>
        </div>
      </div>
      {#each view.volumes as v (v.label + v.mount)}
        <div class="card vol" class:off={v.mount === null}>
          <span class="ic"><HardDrive size={18} /></span>
          <div class="vm">
            <div class="vl">{v.label || v.mount || '未知硬盘'}</div>
            <div class="muted small tnum">
              {[`隔离区占 ${fmtBytes(v.bytes)}`, v.free_bytes !== null ? `硬盘剩余 ${fmtBytes(v.free_bytes)}` : '', v.mount === null ? '未连接' : ''].filter(Boolean).join(' · ')}
            </div>
          </div>
        </div>
      {/each}
    </div>

    {#if batches.length === 0}
      <div class="empty">
        <ShieldCheck size={34} />
        <b>隔离区是空的</b>
        <span class="muted small">没有占用额外的硬盘空间。</span>
      </div>
    {:else}
      <div class="bar">
        <button class="check" class:on={allPicked} onclick={toggleAll} disabled={!usableAll.length} role="checkbox" aria-checked={allPicked} aria-label="全选">
          <Check size={14} strokeWidth={3} />
        </button>
        <span class="sel tnum">
          {#if chosen.length}
            已选 {chosen.length} 批 · {chosenFiles.toLocaleString()} 个文件 · {fmtBytes(chosenBytes)}
          {:else}
            <span class="muted">选择要清理的批次</span>
          {/if}
        </span>
        <button class="icon" onclick={refresh} disabled={loading} title="重新清点" aria-label="重新清点">
          {#if loading}<LoaderCircle size={17} class="spin" />{:else}<RotateCw size={17} />{/if}
        </button>
        <button class="destroy" onclick={startPurge} disabled={!chosen.length}><Trash size={16} />永久删除…</button>
      </div>

      <div class="list">
        {#each batches as b (b.name)}
          {@const can = pickable(b)}
          <div class="batch card" class:picked={picked.has(b.name)} class:off={!b.online}>
            <button
              class="check"
              class:on={picked.has(b.name)}
              onclick={() => toggle(b)}
              disabled={!can && !picked.has(b.name)}
              role="checkbox"
              aria-checked={picked.has(b.name)}
              aria-label="选择这一批"
              title={!b.online ? '所在硬盘没有连接，现在不能清理' : !numeric(b) ? '这个文件夹不是按操作编号命名的，只能在全选时一起清理' : ''}
            >
              <Check size={14} strokeWidth={3} />
            </button>
            <div class="main">
              <div class="t">
                <b>{what(b)}</b>
                {#if b.op_id !== null}<span class="muted small tnum">#{b.op_id}</span>{/if}
                {#if !b.online}<span class="tag warn">硬盘未连接</span>{/if}
                {#if b.op_id === null}<span class="tag" title="这个文件夹不是当前资料库的操作放进来的，栖光无法确认里面的文件在别处还有一份">不是这个资料库放的</span>{/if}
                {#if b.status && b.status !== 'done'}<span class="tag">{opStatusLabel[b.status] ?? b.status}</span>{/if}
              </div>
              {#if b.note}<div class="note">{b.note}</div>{/if}
              <div class="muted small tnum">
                {[`${b.files.toLocaleString()} 个文件`, fmtBytes(b.bytes), b.volume_label, fmtTime(b.created_at)].filter(Boolean).join(' · ')}
              </div>
              {#each b.dirs as d}<div class="mono dir">{d}</div>{/each}
            </div>
            {#if b.op_id !== null}
              <button onclick={() => show(b)} title="查看这一批的文件，或者撤销（放回原处）">查看 / 撤销</button>
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  {:else if !missing && !error}
    <p class="muted"><LoaderCircle size={15} class="spin" /> 正在清点隔离区…</p>
  {/if}
</div>

{#if purge}
  <PurgeDialog
    request={purge}
    onclose={(changed) => {
      purge = null;
      if (changed) {
        picked.clear();
        refresh();
      }
    }}
  />
{/if}
{#if open}
  <OpDialog plan={open} onclose={() => ((open = null), refresh())} />
{/if}

<style>
  .lead { max-width: 780px; line-height: 1.7; }
  code { background: var(--panel-2); padding: 1px 5px; border-radius: 4px; white-space: nowrap; }
  .summary { display: flex; flex-wrap: wrap; gap: 10px; margin: 18px 0 6px; }
  .summary .card { display: flex; align-items: center; gap: 12px; padding: 12px 16px; min-width: 0; }
  .ic { width: 40px; height: 40px; border-radius: 11px; background: var(--panel-2); display: grid; place-items: center; color: var(--muted); flex: none; }
  .total .ic { background: var(--accent-soft); color: var(--accent); }
  .big { font-size: 22px; font-weight: 650; letter-spacing: -0.02em; line-height: 1.2; }
  .vm { min-width: 0; }
  .vl { font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 320px; }
  .vol.off { opacity: .6; }
  .empty { display: flex; flex-direction: column; align-items: center; gap: 6px; padding: 56px 0; color: var(--good); }
  .empty b { color: var(--text); font-size: 16px; }
  .bar { position: sticky; top: 0; z-index: 3; display: flex; align-items: center; gap: 10px; max-width: 900px; margin-top: 12px; padding: 10px 0;
    background: var(--bg); }
  .sel { flex: 1; min-width: 0; font-size: 14px; }
  .list { display: flex; flex-direction: column; gap: 8px; max-width: 900px; }
  .batch { display: flex; align-items: center; gap: 14px; padding: 14px 16px; }
  .batch.picked { border-color: color-mix(in srgb, var(--accent) 55%, var(--line)); background: color-mix(in srgb, var(--accent) 5%, var(--panel)); }
  .batch.off { opacity: .7; }
  .main { flex: 1; min-width: 0; line-height: 1.55; }
  .t { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .note { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .dir { color: var(--faint); word-break: break-all; }
  .tag { font-size: 11px; padding: 1px 8px; border-radius: 999px; background: var(--panel-2); color: var(--muted); font-weight: 600; white-space: nowrap; }
  .tag.warn { color: var(--warn); }
  .check { width: 24px; height: 24px; padding: 0; border-radius: 7px; border: 1.5px solid var(--line-2); background: transparent; color: transparent; flex: none; }
  .check.on { background: var(--accent); border-color: var(--accent); color: var(--accent-text); }
  .check:disabled { opacity: .35; }
  button.destroy { background: var(--bad); border-color: var(--bad); color: #fff; font-weight: 600; }
  button.destroy:hover:not(:disabled) { filter: brightness(1.08); }
  button.destroy:disabled { opacity: .4; }
  @media (max-width: 760px) {
    .batch { flex-wrap: wrap; padding: 12px; gap: 10px; }
    .batch .main { flex-basis: calc(100% - 40px); }
    .batch > button:last-child { margin-left: 34px; }
    .summary .card { flex: 1 1 100%; }
  }
</style>

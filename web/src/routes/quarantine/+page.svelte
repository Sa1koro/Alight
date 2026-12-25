<script lang="ts">
  // The quarantine: files set aside by duplicate cleanup and cross-drive moves. They still take
  // disk space; here they can be reviewed, put back (undo of their operation) or deleted for good.
  import { onMount } from 'svelte';
  import { SvelteMap } from 'svelte/reactivity';
  import { ApiError, ops, fmtBytes, opStatusLabel, type OpView, type PurgeScope, type QuarantineBatch, type QuarantineView } from '$lib/api';
  import { toast } from '$lib/ui.svelte';
  import OpDialog from '$lib/OpDialog.svelte';
  import PurgeDialog from '$lib/PurgeDialog.svelte';
  import Trash from '@lucide/svelte/icons/trash-2';
  import HardDrive from '@lucide/svelte/icons/hard-drive';
  import ShieldCheck from '@lucide/svelte/icons/shield-check';
  import Check from '@lucide/svelte/icons/check';
  import Minus from '@lucide/svelte/icons/minus';
  import ChevronDown from '@lucide/svelte/icons/chevron-down';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import RotateCw from '@lucide/svelte/icons/rotate-cw';

  const pageSize = 50;
  let view = $state.raw<QuarantineView | null>(null);
  let error = $state('');
  let missing = $state(false);
  let loading = $state(false);
  /** Whole batches need no per-file state, including on older servers. */
  const picked = new SvelteMap<string, 'all' | Set<string>>();
  const expanded = new SvelteMap<string, number>();
  let purge = $state.raw<{ request: PurgeScope; allowedFiles?: Map<string, number> } | null>(null);
  let open = $state<OpView | null>(null);

  async function refresh() {
    if (loading) return;
    loading = true;
    try {
      const v = await ops.quarantine();
      // An older server has no such endpoint (and may answer with something else entirely).
      if (!Array.isArray(v?.batches)) throw new ApiError('', 404);
      view = v;
      error = '';
      missing = false;
      // A refresh can remove whole batches or just a few stacks (undo, cleanup, offline drives).
      const available = new Map(usableAll.map((b) => [b.name, b]));
      for (const name of expanded.keys()) if (!available.has(name)) expanded.delete(name);
      for (const [name, choice] of picked) {
        const b = available.get(name);
        if (!b) picked.delete(name);
        else if (choice !== 'all') {
          const remaining = b.stacks?.filter((s) => choice.has(s.key)) ?? [];
          setStacks(b, new Set(remaining.map((s) => s.key)));
        }
      }
      dropUnaddressable();
    } catch (e) {
      if (view === null && e instanceof ApiError && (e.status === 404 || e.status === 405)) missing = true;
      else error = String(e);
    }
    loading = false;
  }
  onMount(refresh);

  const numeric = (b: QuarantineBatch) => /^(0|[1-9]\d*)$/.test(b.name) && Number.isSafeInteger(Number(b.name));
  /** Something can be deleted from it now. */
  const usable = (b: QuarantineBatch) => b.online && b.files > 0;
  // A batch folder that only holds its manifest (everything was put back) takes no space: not listed.
  const batches = $derived((view?.batches ?? []).filter((b) => b.files > 0 || !b.online));
  const usableAll = $derived(batches.filter(usable));
  const chosen = $derived(usableAll.filter((b) => picked.has(b.name)));
  const whole = (b: QuarantineBatch) => picked.get(b.name) === 'all';
  const allPicked = $derived(usableAll.length > 0 && usableAll.every(whole));
  const totals = $derived.by(() => {
    let files = 0;
    let bytes = 0;
    for (const b of chosen) {
      const choice = picked.get(b.name);
      if (choice === 'all') {
        files += b.files;
        bytes += b.bytes;
      } else {
        for (const s of b.stacks ?? []) {
          if (!choice?.has(s.key)) continue;
          files += s.files.length;
          bytes += s.bytes;
        }
      }
    }
    return { files, bytes };
  });

  // An old server can address a folder without an operation number only by selecting everything.
  const addressable = (b: QuarantineBatch) => numeric(b) || !!b.stacks?.length;
  const pickable = (b: QuarantineBatch) => usable(b) && (addressable(b) || usableAll.every((o) => o === b || whole(o)));
  function dropUnaddressable() {
    if (allPicked) return;
    for (const b of chosen) if (!addressable(b)) picked.delete(b.name);
  }
  function toggle(b: QuarantineBatch) {
    if (whole(b)) picked.delete(b.name);
    else if (pickable(b)) picked.set(b.name, 'all');
    dropUnaddressable();
  }
  function setStacks(b: QuarantineBatch, keys: Set<string>) {
    if (!keys.size) picked.delete(b.name);
    else picked.set(b.name, keys.size === b.stacks?.length ? 'all' : keys);
  }
  function toggleStack(b: QuarantineBatch, key: string) {
    const choice = picked.get(b.name);
    const keys = new Set(choice === 'all' ? b.stacks?.map((s) => s.key) : choice);
    if (keys.has(key)) keys.delete(key);
    else keys.add(key);
    setStacks(b, keys);
    dropUnaddressable();
  }
  function toggleAll() {
    if (allPicked) picked.clear();
    else for (const b of usableAll) picked.set(b.name, 'all');
  }
  function startPurge() {
    if (loading || purge || !chosen.length) return;
    const request: PurgeScope = chosen.every(numeric) ? { op_ids: chosen.map((b) => Number(b.name)) } : { all: true };
    if (chosen.every(whole) && (!request.all || allPicked)) {
      purge = { request };
      return;
    }
    // The key filter applies across every requested batch, including those selected in full.
    const keys: string[] = [];
    const allowedFiles = new Map<string, number>();
    for (const b of chosen) {
      const choice = picked.get(b.name);
      if (!b.stacks?.length) return toast('部分批次缺少文件明细，请重新清点或分批清理。', 'error');
      for (const s of b.stacks) {
        if (choice !== 'all' && !choice?.has(s.key)) continue;
        keys.push(s.key);
        for (const f of s.files) allowedFiles.set(f.path, f.size);
      }
    }
    if (!keys.length || !allowedFiles.size) return toast('所选文件已变化，请重新清点。', 'error');
    purge = { request: { ...request, stack_keys: keys }, allowedFiles };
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
    b.kind === 'quarantine' ? (b.note === '手动删除' ? '手动删除的素材' : '重复文件') : b.kind === 'move' ? '跨盘移动后的原件' : b.kind === 'undo' ? '撤销移动后的副本' : `隔离批次 ${b.name}`;
</script>

<div class="page-pad" inert={!!purge || !!open}>
  <h1 class="page-title">隔离区</h1>
  <p class="muted lead">删除的素材、重复副本和跨盘移动后的原件都先放在这里，仍占用硬盘空间。可撤销原操作，或选中要永久删除的文件后核对清单。</p>

  {#if missing}
    <p class="muted">当前运行的后台版本还不支持清理隔离区，更新栖光后这里会列出隔离区里的文件。</p>
  {:else if error}
    <p class="bad" role="alert">{error} <button onclick={refresh} disabled={loading}>重新清点</button></p>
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
        <button class="check" class:on={chosen.length > 0} onclick={toggleAll} disabled={loading || !usableAll.length} role="checkbox"
          aria-checked={allPicked ? true : chosen.length ? 'mixed' : false} aria-label="全选在线批次" title="全选在线批次">
          {#if chosen.length && !allPicked}<Minus size={14} strokeWidth={3} />{:else}<Check size={14} strokeWidth={3} />{/if}
        </button>
        <span class="sel tnum" aria-live="polite">
          {#if chosen.length}
            已选 {chosen.length.toLocaleString()} 批 · {totals.files.toLocaleString()} 个文件 · {fmtBytes(totals.bytes)}
          {:else}
            <span class="muted">{usableAll.some((b) => b.stacks?.length) ? '选择批次，或展开后按套选择' : '选择要清理的批次'}</span>
          {/if}
        </span>
        <button class="icon" onclick={refresh} disabled={loading} title="重新清点" aria-label="重新清点">
          {#if loading}<LoaderCircle size={17} class="spin" />{:else}<RotateCw size={17} />{/if}
        </button>
        <button class="primary" onclick={startPurge} disabled={loading || !totals.files || !!purge}>核对删除清单</button>
      </div>

      <div class="list">
        {#each batches as b (b.name)}
          {@const can = pickable(b)}
          {@const choice = picked.get(b.name)}
          {@const stacks = usable(b) ? (b.stacks ?? []) : []}
          {@const shown = expanded.get(b.name) ?? 0}
          <div class="batch card" class:picked={!!choice} class:off={!b.online}>
            <button
              class="check"
              class:on={!!choice}
              onclick={() => toggle(b)}
              disabled={loading || (!can && !choice)}
              role="checkbox"
              aria-checked={choice === 'all' ? true : choice ? 'mixed' : false}
              aria-label="选择整批 {b.name}"
              title={!b.online ? '硬盘未连接' : !addressable(b) ? '该批次只能在全选时一起清理' : '选择整批'}
            >
              {#if choice && choice !== 'all'}<Minus size={14} strokeWidth={3} />{:else}<Check size={14} strokeWidth={3} />{/if}
            </button>
            <div class="main">
              <div class="t">
                <b>{what(b)}</b>
                {#if b.op_id !== null}<span class="muted small tnum">#{b.op_id}</span>{/if}
                {#if choice && stacks.length}
                  <span class="picked-count small tnum">已选 {choice === 'all' ? stacks.length.toLocaleString() : choice.size.toLocaleString()} / {stacks.length.toLocaleString()} 套</span>
                {/if}
                {#if !b.online}<span class="tag warn">硬盘未连接</span>{/if}
                {#if b.op_id === null}<span class="tag" title="当前资料库中找不到这一批的操作记录">来源未知</span>{/if}
                {#if b.status && b.status !== 'done'}<span class="tag">{opStatusLabel[b.status] ?? b.status}</span>{/if}
              </div>
              {#if b.note && b.note !== '手动删除'}<div class="note">{b.note}</div>{/if}
              <div class="muted small tnum">
                {[`${b.files.toLocaleString()} 个文件`, fmtBytes(b.bytes), b.volume_label, fmtTime(b.created_at)].filter(Boolean).join(' · ')}
              </div>
              {#each b.dirs as d}<div class="mono dir">{d}</div>{/each}
            </div>
            {#if stacks.length || b.op_id !== null}
              <div class="actions">
                {#if stacks.length}
                  <button class="ghost details" aria-expanded={shown > 0} onclick={() => shown ? expanded.delete(b.name) : expanded.set(b.name, pageSize)}>
                    <ChevronDown size={16} />{shown ? '收起' : `展开 ${stacks.length.toLocaleString()} 套`}
                  </button>
                {/if}
                {#if b.op_id !== null}
                  <button onclick={() => show(b)} title="查看原操作或撤销整批">查看 / 撤销</button>
                {/if}
              </div>
            {/if}
            {#if shown && stacks.length}
              <div class="stacks">
                {#each stacks.slice(0, shown) as s (s.key)}
                  {@const checked = choice === 'all' || !!choice?.has(s.key)}
                  <label class="stack" class:checked>
                    <input type="checkbox" {checked} onchange={() => toggleStack(b, s.key)} disabled={loading} />
                    <span class="files">
                      {#each s.files as file}
                        <span class="file" title={file.path}>
                          <span class="name">{file.name}</span>
                          <span class="size tnum">{fmtBytes(file.size)}</span>
                        </span>
                      {/each}
                    </span>
                  </label>
                {/each}
                {#if stacks.length > shown}
                  <button class="link more" onclick={() => expanded.set(b.name, shown + pageSize)}>
                    再显示 {Math.min(pageSize, stacks.length - shown)} 套（剩余 {(stacks.length - shown).toLocaleString()} 套）
                  </button>
                {/if}
              </div>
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
    request={purge.request}
    allowedFiles={purge.allowedFiles}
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
  .batch { display: grid; grid-template-columns: auto minmax(0, 1fr) auto; align-items: center; gap: 12px 14px; padding: 14px 16px; }
  .batch.picked { border-color: color-mix(in srgb, var(--accent) 55%, var(--line)); background: color-mix(in srgb, var(--accent) 5%, var(--panel)); }
  .batch.off { opacity: .7; }
  .main { min-width: 0; line-height: 1.55; overflow-wrap: anywhere; }
  .t { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .note { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .dir { color: var(--faint); word-break: break-all; }
  .tag { font-size: 11px; padding: 1px 8px; border-radius: 999px; background: var(--panel-2); color: var(--muted); font-weight: 600; white-space: nowrap; }
  .tag.warn { color: var(--warn); }
  .check { width: 24px; height: 24px; padding: 0; border-radius: 7px; border: 1.5px solid var(--line-2); background: transparent; color: transparent; flex: none; }
  .check.on { background: var(--accent); border-color: var(--accent); color: var(--accent-text); }
  .check:disabled { opacity: .35; }
  .picked-count, .details { color: var(--accent); }
  .actions { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
  .details[aria-expanded=true] :global(svg) { transform: rotate(180deg); }
  .stacks { grid-column: 1 / -1; border-top: 1px solid var(--line); padding-top: 4px; }
  .stack { display: flex; align-items: center; gap: 16px; padding: 9px 10px 9px 3px; min-height: 44px; border-radius: 7px; cursor: pointer; }
  .stack + .stack { margin-top: 3px; }
  .stack:hover { background: var(--panel-2); }
  .stack.checked { background: var(--accent-soft); }
  .stack input { flex: none; width: 18px; height: 18px; }
  .files { display: grid; flex: 1; min-width: 0; gap: 4px; }
  .file { display: flex; gap: 12px; align-items: baseline; justify-content: space-between; }
  .name { overflow-wrap: anywhere; }
  .size { font-size: 12px; color: var(--muted); white-space: nowrap; }
  .more { min-height: 42px; margin-left: 34px; }
  @media (max-width: 760px) {
    .batch { grid-template-columns: auto minmax(0, 1fr); padding: 12px; gap: 10px; }
    .actions { grid-column: 2; }
    .actions button { padding: 7px 10px; }
    .bar { gap: 6px; }
    .bar .primary { padding: 8px; }
    .sel { font-size: 13px; }
    .stack { gap: 12px; }
    .summary .card { flex: 1 1 100%; }
  }
</style>

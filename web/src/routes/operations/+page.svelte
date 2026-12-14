<script lang="ts">
  import { onMount } from 'svelte';
  import { api, ops, fmtBytes, opKindLabel, opStatusLabel, type OpSummary, type OpView, type Status } from '$lib/api';
  import OpDialog from '$lib/OpDialog.svelte';
  import FolderInput from '@lucide/svelte/icons/folder-input';
  import ShieldAlert from '@lucide/svelte/icons/shield-alert';
  import Undo2 from '@lucide/svelte/icons/undo-2';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import Trash from '@lucide/svelte/icons/trash-2';

  let list = $state<OpSummary[]>([]);
  let status = $state<Status | null>(null);
  let error = $state('');
  let open = $state<OpView | null>(null);
  let ready = $state(false);

  async function refresh() {
    try {
      [list, status] = await Promise.all([ops.list(), api.status()]);
      error = '';
    } catch (e) {
      error = String(e);
    }
    ready = true;
  }
  onMount(refresh);

  async function show(id: number) {
    try {
      open = await ops.get(id);
    } catch (e) {
      error = String(e);
    }
  }
  const fmtTime = (s: string | null) => (s ? new Date(s).toLocaleString('zh-CN', { dateStyle: 'medium', timeStyle: 'short' }) : '');
  const icon = (k: string) => (k === 'quarantine' ? ShieldAlert : k === 'undo' ? Undo2 : k === 'purge' ? Trash : FolderInput);
  const tone = (s: string) => (s === 'done' ? 'good' : s === 'failed' ? 'bad' : s === 'partial' || s === 'planned' || s === 'running' ? 'warn' : 'muted');
</script>

<div class="page-pad">
  <h1 class="page-title">操作记录</h1>
  <p class="muted lead">
    所有对硬盘的改动都会先列出计划、经你确认后再执行，并逐个文件记账。移动和移入隔离区可以撤销；清理隔离区是永久删除，不能撤销。
    {#if status}
      隔离区里现在有 <b>{(status.counts.quarantined_files ?? 0).toLocaleString()}</b> 个文件，共 {fmtBytes(status.counts.quarantined_bytes ?? 0)}。
      <a href="/quarantine">查看并清理隔离区</a>
    {/if}
  </p>
  {#if error}<p class="bad">{error}</p>{/if}
  {#if ready && list.length === 0}
    <p class="muted">还没有任何操作。</p>
  {/if}
  <div class="list">
    {#each list as o (o.id)}
      {@const I = icon(o.kind)}
      <button class="op card" onclick={() => show(o.id)}>
        <span class="ic"><I size={18} /></span>
        <div class="main">
          <div class="t">
            <b>{opKindLabel[o.kind] ?? o.kind}{#if o.undo_of} #{o.undo_of}{/if}</b>
            <span class="st {tone(o.status)}">{opStatusLabel[o.status] ?? o.status}</span>
          </div>
          {#if o.note}<div class="note">{o.note}</div>{/if}
          <div class="muted small tnum">
            #{o.id} · {fmtTime(o.finished_at ?? o.created_at)} · {o.done.toLocaleString()} / {o.files.toLocaleString()} 个文件 · {fmtBytes(o.bytes)}
            {#if o.failed}<span class="bad"> · 失败 {o.failed}</span>{/if}
          </div>
        </div>
        <ChevronRight size={18} class="chev" />
      </button>
    {/each}
  </div>
</div>

{#if open}
  <OpDialog plan={open} onclose={() => ((open = null), refresh())} />
{/if}

<style>
  .lead { max-width: 760px; line-height: 1.7; }
  .lead a { color: var(--accent); white-space: nowrap; }
  .lead a:hover { text-decoration: underline; }
  .list { display: flex; flex-direction: column; gap: 8px; max-width: 900px; margin-top: 18px; }
  .op { justify-content: flex-start; align-items: center; gap: 14px; padding: 14px 16px; text-align: left; border-radius: var(--radius); }
  .op:hover:not(:disabled) { background: var(--panel-2); }
  .ic { width: 38px; height: 38px; border-radius: 10px; background: var(--panel-2); display: grid; place-items: center; color: var(--muted); flex: none; }
  .main { flex: 1; min-width: 0; white-space: normal; }
  .t { display: flex; align-items: center; gap: 8px; }
  .note { margin: 2px 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .st { font-size: 11px; padding: 1px 8px; border-radius: 999px; background: var(--panel-2); font-weight: 600; }
  .st.good { color: var(--good); } .st.bad { color: var(--bad); } .st.warn { color: var(--warn); } .st.muted { color: var(--muted); }
  .op :global(.chev) { color: var(--faint); flex: none; }
</style>

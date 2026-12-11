<script lang="ts">
  import { onMount } from 'svelte';
  import { api, ops, fmtBytes, opKindLabel, opStatusLabel, type OpSummary, type OpView, type Status } from '$lib/api';
  import OpDialog from '$lib/OpDialog.svelte';

  let list = $state<OpSummary[]>([]);
  let status = $state<Status | null>(null);
  let error = $state('');
  let open = $state<OpView | null>(null);

  async function refresh() {
    try {
      [list, status] = await Promise.all([ops.list(), api.status()]);
      error = '';
    } catch (e) {
      error = String(e);
    }
  }
  onMount(refresh);

  async function show(id: number) {
    try {
      open = await ops.get(id);
    } catch (e) {
      error = String(e);
    }
  }
  const fmtTime = (s: string | null) => (s ? new Date(s).toLocaleString('zh-CN') : '');
</script>

<div class="page">
  <h1>操作记录</h1>
  <p class="muted">
    所有对硬盘的改动都会先列出计划、经你确认后再执行，并逐个文件记账，可以撤销。
    {#if status}
      隔离区里现在有 <b>{status.counts.quarantined_files ?? 0}</b> 个文件，共 {fmtBytes(status.counts.quarantined_bytes ?? 0)}。
    {/if}
  </p>
  {#if error}<p class="bad">{error}</p>{/if}
  {#if list.length === 0}
    <p class="muted">还没有任何操作。</p>
  {:else}
    <table>
      <thead>
        <tr><th>#</th><th>类型</th><th>说明</th><th>状态</th><th>文件</th><th>失败</th><th>大小</th><th>时间</th><th></th></tr>
      </thead>
      <tbody>
        {#each list as o (o.id)}
          <tr>
            <td>{o.id}</td>
            <td>{opKindLabel[o.kind] ?? o.kind}{#if o.undo_of} #{o.undo_of}{/if}</td>
            <td class="note">{o.note ?? ''}</td>
            <td>{opStatusLabel[o.status] ?? o.status}</td>
            <td>{o.done} / {o.files}</td>
            <td class:bad={o.failed > 0}>{o.failed || ''}</td>
            <td>{fmtBytes(o.bytes)}</td>
            <td class="muted">{fmtTime(o.finished_at ?? o.created_at)}</td>
            <td><button onclick={() => show(o.id)}>详情</button></td>
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}
</div>

{#if open}
  <OpDialog plan={open} onclose={() => ((open = null), refresh())} />
{/if}

<style>
  .page { padding: 16px 24px 64px; max-width: 1100px; }
  table { width: 100%; border-collapse: collapse; font-size: 13px; }
  th, td { text-align: left; padding: 6px 8px; border-bottom: 1px solid var(--line); }
  th { color: var(--muted); font-weight: 500; }
  .note { max-width: 320px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .bad { color: var(--bad); }
</style>

<script lang="ts">
  import { ops, fmtBytes, opKindLabel, opStatusLabel, itemStatusLabel, type OpView } from './api';

  let { plan, onclose }: { plan: OpView; onclose: (changed: boolean) => void } = $props();
  // svelte-ignore state_referenced_locally
  let view = $state<OpView>(plan);
  let busy = $state(false);
  let error = $state('');
  let changed = false;

  async function run(f: () => Promise<OpView>) {
    busy = true;
    error = '';
    try {
      const problems = view.problems;
      view = await f();
      if (!view.problems.length) view.problems = problems;
      changed = true;
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }
  async function cancel() {
    if (view.status === 'planned') await ops.discard(view.id).catch(() => {});
    onclose(changed);
  }
  const counts = $derived(
    view.items.reduce((m, i) => ((m[i.status] = (m[i.status] ?? 0) + 1), m), {} as Record<string, number>)
  );
</script>

<div class="backdrop">
  <div class="dialog">
    <h2>{opKindLabel[view.kind] ?? view.kind} · {opStatusLabel[view.status] ?? view.status}</h2>
    {#if view.status === 'planned'}
      <p>
        将处理 <b>{view.items.length}</b> 个文件，共 {fmtBytes(view.total_bytes)}。确认之前硬盘上什么都不会改动。
        {#if view.kind === 'quarantine'}文件会移进所在素材文件夹里的 <code>.alight-quarantine</code> 隔离区，不会被删除，随时可以撤销。{/if}
        同名文件不会被覆盖。
      </p>
    {:else}
      <p>
        {#each Object.entries(counts) as [k, n], i}{i ? '，' : ''}{itemStatusLabel[k] ?? k} {n}{/each}。
        {#if view.status === 'done' || view.status === 'partial'}可以在「操作记录」里撤销。{/if}
      </p>
    {/if}

    {#if view.problems.length}
      <details open>
        <summary class="warn">{view.problems.length} 个文件没有放进计划</summary>
        <ul class="list">
          {#each view.problems as p}
            <li><span class="mono">{p.path}</span><br /><span class="warn">{p.reason}</span></li>
          {/each}
        </ul>
      </details>
    {/if}

    {#if view.items.length}
      <ul class="list items">
        {#each view.items as it (it.seq)}
          <li>
            <div class="mono">{it.src}</div>
            <div class="mono muted">→ {it.dst}</div>
            {#if view.status !== 'planned'}
              <span class="st st-{it.status}">{itemStatusLabel[it.status] ?? it.status}</span>
              {#if it.error}<span class="warn">{it.error}</span>{/if}
            {/if}
          </li>
        {/each}
      </ul>
    {/if}

    {#if error}<p class="err">{error}</p>{/if}

    <div class="actions">
      {#if view.status === 'planned'}
        <button onclick={cancel} disabled={busy}>取消</button>
        <button class="primary" onclick={() => run(() => ops.execute(view.id))} disabled={busy || !view.items.length}>
          {busy ? '执行中…' : '确认执行'}
        </button>
      {:else}
        {#if (view.status === 'done' || view.status === 'partial') && view.kind !== 'undo'}
          <button onclick={() => run(() => ops.undo(view.id))} disabled={busy}>撤销</button>
        {/if}
        <button class="primary" onclick={() => onclose(changed)}>完成</button>
      {/if}
    </div>
  </div>
</div>

<style>
  .backdrop { position: fixed; inset: 0; background: rgba(0,0,0,.6); display: flex; align-items: center; justify-content: center; z-index: 200; }
  .dialog { width: min(860px, 92vw); max-height: 86vh; display: flex; flex-direction: column; background: var(--panel);
    border: 1px solid var(--line); border-radius: 10px; padding: 20px 24px; }
  h2 { margin: 0 0 8px; font-size: 18px; }
  .list { list-style: none; padding: 0; margin: 8px 0; overflow: auto; }
  .items { flex: 1; min-height: 80px; border-top: 1px solid var(--line); }
  .list li { padding: 6px 0; border-bottom: 1px solid var(--line); word-break: break-all; }
  .warn { color: var(--warn); } .err { color: var(--bad); }
  .st { font-size: 11px; padding: 0 6px; border-radius: 3px; background: var(--panel-2); margin-right: 6px; }
  .st-done { background: var(--good); color: #000; } .st-failed { background: var(--bad); } .st-skipped { background: var(--warn); color: #000; }
  .actions { display: flex; justify-content: flex-end; gap: 8px; margin-top: 12px; }
  code { background: var(--panel-2); padding: 0 4px; border-radius: 3px; }
</style>

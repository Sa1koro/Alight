<script lang="ts">
  import { ops, fmtBytes, opKindLabel, opStatusLabel, itemStatusLabel, actionLabel, type OpView } from './api';
  import Sheet from './Sheet.svelte';
  import ArrowRight from '@lucide/svelte/icons/corner-down-right';

  let { plan, onclose }: { plan: OpView; onclose: (changed: boolean) => void } = $props();
  // svelte-ignore state_referenced_locally
  let view = $state<OpView>(plan);
  let busy = $state(false);
  let error = $state('');
  let changed = false;
  let shown = $state(500);

  async function run(f: () => Promise<OpView>) {
    busy = true;
    error = '';
    // Cross-drive copies can take a long time; show per-file progress meanwhile.
    const poll = setInterval(async () => {
      try {
        const v = await ops.get(view.id);
        if (busy) view = { ...v, problems: view.problems };
      } catch {}
    }, 1000);
    try {
      const problems = view.problems;
      view = await f();
      if (!view.problems.length) view.problems = problems;
      changed = true;
    } catch (e) {
      error = String(e);
    }
    clearInterval(poll);
    busy = false;
  }
  async function cancel() {
    if (view.status === 'planned') await ops.discard(view.id).catch(() => {});
    onclose(changed);
  }
  const copies = $derived(view.items.filter((i) => i.action === 'copy').length);
  const progress = $derived(view.items.filter((i) => i.status !== 'planned' && i.status !== 'in_progress').length);
  const counts = $derived(
    view.items.reduce((m, i) => ((m[i.status] = (m[i.status] ?? 0) + 1), m), {} as Record<string, number>)
  );
</script>

<Sheet title="{opKindLabel[view.kind] ?? view.kind} · {opStatusLabel[view.status] ?? view.status}" onclose={() => (view.status === 'planned' ? cancel() : onclose(changed))} dismissable={!busy} width={860}>
  {#if view.status === 'planned'}
    <p class="lead">
      将处理 <b>{view.items.length.toLocaleString()}</b> 个文件，共 <b>{fmtBytes(view.total_bytes)}</b>。确认之前硬盘上什么都不会改动。
      {#if view.kind === 'quarantine'}文件会移进所在素材文件夹里的 <code>.alight-quarantine</code> 隔离区，不会被删除，随时可以撤销。{/if}
      同名文件不会被覆盖。
      {#if copies}其中 <b>{copies.toLocaleString()}</b> 个要复制到另一块硬盘：先复制并校验，成功后原件才移进原硬盘的隔离区，大文件需要一些时间。{/if}
    </p>
  {:else}
    <p class="lead">
      {#each Object.entries(counts) as [k, n], i}{i ? '，' : ''}{itemStatusLabel[k] ?? k} {n}{/each}。
      {#if view.status === 'done' || view.status === 'partial'}可以在「操作记录」里撤销。{/if}
    </p>
  {/if}

  {#if busy && view.items.length}
    <div class="prog"><span style:width="{(progress / view.items.length) * 100}%"></span></div>
    <p class="muted small tnum">{progress.toLocaleString()} / {view.items.length.toLocaleString()}</p>
  {/if}

  {#if view.problems.length}
    <details open class="problems">
      <summary class="warn">{view.problems.length} 个文件没有放进计划</summary>
      <ul class="list">
        {#each view.problems as p}
          <li><span class="mono">{p.path}</span><br /><span class="warn small">{p.reason}</span></li>
        {/each}
      </ul>
    </details>
  {/if}

  {#if view.items.length}
    <ul class="list items">
      {#each view.items.slice(0, shown) as it (it.seq)}
        <li>
          <div class="mono src">{it.src}</div>
          <div class="mono muted dst"><ArrowRight size={12} /> {#if it.action && it.action !== 'rename'}<span class="act">{actionLabel[it.action] ?? it.action}</span>{/if}{it.dst}</div>
          {#if view.status !== 'planned'}
            <span class="st st-{it.status}">{itemStatusLabel[it.status] ?? it.status}</span>
            {#if it.error}<span class="warn small">{it.error}</span>{/if}
          {/if}
        </li>
      {/each}
    </ul>
    {#if shown < view.items.length}
      <button class="link" onclick={() => (shown += 500)}>再显示 {Math.min(500, view.items.length - shown)} 个</button>
    {/if}
  {/if}

  {#if error}<p class="bad">{error}</p>{/if}

  {#snippet footer()}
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
  {/snippet}
</Sheet>

<style>
  .lead { margin: 0 0 12px; line-height: 1.7; }
  .list { list-style: none; padding: 0; margin: 8px 0; }
  .items { border-top: 1px solid var(--line); }
  .list li { padding: 8px 0; border-bottom: 1px solid var(--line); word-break: break-all; }
  .dst { display: flex; gap: 4px; align-items: baseline; }
  .problems summary { cursor: pointer; }
  .st { font-size: 11px; padding: 1px 7px; border-radius: 5px; background: var(--panel-2); margin-right: 6px; display: inline-block; margin-top: 4px; }
  .st-done { background: var(--good); color: #000; } .st-failed { background: var(--bad); color: #fff; } .st-skipped { background: var(--warn); color: #000; }
  .act { font-family: var(--font); font-size: 11px; color: var(--accent); background: var(--accent-soft); padding: 0 6px; border-radius: 4px; margin-right: 4px; flex: none; }
  .prog { height: 6px; border-radius: 6px; background: var(--panel-3); overflow: hidden; margin: 6px 0 4px; }
  .prog span { display: block; height: 100%; background: var(--accent); transition: width .4s; }
  code { background: var(--panel-2); padding: 1px 5px; border-radius: 4px; }
</style>

<script lang="ts">
  import { onDestroy } from 'svelte';
  import { ApiError, ops, fmtBytes, opKindLabel, opStatusLabel, itemStatusLabel, actionLabel, type OpView } from './api';
  import Sheet from './Sheet.svelte';
  import ArrowRight from '@lucide/svelte/icons/corner-down-right';

  let { plan, onclose }: { plan: OpView; onclose: (changed: boolean) => void } = $props();
  // svelte-ignore state_referenced_locally
  let view = $state.raw<OpView>(plan);
  let action = $state<'execute' | 'undo' | null>(null);
  const busy = $derived(action !== null);
  let closing = $state(false);
  let unknown = $state(false);
  let error = $state('');
  let changed = false;
  let shown = $state(500);
  let progress = $state(0);
  let total = $state(0);
  let alive = true;
  let hasProgress = true;
  const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
  onDestroy(() => { alive = false; });

  // Undo creates a separate journal. Find it once, then poll only its counters.
  type Run = { original: number; id: number | null };
  function updateProgress(p: { files: number; done: number; failed: number; skipped?: number }) {
    total = p.files;
    progress = p.done + p.failed + (p.skipped ?? 0);
  }
  async function countsFor(run: Run) {
    if (run.id === null) {
      const undo = (await ops.list()).find((o) => o.undo_of === run.original && (o.status === 'running' || o.status === 'planned'));
      if (undo) run.id = undo.id;
      return undo;
    }
    if (hasProgress) {
      try {
        const p = await ops.progress(run.id);
        if (typeof p?.done === 'number') return p;
      } catch (e) {
        if (!(e instanceof ApiError && (e.status === 404 || e.status === 405))) throw e;
      }
      // Servers predating /progress expose counts on their operation list.
      hasProgress = false;
    }
    return (await ops.list()).find((o) => o.id === run.id);
  }

  function show(result: OpView) {
    // The journal omits files that were excluded while planning.
    view = result.problems.length ? result : { ...result, problems: view.problems };
    changed = true;
  }

  async function run(kind: 'execute' | 'undo') {
    if (busy || closing || unknown || isPurge) return;
    if (kind === 'undo' ? !canUndo : view.status !== 'planned' || !view.items.length) return;
    const job: Run = { original: view.id, id: kind === 'undo' ? null : view.id };
    action = kind;
    error = '';
    progress = 0;
    total = kind === 'undo' ? (counts.done ?? 0) : view.items.length;
    let polling = true;
    // Wait for the previous poll before scheduling another. Slow drives must not
    // accumulate requests or let late results overwrite a subsequent undo.
    const poll = async () => {
      let delay = 1000;
      while (polling && alive) {
        await sleep(delay);
        if (!polling || !alive) return;
        const start = performance.now();
        const p = await countsFor(job).catch(() => null);
        if (!polling || !alive) return;
        delay = Math.max(1000, (performance.now() - start) * 5);
        if (p) updateProgress(p);
      }
    };
    void poll();
    try {
      const result = await (kind === 'undo' ? ops.undo(job.original) : ops.execute(job.original));
      if (alive) show(result);
    } catch (e) {
      polling = false;
      await recover(job, e);
    } finally {
      polling = false;
      action = null;
    }
  }

  // A lost HTTP response does not mean the operation stopped. Reconcile the
  // journal before enabling any actions. Never resubmit an operation here.
  async function recover(job: Run, cause: unknown) {
    const refused = cause instanceof ApiError && cause.status !== 0;
    error = '正在核对操作记录…';
    let misses = 0;
    let checks = 0;
    while (alive) {
      try {
        checks++;
        const p = await countsFor(job).catch(() => null);
        // The POST may still be waiting for the operation lock, before the
        // server marks the plan running or creates an undo journal.
        if (!refused && checks < 3 && (p?.status === 'planned' || job.id === null)) {
          await sleep(1500);
          continue;
        }
        if (p?.status === 'running' && !refused) {
          updateProgress(p);
          misses = 0;
        } else {
          const latest = await ops.get(job.id ?? job.original);
          if (latest.status === 'planned') {
            if (!refused || job.id !== job.original) break;
            error = String(cause);
            return;
          }
          if (latest.status !== 'running') {
            if (!refused && job.id === null && latest.status !== 'undone') break;
            show(latest);
            error = refused ? String(cause) : '';
            return;
          }
          if (refused) break;
          misses = 0;
        }
      } catch {
        if (++misses >= 5) break;
      }
      await sleep(1500);
    }
    unknown = true;
    changed = true;
    error = `无法确认操作 #${job.id ?? job.original} 的结果，请在操作记录中查看。`;
  }
  async function cancel() {
    if (busy || closing) return;
    closing = true;
    if (!unknown && view.status === 'planned') await ops.discard(view.id).catch(() => {});
    onclose(changed);
  }
  const copies = $derived(view.items.filter((i) => i.action === 'copy').length);
  const isPurge = $derived(view.kind === 'purge');
  // The server says whether anything is left to put back; older servers do not, so fall back to the status.
  const canUndo = $derived(!isPurge && (view.undoable ?? ((view.status === 'done' || view.status === 'partial') && view.kind !== 'undo')));
  const statusLabel = $derived(busy ? (action === 'undo' ? '撤销中' : '执行中') : unknown ? '结果待核对' : opStatusLabel[view.status] ?? view.status);
  const counts = $derived(
    view.items.reduce((m, i) => ((m[i.status] = (m[i.status] ?? 0) + 1), m), {} as Record<string, number>)
  );
</script>

<Sheet title="{opKindLabel[view.kind] ?? view.kind} · {statusLabel}" onclose={cancel} dismissable={!busy && !closing} width={860}>
  {#if busy}
    <div class="prog"><span style:width="{total ? (progress / total) * 100 : 0}%"></span></div>
    <p class="muted small tnum" role="status">已处理 {progress.toLocaleString()} / {total.toLocaleString()} 个文件</p>
  {:else if unknown}
    <p class="bad" role="alert">{error}</p>
  {:else if isPurge && view.status === 'planned'}
    <!-- Deleting for good is only ever confirmed on the quarantine page, from a plan made at that moment. -->
    <p class="lead">
      这是一份还没有执行的隔离区清理计划，列出了当时打算永久删除的 <b>{view.items.length.toLocaleString()}</b> 个文件（{fmtBytes(view.total_bytes)}）。
      为了安全，旧计划不会在这里直接执行：请到“隔离区”重新清点并确认。
    </p>
  {:else if view.status === 'planned'}
    <p class="lead">
      将处理 <b>{view.items.length.toLocaleString()}</b> 个文件，共 <b>{fmtBytes(view.total_bytes)}</b>。确认之前硬盘上什么都不会改动。
      {#if view.kind === 'quarantine'}文件会移进所在素材文件夹里的 <code>.alight-quarantine</code> 隔离区，不会被删除，随时可以撤销。{/if}
      同名文件不会被覆盖。
      {#if copies}其中 <b>{copies.toLocaleString()}</b> 个要复制到另一块硬盘：先复制并校验，成功后原件才移进原硬盘的隔离区，大文件需要一些时间。{/if}
    </p>
  {:else}
    <p class="lead">
      {#each Object.entries(counts) as [k, n], i}{i ? '，' : ''}{itemStatusLabel[k] ?? k} {n}{/each}。
      {#if isPurge}这些文件已经永久删除，不能撤销。
      {:else if view.status === 'purged'}这一批放进隔离区的文件后来已被永久删除，不能再撤销。
      {:else if canUndo}可以在「操作记录」里撤销。{/if}
    </p>
  {/if}

  {#if error && !unknown}<p class="bad" role="alert">{error}</p>{/if}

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
          {#if it.dst}
            <div class="mono muted dst"><ArrowRight size={12} /> {#if it.action && it.action !== 'rename'}<span class="act">{actionLabel[it.action] ?? it.action}</span>{/if}{it.dst}</div>
          {/if}
          {#if !busy && !unknown && view.status !== 'planned'}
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

  {#snippet footer()}
    {#if closing}
      <button disabled>关闭中…</button>
    {:else if busy}
      <button class="primary" disabled>{action === 'undo' ? '撤销中…' : '执行中…'}</button>
    {:else if unknown || view.status === 'running'}
      <button onclick={cancel}>关闭</button>
    {:else if isPurge && view.status === 'planned'}
      <button onclick={cancel}>取消这份计划</button>
      <a class="btn primary" href="/quarantine" onclick={cancel}>去隔离区</a>
    {:else if view.status === 'planned'}
      <button onclick={cancel}>取消</button>
      <button class="primary" onclick={() => run('execute')} disabled={!view.items.length}>确认执行</button>
    {:else}
      {#if canUndo}
        <button onclick={() => run('undo')}>撤销</button>
      {/if}
      <button class="primary" onclick={cancel}>完成</button>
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
  a.btn { display: inline-flex; align-items: center; height: 38px; padding: 0 16px; border-radius: 10px; text-decoration: none; background: var(--accent); color: var(--accent-text); font-weight: 600; }
  .act { font-family: var(--font); font-size: 11px; color: var(--accent); background: var(--accent-soft); padding: 0 6px; border-radius: 4px; margin-right: 4px; flex: none; }
  .prog { height: 6px; border-radius: 6px; background: var(--panel-3); overflow: hidden; margin: 6px 0 4px; }
  .prog span { display: block; height: 100%; background: var(--accent); transition: width .4s; }
  code { background: var(--panel-2); padding: 1px 5px; border-radius: 4px; }
</style>

<script lang="ts">
  // Emptying the quarantine: the one place where files are deleted for good.
  // The server plans first (nothing is touched), every file is listed here, and the deletion
  // only runs after the user confirms the list. Possible last copies need an extra acknowledgement.
  import { onDestroy, onMount } from 'svelte';
  import { ApiError, ops, fmtBytes, itemStatusLabel, type OpView, type PurgeScope } from './api';
  import Sheet from './Sheet.svelte';
  import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import CircleCheck from '@lucide/svelte/icons/circle-check';

  let {
    request,
    allowedFiles,
    onclose
  }: {
    request: PurgeScope;
    /** A partial selection must not expand if a server ignores stack_keys. */
    allowedFiles?: ReadonlyMap<string, number>;
    onclose: (changed: boolean) => void;
  } = $props();

  /** `lost`: the server stopped answering during the run, so how far it got is not known. */
  let phase = $state<'planning' | 'review' | 'running' | 'done' | 'lost'>('planning');
  let plan = $state.raw<OpView | null>(null);
  let error = $state('');
  /** Also delete files for which no other copy could be confirmed (off unless the user asks). */
  let includeUnverified = $state(false);
  let understoodLast = $state(false);
  let shown = $state(300);
  let shownProblems = $state(100);
  /** Files dealt with so far while running. */
  let finished = $state(0);
  /** The connection broke during the run; progress is read back from the journal and the dialog may be closed. */
  let detached = $state(false);
  let changed = false;
  let gen = 0;
  let alive = true;

  const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

  /** A plan that nobody is looking at must not stay in the journal. Sent once per plan. */
  const dropped = new Set<number>();
  function discard(p: OpView | null, unloading = false) {
    if (p?.status !== 'planned' || dropped.has(p.id)) return;
    dropped.add(p.id);
    if (unloading) ops.discardOnUnload(p.id);
    else ops.discard(p.id).catch(() => {});
  }

  async function makePlan() {
    const my = ++gen;
    const old = plan;
    plan = null;
    phase = 'planning';
    error = '';
    understoodLast = false;
    shown = 300;
    shownProblems = 100;
    discard(old);
    try {
      const p = await ops.planPurge({ ...request, include_unverified: includeUnverified });
      // Closed or re-planned meanwhile: this plan is not shown to anyone, so it must not stay around.
      if (my !== gen || !alive) return discard(p);
      if (request.stack_keys && (!allowedFiles || p.items.some((item) => allowedFiles.get(item.src) !== item.size))) {
        discard(p);
        throw new ApiError('删除清单与所选文件不符，请关闭窗口后重新清点隔离区。');
      }
      plan = p;
    } catch (e) {
      if (my === gen) error = String(e);
    }
    if (my === gen) phase = 'review';
  }
  onMount(() => {
    makePlan();
  });
  onDestroy(() => {
    alive = false;
    if (phase === 'planning' || phase === 'review') discard(plan);
  });
  /** Closing or reloading the tab does not run onDestroy. */
  function pageHidden() {
    if (phase === 'planning' || phase === 'review') discard(plan, true);
  }
  /** Back from the browser's page cache: the plan was dropped when the page was left, so count again. */
  function pageShown(e: PageTransitionEvent) {
    if (e.persisted && (phase === 'planning' || phase === 'review')) makePlan();
  }

  function setInclude(on: boolean) {
    includeUnverified = on;
    makePlan();
  }

  /** Planned files that may be the last copy (only present after the user asked to include them). */
  const risky = $derived(plan?.status === 'planned' ? plan.items.filter((i) => i.error) : []);
  const items = $derived(risky.length && plan ? [...risky, ...plan.items.filter((i) => !i.error)] : plan?.items ?? []);
  const canRun = $derived(
    phase === 'review' && plan?.status === 'planned' && plan.items.length > 0 && (!risky.length || (includeUnverified && understoodLast))
  );
  const deleted = $derived(plan?.items.filter((i) => i.status === 'done') ?? []);
  const kept = $derived(plan?.items.filter((i) => i.status !== 'done') ?? []);
  const freed = $derived(deleted.reduce((n, i) => n + i.size, 0));
  const settledCount = (v: OpView) => v.items.filter((i) => i.status !== 'planned' && i.status !== 'in_progress').length;
  /** After a run that broke off, what the journal's item states mean for a file that is still listed. */
  const whyKept: Record<string, string> = { planned: '还没轮到就中断了', in_progress: '删除到一半时中断，文件可能已经不在了' };

  /** How many files of the operation are dealt with by now; null when the server did not say. */
  let hasProgress = true;
  async function counted(id: number): Promise<number | null> {
    if (hasProgress) {
      const p = await ops.progress(id).catch(() => null);
      if (typeof p?.done === 'number') return p.done + p.failed + (p.skipped ?? 0);
      // A server from before that endpoint existed: its operation list carries the same counts.
      hasProgress = false;
    }
    const me = await ops.list().then((l) => l.find((o) => o.id === id), () => undefined);
    return me ? me.done + me.failed : null;
  }

  async function run() {
    if (phase !== 'review' || !canRun || !plan) return;
    const id = plan.id;
    const problems = plan.problems;
    const total = plan.items.length;
    phase = 'running';
    error = '';
    detached = false;
    finished = 0;
    // `problems` only exists on the plan; the journal does not repeat it.
    const show = (v: OpView) => {
      if (alive) plan = { ...v, problems };
    };
    // Progress is a few numbers from the server, not the whole journal: one batch can hold tens of
    // thousands of files. One request at a time, and never so often that asking takes a real share
    // of the server's time.
    let over = false;
    (async () => {
      let pause = 1000;
      for (;;) {
        await sleep(pause);
        if (over || !alive) break;
        const t0 = performance.now();
        const n = await counted(id);
        pause = Math.max(1000, (performance.now() - t0) * 5);
        if (n !== null && !over) finished = Math.min(total, n);
      }
    })();
    try {
      const v = await ops.executePurge(id);
      over = true;
      show(v);
      changed = true;
      phase = 'done';
    } catch (e) {
      over = true;
      await afterFailedCall(id, e, show);
    }
  }

  /**
   * The execute call brought no result. Either the server refused before touching anything (a scan
   * is running, the plan was dropped in another window), or the connection broke while the server
   * goes on deleting. The journal says which, and is followed until the run is over.
   */
  async function afterFailedCall(id: number, e: unknown, show: (v: OpView) => void) {
    const refused = e instanceof ApiError && e.status !== 0;
    if (!refused) detached = true;
    let misses = 0;
    while (alive) {
      let v: OpView;
      try {
        v = await ops.get(id);
      } catch {
        // No answer several times in a row: the program was closed or the network is gone.
        if (++misses >= 5) {
          changed = true;
          phase = 'lost';
          return;
        }
        await sleep(1500);
        continue;
      }
      misses = 0;
      // Still marked as running after the server itself reported a failure: the run broke off
      // and nobody is deleting any more. Only a lost connection leaves a run that is worth following.
      if (v.status === 'running' && !refused) {
        finished = settledCount(v);
        // Wait on the light counts until the run is over; the full journal is read again only then.
        let quiet = 0;
        while (alive && detached) {
          await sleep(1500);
          const p = await ops.progress(id).catch(() => null);
          if (typeof p?.done !== 'number') {
            // No counts (an older server, or no answer): after a few tries, back to the full read above.
            if (++quiet >= 3) break;
            continue;
          }
          quiet = 0;
          finished = p.done + p.failed + (p.skipped ?? 0);
          if (p.status !== 'running') break;
        }
        continue;
      }
      if (v.status === 'planned') {
        // It never started.
        understoodLast = false;
        error = refused ? String(e) : '刚才的请求没有得到后台的答复，删除还没有开始。请再点一次。';
        phase = 'review';
      } else if (v.status === 'discarded') {
        // Dropped from another window: nothing was deleted, and this list can no longer be used.
        await makePlan();
        if (plan) error = '这份清单已经在别处被取消，刚才没有删除任何文件。已经重新清点，请再确认一次。';
      } else {
        show(v);
        // A refusal that still left a finished run behind is worth showing; a broken connection is not.
        error = refused ? String(e) : '';
        changed = true;
        phase = 'done';
      }
      detached = false;
      return;
    }
  }

  function close() {
    // While deleting, the dialog only closes if it has lost touch with the run (which then goes on without it).
    if (phase === 'running' && !detached) return;
    if (phase === 'planning' || phase === 'review') discard(plan);
    onclose(changed || phase === 'running');
  }
</script>

<svelte:window onpagehide={pageHidden} onpageshow={pageShown} />

<Sheet
  title={phase === 'done' ? (kept.length ? '清理结束' : '清理完成') : phase === 'lost' ? '清理结果未知' : '隔离区删除清单'}
  onclose={close}
  dismissable={phase !== 'running' || detached}
  width={820}
>
  {#if phase === 'planning'}
    <p class="muted wait"><LoaderCircle size={16} class="spin" /> 正在逐个核对所选文件的副本…</p>
  {:else if phase === 'lost'}
    <div class="result lost">
      <TriangleAlert size={22} />
      <div>
        <b>和栖光后台失去了联系，不知道删除进行到了哪一步。</b>
        <div class="small">
          {#if plan}失去联系前已经处理了 <span class="tnum">{finished.toLocaleString()} / {plan.items.length.toLocaleString()}</span> 个文件。{/if}
          已经删除的文件不能恢复。重新打开栖光后，这次清理会出现在“操作记录”里，隔离区页面也会重新清点剩下的文件。
        </div>
      </div>
    </div>
  {:else if phase === 'done' && plan}
    <div class="result" class:lost={!deleted.length}>
      {#if deleted.length}<CircleCheck size={22} />{:else}<TriangleAlert size={22} />{/if}
      <div>
        <b class="tnum">已永久删除 {deleted.length.toLocaleString()} 个文件，释放了 {fmtBytes(freed)}。</b>
        {#if kept.length}<div class="warn small">有 {kept.length.toLocaleString()} 个文件没有删除，原因见下面。</div>{/if}
      </div>
    </div>
    {#if error}<p class="bad small">{error}</p>{/if}
    {#if kept.length}
      <ul class="list">
        {#each kept.slice(0, shown) as it (it.seq)}
          <li>
            <div class="mono path">{it.src}</div>
            <span class="warn small">{whyKept[it.status] ?? itemStatusLabel[it.status] ?? it.status}{it.error ? `：${it.error}` : ''}</span>
          </li>
        {/each}
      </ul>
      {#if shown < kept.length}
        <button class="link" onclick={() => (shown += 500)}>再显示 {Math.min(500, kept.length - shown).toLocaleString()} 个</button>
      {/if}
    {/if}
  {:else}
    {#if phase === 'review' && plan?.items.length}
      <div class="danger-box">
        <TriangleAlert size={20} />
        <b>清单中的文件将被永久删除，无法撤销，也不会进入回收站。</b>
      </div>
    {/if}

    {#if error}<p class="bad">{error}</p>{/if}

    {#if plan}
      {#if phase === 'running'}
        <div class="prog"><span style:width="{plan.items.length ? (finished / plan.items.length) * 100 : 0}%"></span></div>
        <p class="muted small tnum">正在删除 {finished.toLocaleString()} / {plan.items.length.toLocaleString()}，请不要关闭栖光…</p>
        {#if detached}
          <p class="warn small">
            和后台的连接中断过，现在的进度是从操作记录里读回来的。关闭这个窗口不会中断清理，最后的结果会记在“操作记录”里。
          </p>
        {/if}
      {:else if plan.items.length}
        <p class="lead tnum">
          将删除 <b>{plan.items.length.toLocaleString()}</b> 个文件，释放 <b>{fmtBytes(plan.total_bytes)}</b>。
          {#if !risky.length}已确认每个文件都有副本。{/if}
        </p>
      {:else}
        <p class="lead">当前选择中没有可删除的文件。</p>
      {/if}

      {#if plan.problems.length && phase === 'review'}
        <div class="left-out">
          <b class="tnum">已保留 {plan.problems.length.toLocaleString()} 项</b>
          <details>
            <summary>查看文件和保留原因</summary>
            <ul class="list">
              {#each plan.problems.slice(0, shownProblems) as p}
                <li><div class="mono path">{p.path}</div><span class="warn small">{p.reason}</span></li>
              {/each}
            </ul>
            {#if plan.problems.length > shownProblems}
              <button class="link" onclick={() => (shownProblems += 100)}>再显示 {Math.min(100, plan.problems.length - shownProblems)} 项</button>
            {/if}
          </details>
          {#if !includeUnverified}
            <button class="link danger" onclick={() => setInclude(true)}>将未确认有副本的文件也加入清单…</button>
          {/if}
        </div>
      {/if}
      {#if includeUnverified && phase === 'review'}
        <p class="small">
          {#if risky.length}
            <span class="bad">标红的 {risky.length.toLocaleString()} 个文件可能是最后一份。</span>
          {:else}
            没有发现无法确认的文件。
          {/if}
          <button class="link" onclick={() => setInclude(false)}>仅删除已确认有副本的文件</button>
        </p>
      {/if}

      {#if plan.items.length}
        <ul class="list files" class:busy={phase === 'running'}>
          {#each items.slice(0, shown) as it (it.seq)}
            <li class:risk={!!it.error && it.status === 'planned'}>
              <div class="mono path">{it.src}</div>
              <span class="size tnum">{fmtBytes(it.size)}</span>
              {#if it.error && it.status === 'planned'}
                <div class="bad small why">可能是最后一份：{it.error}</div>
              {:else if it.status !== 'planned'}
                <div class="small why" class:warn={it.status !== 'done'} class:muted={it.status === 'done'}>
                  {it.status === 'done' ? '已删除' : (itemStatusLabel[it.status] ?? it.status)}{it.error ? `：${it.error}` : ''}
                </div>
              {/if}
            </li>
          {/each}
        </ul>
        {#if shown < items.length}
          <button class="link" onclick={() => (shown += 500)}>再显示 {Math.min(500, items.length - shown).toLocaleString()} 个</button>
        {/if}
      {/if}

      {#if phase === 'review' && risky.length}
        <div class="confirm">
          <label class="bad"><input type="checkbox" bind:checked={understoodLast} /> 我确认永久删除这 {risky.length.toLocaleString()} 个可能仅存的文件</label>
        </div>
      {/if}
    {/if}
  {/if}

  {#snippet footer()}
    {#if phase === 'done' || phase === 'lost'}
      <button class="primary" onclick={close}>{phase === 'done' ? '完成' : '关闭'}</button>
    {:else}
      <button onclick={close} disabled={phase === 'running' && !detached}>{phase === 'running' ? '关闭' : '取消'}</button>
      <button class="destroy" onclick={run} disabled={!canRun}>
        {#if phase === 'running'}
          <LoaderCircle size={15} class="spin" />正在删除…
        {:else}
          确认永久删除{plan?.items.length ? ` ${plan.items.length.toLocaleString()} 个文件` : ''}
        {/if}
      </button>
    {/if}
  {/snippet}
</Sheet>

<style>
  .wait { display: flex; align-items: center; gap: 8px; margin: 18px 0; }
  .lead { margin: 12px 0 8px; line-height: 1.7; }
  .danger-box { display: flex; gap: 12px; align-items: flex-start; padding: 12px 14px; border-radius: 12px; line-height: 1.6;
    background: color-mix(in srgb, var(--bad) 11%, transparent); border: 1px solid color-mix(in srgb, var(--bad) 38%, transparent); }
  .danger-box > :global(svg) { color: var(--bad); flex: none; margin-top: 2px; }
  .left-out { margin: 10px 0; padding: 10px 14px; border-radius: 12px; background: var(--panel-2); line-height: 1.6; display: flex; flex-direction: column; gap: 2px; align-items: flex-start; }
  .left-out details { align-self: stretch; }
  .left-out summary { cursor: pointer; color: var(--muted); font-size: 13px; padding: 4px 0; }
  .list { list-style: none; padding: 0; margin: 8px 0; border-top: 1px solid var(--line); }
  .list li { padding: 7px 0; border-bottom: 1px solid var(--line); }
  .path { word-break: break-all; }
  .files li { display: grid; grid-template-columns: minmax(0, 1fr) auto; column-gap: 12px; align-items: baseline; }
  .files .size { color: var(--muted); font-size: 12px; white-space: nowrap; }
  .files .why { grid-column: 1 / -1; }
  .files li.risk { background: color-mix(in srgb, var(--bad) 8%, transparent); margin: 0 -8px; padding-left: 8px; padding-right: 8px; border-radius: 6px; }
  .files.busy { opacity: .75; }
  .confirm { display: flex; flex-direction: column; gap: 10px; margin: 16px 0 4px; padding: 12px 14px; border: 1px solid var(--line-2); border-radius: 12px; }
  .confirm label { display: flex; gap: 10px; align-items: flex-start; line-height: 1.5; cursor: pointer; }
  .confirm input { width: 18px; height: 18px; flex: none; margin: 1px 0 0; accent-color: var(--bad); }
  .result { display: flex; gap: 12px; align-items: flex-start; margin: 6px 0 12px; line-height: 1.6; }
  .result > :global(svg) { color: var(--good); flex: none; margin-top: 2px; }
  .result.lost > :global(svg) { color: var(--warn); }
  .result .small { margin-top: 2px; }
  .prog { height: 6px; border-radius: 6px; background: var(--panel-3); overflow: hidden; margin: 14px 0 4px; }
  .prog span { display: block; height: 100%; background: var(--bad); transition: width .4s; }
  button.destroy { background: var(--bad); border-color: var(--bad); color: #fff; font-weight: 600; }
  button.destroy:hover:not(:disabled) { filter: brightness(1.08); }
  button.destroy:disabled { opacity: .45; }
  button.link.danger { color: var(--bad); text-align: left; white-space: normal; }
  @media (max-width: 480px) {
    button.destroy { white-space: normal; line-height: 1.3; padding: 4px 8px; }
    .files li { column-gap: 8px; }
  }
</style>

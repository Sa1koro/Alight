<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import { SvelteMap } from 'svelte/reactivity';
  import { api, ops, fmtBytes, thumbUrl, type DuplicateStack, type DuplicatePage, type DuplicateGroup, type OpView } from '$lib/api';
  import { openViewer } from '$lib/viewer-state.svelte';
  import { live } from '$lib/live.svelte';
  import OpDialog from '$lib/OpDialog.svelte';
  import { toast, ui } from '$lib/ui.svelte';
  import Check from '@lucide/svelte/icons/check';
  import ChevronLeft from '@lucide/svelte/icons/chevron-left';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import ShieldCheck from '@lucide/svelte/icons/shield-check';

  let data = $state.raw<DuplicatePage | null>(null);
  let offset = $state(0);
  const selected = new SvelteMap<number, DuplicateStack>();
  const pages = new Map<number, DuplicatePage>();
  let busy = $state(false);
  let plan = $state<OpView | null>(null);
  let error = $state('');
  let generation = 0;

  // `fresh` asks the server to list the duplicates again; turning a page keeps its listing.
  async function load(start = 0, initial = false, fresh = false): Promise<void> {
    const request = ++generation;
    busy = true;
    try {
      const result = pages.get(start) ?? await api.duplicates(start, fresh || !pages.size);
      if (request !== generation) return;
      if (result.groups.some((g) => !g.stacks)) throw new Error('请更新后台以按整套素材查看重复文件');
      if (start && !result.groups.length) return load(0, false, true);
      if (initial) suggest(result.groups);
      pages.set(start, result);
      data = result;
      offset = start;
      error = '';
      document.querySelector('main')?.scrollTo({ top: 0 });
    } catch (e) {
      if (request === generation) error = String(e);
    } finally {
      if (request === generation) busy = false;
    }
  }

  // A scan can split an asset, change group IDs or remove a drive. Never
  // apply suggestions automatically to a replacement set while reviewing it.
  function refresh() {
    const initial = generation === 0;
    if (selected.size && !plan) toast('资料库已更新，请重新勾选要移入隔离区的素材。');
    pages.clear();
    selected.clear();
    data = null;
    load(offset, initial, true);
  }
  $effect(() => {
    live.tick;
    untrack(refresh);
  });
  onDestroy(() => { generation++; });

  const chosen = $derived([...selected.values()].flatMap((s) => s.files));
  const chosenBytes = $derived(chosen.reduce((sum, file) => sum + file.size, 0));
  const onPage = $derived(data?.groups.reduce((count, g) => count + g.stacks.filter((s) => selected.has(s.id)).length, 0) ?? 0);

  function suggest(groups: DuplicateGroup[]) {
    for (const group of groups) {
      for (const stack of group.stacks) {
        if (stack.suggested_keep || stack.blocked) selected.delete(stack.id);
        else selected.set(stack.id, stack);
      }
    }
  }

  // When swapping which folder to keep, release as few previously selected
  // sets as necessary to keep an online match for each distinct media file.
  function toggle(group: DuplicateGroup, stack: DuplicateStack) {
    if (selected.delete(stack.id) || stack.blocked) return;
    const needed = new Set(stack.files.filter((p) => !p.sidecar).map((p) => p.group_id));
    const release = new Set<number>();
    for (const other of group.stacks) {
      if (other.id === stack.id || !other.online || selected.has(other.id)) continue;
      for (const part of other.files) needed.delete(part.group_id);
    }
    for (const other of group.stacks) {
      if (!selected.has(other.id)) continue;
      for (const part of other.files) if (needed.delete(part.group_id)) release.add(other.id);
    }
    if (needed.size) return;
    for (const id of release) selected.delete(id);
    selected.set(stack.id, stack);
  }

  async function planIt() {
    if (busy || plan || !selected.size) return;
    const request = ++generation;
    error = '';
    busy = true;
    try {
      const expected = new Map<number, { path: string; size: number }>();
      for (const stack of selected.values()) {
        const folder = stack.folder.replaceAll('\\', '/').replace(/\/$/, '');
        for (const file of stack.files) expected.set(file.file_id, { path: `${folder}/${file.name}`, size: file.size });
      }
      const result = await ops.planQuarantine([...expected.keys()], '按整套素材清理重复文件');
      const unexpected = result.items.some((item) => {
        const file = item.file_id === null ? undefined : expected.get(item.file_id);
        return !file || file.size !== item.size || file.path !== item.src.replaceAll('\\', '/');
      });
      if (request !== generation || unexpected) {
        await ops.discard(result.id).catch(() => {});
        if (request === generation) refresh();
        return;
      }
      plan = result;
    } catch (e) {
      if (request === generation) error = String(e);
    } finally {
      if (request === generation) busy = false;
    }
  }
  function finished(changed: boolean) {
    plan = null;
    if (!changed) return;
    selected.clear();
    live.tick++;
  }
</script>

<div class="page-pad">
  <h1 class="page-title">重复文件</h1>
  {#if error}<p class="bad">{error}</p>{/if}
  {#if data}
    {#if data.total}
      <p class="muted lead">
        共 <b>{data.total.toLocaleString()}</b> 组，建议移出 <b>{fmtBytes(data.wasted_bytes)}</b>。
        勾选一套会带上配对文件和旁车。换选保留位置时，系统会为每个原档留一份。<a href="/quarantine">查看隔离区</a>
      </p>
      <div class="bulk">
        <button disabled={busy} onclick={() => suggest(data!.groups)}>本页按建议勾选</button>
        <button disabled={busy || !selected.size} onclick={() => selected.clear()}>清空选择</button>
      </div>
    {/if}

    {#each data.groups as g (g.id)}
      {@const ids = g.stacks.flatMap((s) => s.asset_id === null ? [] : [s.asset_id])}
      <div class="group card">
        {#if ids.length}
          <button class="thumb" aria-label="对比这组素材" onclick={() => openViewer(ids[0], ids)}>
            <img src={thumbUrl(ids[0])} alt="" loading="lazy" />
          </button>
        {/if}
        <div class="members">
          {#each g.stacks as stack (stack.id)}
            {@const checked = selected.has(stack.id)}
            <label class="m" class:on={checked} class:off={!stack.online}>
              <input type="checkbox" checked={checked} disabled={busy || !!stack.blocked} onchange={() => toggle(g, stack)} />
              <div class="p">
                <div class="name mono">{stack.folder}
                  {#if checked}<span class="tag offl">移入隔离区</span>
                  {:else if stack.blocked}<span class="tag">{stack.blocked}</span>
                  {:else}<span class="tag keep"><ShieldCheck size={12} />保留</span>{/if}
                </div>
                {#each stack.files as file (file.file_id)}
                  <div class="part"><span>{file.name}</span><span class="muted small tnum">{fmtBytes(file.size)}</span></div>
                {/each}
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
        <button disabled={busy || offset === 0} onclick={() => load(offset - 100)}><ChevronLeft size={16} />上一页</button>
        <span class="muted tnum">{offset + 1} – {Math.min(offset + 100, data.total)} / {data.total.toLocaleString()}</span>
        <button disabled={busy || offset + 100 >= data.total} onclick={() => load(offset + 100)}>下一页<ChevronRight size={16} /></button>
      </div>
    {/if}
  {:else if !error}
    <p class="muted">正在加载…</p>
  {/if}
</div>

{#if data?.total}
  <div class="action glass" class:compact={ui.compact}>
    <span class="tnum">已选 <b>{selected.size}</b> 套 · {chosen.length} 个文件 · {fmtBytes(chosenBytes)}
      {#if selected.size > onPage}<small>含其他页 {selected.size - onPage} 套</small>{/if}
    </span>
    <span class="grow"></span>
    <button class="primary" disabled={busy || !chosen.length} onclick={planIt}>移入隔离区…</button>
  </div>
{/if}

{#if plan}
  <OpDialog {plan} onclose={finished} />
{/if}

<style>
  .lead { max-width: 760px; line-height: 1.7; margin-bottom: 20px; }
  .lead a { color: var(--accent); }
  .lead a:hover { text-decoration: underline; }
  .bulk { display: flex; gap: 8px; margin-bottom: 12px; }
  .action small { display: block; color: var(--muted); }
  .group { display: flex; gap: 16px; padding: 14px; margin-bottom: 12px; }
  .thumb { padding: 0; border: 0; width: 120px; height: 120px; flex: none; border-radius: 10px; overflow: hidden; background: var(--panel-2); }
  .thumb img { width: 100%; height: 100%; object-fit: cover; }
  .members { min-width: 0; flex: 1; display: flex; flex-direction: column; gap: 6px; }
  .m { display: flex; gap: 12px; align-items: flex-start; cursor: pointer; padding: 8px 10px; border-radius: 10px; border: 1px solid transparent; }
  .m:hover { background: var(--panel-2); }
  .m.on { border-color: rgba(239,93,85,.4); background: rgba(239,93,85,.07); }
  .m.off { opacity: .55; }
  .m input { margin-top: 3px; flex: none; }
  .p { min-width: 0; flex: 1; }
  .name { font-weight: 550; display: flex; gap: 8px; align-items: center; flex-wrap: wrap; word-break: break-all; }
  .part { display: flex; gap: 12px; align-items: baseline; justify-content: space-between; overflow-wrap: anywhere; margin-top: 4px; }
  .part .tnum { flex: none; }
  .tag { font-family: var(--font); display: inline-flex; gap: 3px; align-items: center; font-size: 12px; padding: 1px 7px; border-radius: 5px; font-weight: 600; background: var(--panel-3); }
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

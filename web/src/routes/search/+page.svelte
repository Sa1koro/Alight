<script lang="ts">
  // Photos that match a description, or look like another photo; best match first.
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { smart, thumbUrl, type TimelineAsset } from '$lib/api';
  import { live } from '$lib/live.svelte';
  import { filter, filterQuery } from '$lib/filter.svelte';
  import { chrome } from '$lib/chrome.svelte';
  import { ui } from '$lib/ui.svelte';
  import { openViewer } from '$lib/viewer-state.svelte';
  import { Selection } from '$lib/selection.svelte';
  import Gallery from '$lib/Gallery.svelte';
  import SelectionBar from '$lib/SelectionBar.svelte';
  import AssetMenu from '$lib/AssetMenu.svelte';
  import ActiveFilters from '$lib/ActiveFilters.svelte';
  import ScanSearch from '@lucide/svelte/icons/scan-search';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import X from '@lucide/svelte/icons/x';

  const text = $derived(page.url.searchParams.get('text')?.trim() ?? '');
  const similar = $derived(Number(page.url.searchParams.get('similar')) || null);
  const query = $derived(filterQuery());

  let items = $state.raw<TimelineAsset[] | null>(null);
  let error = $state('');
  let busy = $state(false);
  /** Whether search is switched on, and how far it got. */
  let state_ = $state<{ on: boolean; done: number; total: number } | null>(null);
  const selection = new Selection();
  let sheet = $state<'tags' | 'album' | 'move' | 'more' | 'ai' | 'edit' | null>(null);
  let menu = $state<{ id: number; x: number; y: number } | null>(null);
  let bar: SelectionBar | undefined = $state();
  let scrollTop = $state(0);

  let gen = 0;
  let last = '';
  $effect(() => {
    live.tick;
    run(text, similar, query);
  });
  async function run(text: string, similar: number | null, q: string) {
    const my = ++gen;
    const what = `${text}|${similar}|${q}`;
    if (what !== last) {
      selection.clear();
      scrollTop = 0;
    }
    last = what;
    if (!text && !similar) {
      items = null;
      error = '';
      busy = false;
      return;
    }
    busy = true;
    try {
      const r = similar ? await smart.similar(similar, q) : await smart.search(text, q);
      if (my !== gen) return;
      items = r.items;
      error = '';
    } catch (e) {
      if (my !== gen) return;
      items = null;
      error = String(e);
    }
    busy = false;
  }
  $effect(() => {
    smart
      .status()
      .then((s) => (state_ = { on: s.settings.clip, done: s.tasks.clip.counts?.done ?? 0, total: s.tasks.clip.counts?.total ?? 0 }))
      .catch(() => {});
  });

  const sections = $derived(items ? [{ key: 'hits', count: items.length, items }] : []);
  const ids = $derived((items ?? []).map((a) => a.id));
  const examples = ['海边的狗', '雪山日落', '生日蛋糕', '下雨的街道', '穿红衣服的小孩', '手写的笔记'];
  const search = (t: string) => goto(`/search?text=${encodeURIComponent(t)}`);
</script>

{#if state_ && !state_.on && !items}
  <div class="none">
    <ScanSearch size={44} strokeWidth={1.3} />
    <h2>用一句话找照片</h2>
    <p class="muted">开启智能搜索后，可以直接输入“海边的狗”“雪山日落”来找照片，也能找相似的照片。识别在这台电脑上进行，照片不会上传。</p>
    <a class="go" href="/settings#smart">去开启</a>
  </div>
{:else if !text && !similar}
  <div class="none">
    <ScanSearch size={44} strokeWidth={1.3} />
    <h2>想找什么样的照片？</h2>
    <p class="muted">在{ui.compact ? '右上角的搜索' : '上面的搜索框'}里描述画面，按匹配程度排列。</p>
    <div class="ex">{#each examples as x}<button class="chip" onclick={() => search(x)}>{x}</button>{/each}</div>
    <button onclick={() => chrome.searchFocus++}>开始搜索</button>
  </div>
{:else}
  <Gallery {sections} bind:scrollTop groupByDay={false} sectionHeader={false} {selection} onopen={(id, o) => openViewer(id, o)} oncontext={(id, x, y) => (menu = { id, x, y })}>
    {#snippet header()}
      <div class="head">
        <ActiveFilters />
        {#if similar}
          <div class="like"><img src={thumbUrl(similar)} alt="" /><span>和这张相似的照片</span><button class="icon" onclick={() => history.back()} title="返回" aria-label="返回"><X size={16} /></button></div>
        {/if}
        {#if error}<p class="bad">{error}</p>
        {:else if busy && !items}<p class="muted"><LoaderCircle size={15} class="spin" /> 正在搜索，第一次要先载入模型，会慢一些…</p>
        {:else if items && !items.length}<p class="muted">{state_ && state_.done < state_.total ? '还没有找到。识别还在进行，过一会儿再试。' : Object.keys(filter.f).length ? '在当前筛选里没有找到。' : '没有找到。'}</p>
        {:else if items}<p class="muted small">最像的排在前面{#if state_ && state_.done < state_.total}。已识别 {state_.done.toLocaleString()} / {state_.total.toLocaleString()} 项，剩下的识别完才能搜到{/if}</p>{/if}
      </div>
    {/snippet}
    {#snippet footer()}<div style:height="var(--bottom-safe)"></div>{/snippet}
  </Gallery>
{/if}

<SelectionBar bind:this={bar} bind:sheet {selection} all={ids} />
{#if menu}
  <AssetMenu {menu} {selection} onopen={(id) => openViewer(id, ids)} onsheet={(s) => (sheet = s)} onfavorite={(on) => bar?.favorite(on)} onhide={(on) => bar?.hide(on)} ondelete={() => bar?.remove()} onturn={(by) => bar?.turn(by)} onplay={() => bar?.play()} onclose={() => (menu = null)} />
{/if}

<style>
  .head { padding: 10px 30px 6px; }
  .head p { margin: 0; }
  .head p :global(svg) { vertical-align: -2px; }
  :global(.compact) .head { padding: 8px 12px 4px; }
  .like { display: flex; align-items: center; gap: 12px; margin-bottom: 8px; font-weight: 600; }
  .like img { width: 64px; height: 64px; object-fit: cover; border-radius: 10px; }
  .none { display: flex; flex-direction: column; align-items: center; text-align: center; max-width: 440px; margin: 12vh auto 0; padding: 0 20px; gap: 6px; }
  .none > :global(svg) { color: var(--muted); }
  .none h2 { margin: 8px 0 0; font-size: 19px; }
  .none p { margin: 0 0 10px; line-height: 1.7; }
  .ex { display: flex; flex-wrap: wrap; justify-content: center; gap: 8px; margin-bottom: 14px; }
  .go { background: var(--accent); color: var(--accent-text); font-weight: 600; padding: 9px 20px; border-radius: var(--radius-s); }
</style>

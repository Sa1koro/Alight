<script lang="ts">
  // What came into the library lately, grouped by the day it was indexed (not the day it was taken).
  import { api } from '$lib/api';
  import { live } from '$lib/live.svelte';
  import { openViewer } from '$lib/viewer-state.svelte';
  import { Selection } from '$lib/selection.svelte';
  import Gallery from '$lib/Gallery.svelte';
  import SelectionBar from '$lib/SelectionBar.svelte';
  import AssetMenu from '$lib/AssetMenu.svelte';
  import type { Section } from '$lib/gallery-layout';
  import { untrack } from 'svelte';

  /** A first scan adds everything on one day, so days are loaded in pages. */
  const PAGE = 400;
  type Part = Section & { day: string; offset: number };

  let sections = $state.raw<Part[]>([]);
  let ready = $state(false);
  let error = $state('');
  const selection = new Selection();
  let sheet = $state<'tags' | 'album' | 'move' | 'more' | 'ai' | 'edit' | null>(null);
  let menu = $state<{ id: number; x: number; y: number } | null>(null);
  let bar: SelectionBar | undefined = $state();

  const DAY = 86_400_000;
  function title(day: string) {
    const d = new Date(day + 'T00:00:00');
    const ago = Math.round((new Date().setHours(0, 0, 0, 0) - +d) / DAY);
    if (ago === 0) return '今天';
    if (ago === 1) return '昨天';
    return d.toLocaleDateString('zh-CN', { year: 'numeric', month: 'long', day: 'numeric' });
  }
  const fetchPart = async (p: Part): Promise<Part> => ({
    ...p,
    items: (await api.list(`added=${p.day}&order=added&limit=${PAGE}&offset=${p.offset}`)).items
  });

  let gen = 0;
  const loading = new Map<string, Promise<void>>();
  $effect(() => {
    live.tick;
    untrack(load);
  });
  async function load() {
    const my = ++gen;
    loading.clear();
    try {
      const days = await api.recent();
      const next: Part[] = days.flatMap(({ day, count }) =>
        Array.from({ length: Math.ceil(count / PAGE) }, (_, i) => ({
          key: `${day}:${i}`,
          day,
          offset: i * PAGE,
          title: title(day),
          subtitle: `添加了 ${count.toLocaleString()} 项`,
          cont: i > 0,
          count: Math.min(PAGE, count - i * PAGE),
          items: null
        }))
      );
      // What was loaded is loaded again before the switch, so the page does not blink or jump.
      const had = new Set(sections.filter((s) => s.items).map((s) => s.key));
      const fresh = await Promise.all(next.map((p) => (had.has(p.key) ? fetchPart(p) : p)));
      if (my !== gen) return;
      sections = fresh;
      error = '';
      ready = true;
      selection.retain(allIds);
    } catch (e) {
      if (my === gen) error = String(e);
    }
  }
  function need(si: number): Promise<void> {
    const s = sections[si];
    if (!s || s.items) return Promise.resolve();
    const running = loading.get(s.key);
    if (running) return running;
    const my = gen;
    const job = (async () => {
      try {
        const part = await fetchPart(s);
        if (my === gen) sections = sections.with(si, part);
      } finally {
        if (my === gen) loading.delete(s.key);
      }
    })();
    loading.set(s.key, job);
    return job;
  }
  const allIds = $derived(sections.flatMap((s) => (s.items ?? []).map((a) => a.id)));
</script>

<Gallery {sections} groupByDay={false} {selection} onneed={need} onopen={(id, o) => openViewer(id, o)} oncontext={(id, x, y) => (menu = { id, x, y })}>
  {#snippet header()}
    <div class="head">
      {#if error}<p class="bad">{error}</p>{/if}
      {#if ready && !sections.length}<p class="muted">还没有素材。到 <a class="link" href="/settings">素材与设置</a> 添加文件夹。</p>
      {:else}<p class="muted small">按栖光第一次扫描到它们的日期排列，和拍摄时间无关。</p>{/if}
    </div>
  {/snippet}
  {#snippet footer()}<div style:height="var(--bottom-safe)"></div>{/snippet}
</Gallery>

<SelectionBar bind:this={bar} bind:sheet {selection} all={allIds} />
{#if menu}
  <AssetMenu {menu} {selection} onopen={(id) => openViewer(id, allIds)} onsheet={(s) => (sheet = s)} onfavorite={(on) => bar?.favorite(on)} onhide={(on) => bar?.hide(on)} ondelete={() => bar?.remove()} onturn={(by) => bar?.turn(by)} onplay={() => bar?.play()} onclose={() => (menu = null)} />
{/if}

<style>
  .head { padding: 14px 30px 0; }
  .head p { margin: 0; }
  :global(.compact) .head { padding: 10px 12px 0; }
</style>

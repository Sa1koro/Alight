<script lang="ts">
  // Add or remove tags on a set of assets. Tags live in the library database only.
  import { org, type Tag } from './api';
  import { toast } from './ui.svelte';
  import Sheet from './Sheet.svelte';
  import Plus from '@lucide/svelte/icons/plus';
  import X from '@lucide/svelte/icons/x';

  let {
    ids,
    current = [],
    onclose
  }: {
    ids: number[];
    /** Tags the asset already has (single-asset editing in the viewer). */
    current?: { id: number; name: string }[];
    onclose: (changed: boolean) => void;
  } = $props();

  let all = $state<Tag[]>([]);
  let text = $state('');
  let busy = $state(false);
  let input = $state<HTMLInputElement>();
  $effect(() => {
    org.tags().then((t) => (all = t)).catch(() => {});
    setTimeout(() => input?.focus(), 50);
  });

  const has = (name: string) => current.some((c) => c.name.toLowerCase() === name.toLowerCase());
  const suggestions = $derived.by(() => {
    const s = text.trim().toLowerCase();
    return all.filter((t) => !has(t.name) && (!s || t.name.toLowerCase().includes(s))).slice(0, 40);
  });
  const exact = $derived(all.some((t) => t.name.toLowerCase() === text.trim().toLowerCase()));

  async function add(names: string[]) {
    names = names.map((n) => n.trim()).filter(Boolean);
    if (!names.length) return;
    busy = true;
    try {
      await org.tagAssets(ids, names);
      toast(`已为 ${ids.length} 项添加标签：${names.join('、')}`);
      onclose(true);
    } catch (e) {
      toast(String(e), 'error');
    }
    busy = false;
  }
  async function remove(id: number) {
    busy = true;
    try {
      await org.tagAssets(ids, [], [id]);
      onclose(true);
    } catch (e) {
      toast(String(e), 'error');
    }
    busy = false;
  }
  function key(e: KeyboardEvent) {
    if (e.key === 'Enter') {
      e.preventDefault();
      // Comma / 、 separated input adds several tags at once.
      add(text.split(/[,，、]/));
    }
  }
</script>

<Sheet title={ids.length === 1 ? '标签' : `给 ${ids.length.toLocaleString()} 项加标签`} onclose={() => onclose(false)} width={480}>
  {#if current.length}
    <div class="chips cur">
      {#each current as t (t.id)}
        <span class="chip on">#{t.name}<button class="x" disabled={busy} onclick={() => remove(t.id)} aria-label="移除标签"><X size={13} /></button></span>
      {/each}
    </div>
  {/if}
  <div class="new">
    <input bind:this={input} bind:value={text} placeholder="输入标签，回车添加（可用逗号分隔多个）" onkeydown={key} enterkeyhint="done" />
    <button class="primary" disabled={busy || !text.trim()} onclick={() => add(text.split(/[,，、]/))}><Plus size={16} />添加</button>
  </div>
  {#if text.trim() && !exact}<p class="muted small">回车新建标签「{text.trim()}」</p>{/if}
  {#if suggestions.length}
    <h4>已有标签</h4>
    <div class="chips">
      {#each suggestions as t (t.id)}
        <button class="chip" disabled={busy} onclick={() => add([t.name])}># {t.name}<span class="cnt">{t.count}</span></button>
      {/each}
    </div>
  {/if}
</Sheet>

<style>
  .chips { display: flex; flex-wrap: wrap; gap: 6px; }
  .cur { margin-bottom: 14px; }
  .chip .x { width: 20px; height: 20px; padding: 0; border: 0; background: none; color: inherit; margin-right: -6px; }
  .new { display: flex; gap: 8px; }
  .new input { flex: 1; }
  h4 { font-size: 12px; color: var(--muted); margin: 18px 0 8px; font-weight: 600; }
</style>

<script lang="ts">
  // Removable chips for the filters in effect, shown under the top bar.
  import X from '@lucide/svelte/icons/x';
  import { people, loadPeople } from './people.svelte';
  import { filter, activeCount, kindNames, type Filter } from './filter.svelte';

  let { albumName }: { albumName?: string } = $props();

  type Chip = { label: string; clear: Partial<Filter> };
  const chips = $derived.by(() => {
    const f = filter.f;
    const out: Chip[] = [];
    if (f.q) out.push({ label: `“${f.q}”`, clear: { q: undefined } });
    if (f.album) out.push({ label: `相册 · ${albumName ?? f.album}`, clear: { album: undefined } });
    if (f.hidden) out.push({ label: '已隐藏', clear: { hidden: undefined } });
    if (f.kind?.length) out.push({ label: f.kind.map((k) => kindNames[k] ?? k).join('、'), clear: { kind: [] } });
    if (f.favorite) out.push({ label: '收藏', clear: { favorite: undefined } });
    if (f.from || f.to) out.push({ label: f.from === f.to ? f.from! : `${f.from ?? '…'} ~ ${f.to ?? '…'}`, clear: { from: undefined, to: undefined } });
    if (f.added) out.push({ label: `${f.added} 添加`, clear: { added: undefined } });
    if (f.tag?.length) out.push({ label: f.tag.length === 1 && f.tag[0] === '(none)' ? '无标签' : `标签 · ${f.tag.length}`, clear: { tag: [] } });
    if (f.rating) out.push({ label: `${f.rating} 星以上`, clear: { rating: undefined } });
    if (f.model?.length) out.push({ label: f.model.length === 1 ? (f.model[0] === '(none)' ? '未知设备' : f.model[0]) : `设备 · ${f.model.length}`, clear: { model: [] } });
    if (f.lens?.length) out.push({ label: f.lens.length === 1 ? f.lens[0] : `镜头 · ${f.lens.length}`, clear: { lens: [] } });
    if (f.ext?.length) out.push({ label: f.ext.map((e) => e.toUpperCase()).join('、'), clear: { ext: [] } });
    if (f.place?.length) out.push({ label: f.place.length === 1 ? (f.place[0] === '(none)' ? '未知地点' : f.place[0].split('/').at(-1)!) : `地点 · ${f.place.length}`, clear: { place: [] } });
    if (f.person?.length) out.push({ label: f.person.map((p) => people.list.find((x) => String(x.id) === p)?.name || '未命名的人').join('、'), clear: { person: [] } });
    if (f.gps) out.push({ label: f.gps === 'yes' ? '有位置' : '无位置', clear: { gps: undefined } });
    if (f.date) out.push({ label: f.date === 'exact' ? '时间准确' : '时间为推测', clear: { date: undefined } });
    return out;
  });
  $effect(() => {
    if (filter.f.person?.length) loadPeople();
  });
  function clearAll() {
    filter.f = filter.f.dir ? { dir: filter.f.dir } : {};
  }
</script>

{#if chips.length}
  <div class="af">
    {#each chips as c (c.label)}
      <button class="chip on" onclick={() => (filter.f = { ...filter.f, ...c.clear })}>{c.label}<X size={13} /></button>
    {/each}
    {#if activeCount() > 1}<button class="link small" onclick={clearAll}>全部清除</button>{/if}
  </div>
{/if}

<style>
  .af { display: flex; gap: 6px; align-items: center; overflow-x: auto; padding: 2px 0 10px; scrollbar-width: none; }
  .af::-webkit-scrollbar { display: none; }
  .chip { flex: none; height: 28px; padding: 0 8px 0 12px; }
</style>

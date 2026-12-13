<script lang="ts">
  // Put assets into an album (or a new one).
  import { org, thumbUrl, type Album } from './api';
  import { toast } from './ui.svelte';
  import Sheet from './Sheet.svelte';
  import Plus from '@lucide/svelte/icons/plus';
  import BookImage from '@lucide/svelte/icons/book-image';

  let { ids, onclose }: { ids: number[]; onclose: (changed: boolean) => void } = $props();
  let albums = $state<Album[] | null>(null);
  let name = $state('');
  let busy = $state(false);
  $effect(() => {
    org.albums().then((a) => (albums = a)).catch(() => (albums = []));
  });

  async function addTo(a: { id: number; name: string }) {
    busy = true;
    try {
      await org.albumAssets(a.id, ids);
      toast(`已加入相册「${a.name}」`);
      onclose(true);
    } catch (e) {
      toast(String(e), 'error');
    }
    busy = false;
  }
  async function create() {
    const n = name.trim();
    if (!n) return;
    busy = true;
    try {
      const { id } = await org.createAlbum(n);
      await addTo({ id, name: n });
    } catch (e) {
      toast(String(e), 'error');
    }
    busy = false;
  }
</script>

<Sheet title="加入相册" onclose={() => onclose(false)} width={480}>
  <div class="new">
    <input bind:value={name} placeholder="新相册名称" onkeydown={(e) => e.key === 'Enter' && create()} />
    <button class="primary" disabled={busy || !name.trim()} onclick={create}><Plus size={16} />新建并加入</button>
  </div>
  <div class="list">
    {#each albums ?? [] as a (a.id)}
      <button class="row" disabled={busy} onclick={() => addTo(a)}>
        <span class="cover">{#if a.cover}<img src={thumbUrl(a.cover)} alt="" />{:else}<BookImage size={18} />{/if}</span>
        <span class="name">{a.name}</span>
        <span class="muted small tnum">{a.count.toLocaleString()}</span>
      </button>
    {:else}
      {#if albums}<p class="muted small">还没有相册。</p>{/if}
    {/each}
  </div>
</Sheet>

<style>
  .new { display: flex; gap: 8px; margin-bottom: 12px; }
  .new input { flex: 1; }
  .list { display: flex; flex-direction: column; gap: 2px; }
  .row { justify-content: flex-start; gap: 12px; background: none; border: 0; padding: 6px; border-radius: 10px; }
  .cover { width: 44px; height: 44px; border-radius: 8px; overflow: hidden; background: var(--panel-2); display: grid; place-items: center; flex: none; color: var(--muted); }
  .cover img { width: 100%; height: 100%; object-fit: cover; }
  .name { flex: 1; text-align: left; overflow: hidden; text-overflow: ellipsis; }
</style>

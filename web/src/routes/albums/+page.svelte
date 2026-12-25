<script lang="ts">
  // Albums and tags. Both are library-only (database), so editing them never touches media disks.
  import { goto } from '$app/navigation';
  import { org, thumbUrl, type Album, type Tag } from '$lib/api';
  import { filter } from '$lib/filter.svelte';
  import { chrome } from '$lib/chrome.svelte';
  import { toast } from '$lib/ui.svelte';
  import Sheet from '$lib/Sheet.svelte';
  import BookImage from '@lucide/svelte/icons/book-image';
  import Plus from '@lucide/svelte/icons/plus';
  import Pencil from '@lucide/svelte/icons/pencil';
  import Trash from '@lucide/svelte/icons/trash-2';
  import EyeOff from '@lucide/svelte/icons/eye-off';
  import Heart from '@lucide/svelte/icons/heart';

  let albums = $state<Album[] | null>(null);
  let tags = $state<Tag[] | null>(null);
  let editing = $state(false);
  let error = $state('');
  let dialog = $state<{ kind: 'new-album' | 'album' | 'tag'; id?: number; name: string } | null>(null);

  async function load() {
    try {
      [albums, tags] = await Promise.all([org.albums(), org.tags()]);
      error = '';
    } catch (e) {
      error = String(e);
      albums ??= [];
      tags ??= [];
    }
  }
  $effect(() => {
    load();
  });

  function openAlbum(a: Album) {
    if (editing) return (dialog = { kind: 'album', id: a.id, name: a.name });
    chrome.albumName = a.name;
    filter.f = { album: String(a.id) };
    goto('/');
  }
  function openTag(t: Tag) {
    if (editing) return (dialog = { kind: 'tag', id: t.id, name: t.name });
    filter.f = { tag: [String(t.id)] };
    goto('/');
  }
  function openHidden() {
    filter.f = { hidden: 'only' };
    goto('/');
  }
  function openFavorites() {
    filter.f = { favorite: true };
    goto('/');
  }

  async function submit() {
    if (!dialog) return;
    const name = dialog.name.trim();
    if (!name) return;
    try {
      if (dialog.kind === 'new-album') await org.createAlbum(name);
      else if (dialog.kind === 'album') await org.renameAlbum(dialog.id!, name);
      else await org.updateTag(dialog.id!, { name });
      dialog = null;
      await load();
    } catch (e) {
      toast(String(e), 'error');
    }
  }
  async function remove() {
    if (!dialog || dialog.kind === 'new-album') return;
    const what = dialog.kind === 'album' ? `相册「${dialog.name}」` : `标签「${dialog.name}」`;
    if (!confirm(`删除${what}？\n\n只会删除软件里的记录，照片本身不受影响。`)) return;
    try {
      if (dialog.kind === 'album') await org.deleteAlbum(dialog.id!);
      else await org.deleteTag(dialog.id!);
      dialog = null;
      await load();
    } catch (e) {
      toast(String(e), 'error');
    }
  }
</script>

<div class="page-pad">
  <div class="titlerow">
    <h1 class="page-title">相册</h1>
    <span class="grow"></span>
    <button class:primary={editing} onclick={() => (editing = !editing)}><Pencil size={15} />{editing ? '完成' : '管理'}</button>
    <button onclick={() => (dialog = { kind: 'new-album', name: '' })}><Plus size={16} />新建相册</button>
  </div>
  {#if error}<p class="bad">{error}</p>{/if}

  <div class="grid">
    <button class="album" onclick={openFavorites} disabled={editing}>
      <div class="cover fav"><Heart size={36} strokeWidth={1.5} fill="currentColor" /></div>
      <div class="name">收藏</div>
    </button>
    <button class="album" onclick={openHidden} disabled={editing}>
      <div class="cover"><EyeOff size={34} strokeWidth={1.5} /></div>
      <div class="name">已隐藏</div>
    </button>
    {#each albums ?? [] as a (a.id)}
      <button class="album" class:editing onclick={() => openAlbum(a)}>
        <div class="cover">
          {#if a.cover}<img src={thumbUrl(a.cover)} alt="" loading="lazy" />{:else}<BookImage size={32} strokeWidth={1.4} />{/if}
          {#if editing}<span class="edit"><Pencil size={16} /></span>{/if}
        </div>
        <div class="name">{a.name}</div>
        <div class="muted small tnum">{a.count.toLocaleString()} 项</div>
      </button>
    {/each}
  </div>
  {#if albums && albums.length === 0}
    <p class="muted hint">在时间轴里选中照片，点「加入相册」就能建相册。相册只记在软件的数据库里，不会移动或复制文件。</p>
  {/if}

  <h2 class="sub">标签</h2>
  {#if tags && tags.length === 0}
    <p class="muted hint">还没有标签。选中照片后点「标签」添加；也可以在设置里从 Eagle 导入。</p>
  {/if}
  <div class="tags">
    {#each tags ?? [] as t (t.id)}
      <button class="chip" class:editing onclick={() => openTag(t)}>
        {#if editing}<Pencil size={12} />{:else}#{/if}{t.name}<span class="cnt">{t.count.toLocaleString()}</span>
      </button>
    {/each}
  </div>
</div>

{#if dialog}
  <Sheet title={dialog.kind === 'new-album' ? '新建相册' : dialog.kind === 'album' ? '编辑相册' : '编辑标签'} onclose={() => (dialog = null)} width={440}>
    <input class="name-in" bind:value={dialog.name} placeholder="名称" onkeydown={(e) => e.key === 'Enter' && submit()} />
    {#if dialog.kind === 'tag'}<p class="muted small">改成已有标签的名字会把两个标签合并。</p>{/if}
    {#snippet footer()}
      {#if dialog?.kind !== 'new-album'}<button class="danger" onclick={remove}><Trash size={15} />删除</button><span class="grow"></span>{/if}
      <button onclick={() => (dialog = null)}>取消</button>
      <button class="primary" onclick={submit} disabled={!dialog?.name.trim()}>保存</button>
    {/snippet}
  </Sheet>
{/if}

<style>
  .titlerow { display: flex; align-items: center; gap: 8px; margin-bottom: 14px; }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(180px, 1fr)); gap: 18px; }
  :global(.compact) .grid { grid-template-columns: repeat(2, 1fr); gap: 12px; }
  .album { flex-direction: column; align-items: stretch; gap: 6px; background: none; border: 0; padding: 0; text-align: left; border-radius: 14px; }
  .album:hover:not(:disabled) { background: none; }
  .album:disabled { opacity: .45; }
  .cover { position: relative; aspect-ratio: 1; border-radius: 14px; overflow: hidden; background: var(--panel); display: grid; place-items: center; color: var(--faint);
    border: 1px solid var(--line); }
  .cover img { width: 100%; height: 100%; object-fit: cover; transition: transform .3s var(--ease); }
  .album:hover .cover img { transform: scale(1.04); }
  .cover.fav { color: #ff6b81; background: linear-gradient(135deg, rgba(255,107,129,.18), rgba(255,107,129,.04)); }
  .edit { position: absolute; inset: 0; display: grid; place-items: center; background: rgba(0,0,0,.45); color: #fff; }
  .name { font-weight: 600; font-size: 14px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; padding: 0 2px; }
  .small { padding: 0 2px; }
  .sub { font-size: 17px; margin: 32px 0 12px; }
  .tags { display: flex; flex-wrap: wrap; gap: 8px; }
  .tags .chip { height: 34px; font-size: 14px; }
  .tags .chip.editing { border-style: dashed; }
  .hint { max-width: 560px; }
  .name-in { width: 100%; }
</style>

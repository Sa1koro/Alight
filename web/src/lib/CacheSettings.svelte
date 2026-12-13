<script lang="ts">
  // What the library folder holds besides the database: thumbnails, previews, converted videos, map tiles.
  // All of it can be made again, so any of it can be cleared to get space back.
  import { onMount } from 'svelte';
  import { media, fmtBytes, type CacheInfo } from './api';
  import { toast } from './ui.svelte';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';

  let { onchanged }: { onchanged?: () => void } = $props();

  let info = $state<CacheInfo | null>(null);
  let error = $state('');
  let busy = $state<string | null>(null);

  async function load() {
    try {
      info = await media.cache();
      error = '';
    } catch (e) {
      error = String(e);
    }
  }
  onMount(() => {
    load();
  });

  const about: Record<string, string> = {
    thumbs: '时间轴和文件夹里的小图。清空后会在浏览时重新生成，照片多时需要一段时间',
    previews: '查看 RAW、HEIC 等格式时用的大图，用到时再生成',
    full: '放大到 100% 时用的原始分辨率图片，用到时再生成',
    video: '浏览器播不了的视频转码后的文件。清空后再看要重新转码',
    tiles: '看过的地图区域。清空后需要联网重新下载'
  };
  async function clear(kind: string, name: string, bytes: number) {
    const extra = kind === 'thumbs' ? '\n\n缩略图要重新生成，照片很多时会花不少时间。' : '';
    if (!confirm(`清空「${name}」缓存（${fmtBytes(bytes)}）？${extra}\n\n只删除栖光自己生成的文件，你的照片和视频不受影响。`)) return;
    busy = kind;
    try {
      const r = await media.clearCache([kind]);
      toast(`已清空，释放了 ${fmtBytes(r.freed_bytes)}`);
      await load();
      onchanged?.();
    } catch (e) {
      toast(String(e), 'error');
    }
    busy = null;
  }
</script>

{#if error}
  <p class="bad small">{error}</p>
{:else if !info}
  <p class="muted small"><LoaderCircle size={14} class="spin" /> 正在统计…</p>
{:else}
  <p class="muted small lead">这些都是栖光自己生成、可以重新生成的文件，共 <b class="tnum">{fmtBytes(info.bytes)}</b>。空间紧张时可以按类别清空，不影响照片、标签和相册。</p>
  <div class="kinds">
    {#each info.kinds as k (k.kind)}
      <div class="kind">
        <div class="km">
          <div><b>{k.name}</b> <span class="muted small tnum">{k.files.toLocaleString()} 个文件</span></div>
          <div class="muted small">{about[k.kind] ?? ''}</div>
        </div>
        <span class="size tnum">{fmtBytes(k.bytes)}</span>
        <button onclick={() => clear(k.kind, k.name, k.bytes)} disabled={busy !== null || !k.files}>
          {#if busy === k.kind}<LoaderCircle size={15} class="spin" />{/if}清空
        </button>
      </div>
    {/each}
  </div>
  <div class="mono path">{info.dir}</div>
{/if}

<style>
  .lead { margin: 0 0 6px; line-height: 1.65; }
  .kinds { display: flex; flex-direction: column; }
  .kind { display: flex; align-items: center; gap: 14px; padding: 10px 2px; border-top: 1px solid var(--line); }
  .km { flex: 1; min-width: 0; line-height: 1.5; }
  .size { flex: none; font-weight: 600; min-width: 5.5em; text-align: right; }
  .path { color: var(--faint); word-break: break-all; margin-top: 8px; }
  @media (max-width: 760px) {
    .kind { flex-wrap: wrap; gap: 8px; }
    .km { flex-basis: 100%; }
    .size { text-align: left; flex: 1; }
  }
</style>

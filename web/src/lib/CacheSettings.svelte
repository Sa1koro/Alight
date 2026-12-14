<script lang="ts">
  // What the library folder holds besides the database: thumbnails, previews, converted videos, map tiles.
  // All of it can be made again, so any of it can be cleared to get space back.
  import { onMount } from 'svelte';
  import { media, fmtBytes, ApiError, type CacheInfo } from './api';
  import { toast } from './ui.svelte';
  import { server, refreshStatus, stageName } from './server.svelte';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import RefreshCw from '@lucide/svelte/icons/refresh-cw';

  let { onchanged }: { onchanged?: () => void } = $props();

  let info = $state<CacheInfo | null>(null);
  let error = $state('');
  /** The kind being cleared, or 'rebuild'. */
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

  // The scan, a thumbnail pass or a copy of the library: one background task at a time. Thumbnails
  // are not cleared or made again while one runs: the server would only queue the request until
  // the task ends, and clearing under a running thumbnail pass throws its work away.
  const task = $derived(server.status?.progress.running ? server.status.progress : null);
  const running = $derived(!!task);
  // The sizes change while thumbnails are made: count again when the task ends.
  let wasRunning = false;
  $effect(() => {
    if (wasRunning && !running) load();
    wasRunning = running;
  });

  const about: Record<string, string> = {
    thumbs: '时间轴和文件夹里的小图。清空后会立刻在后台重新生成，照片多时需要一段时间。只是想换掉有问题的旧图（发暗、方向不对），点“重新生成”，旧图会留到新图做好',
    previews: '查看 RAW、HEIC 等格式时用的大图，用到时再生成',
    full: '放大到 100% 时用的原始分辨率图片，用到时再生成',
    video: '浏览器播不了的视频转码后的文件。清空后再看要重新转码',
    tiles: '看过的地图区域。清空后需要联网重新下载'
  };
  async function clear(kind: string, name: string, bytes: number) {
    const extra = kind === 'thumbs' ? '\n\n清空后会立刻在后台全部重新生成，照片很多时会花不少时间，这些空间之后还会再占上。' : '';
    if (!confirm(`清空「${name}」缓存（${fmtBytes(bytes)}）？${extra}\n\n只删除栖光自己生成的文件，你的照片和视频不受影响。`)) return;
    busy = kind;
    try {
      const r = await media.clearCache([kind]);
      let text = `已清空，释放了 ${fmtBytes(r.freed_bytes)}`;
      if (kind === 'thumbs') {
        if (r.regenerating) text += '，正在后台重新生成缩略图';
        // Another task got in first. The server starts the pass when that task ends, unless it is
        // stopped by hand; until then thumbnails are made as they are looked at.
        else if (r.regenerating === false) text += '。现在有其他任务在运行，等它正常结束后会自动重新生成缩略图';
      }
      toast(text);
      // Thumbnails and previews get new addresses, and a background pass may have started.
      refreshStatus();
      await load();
      onchanged?.();
    } catch (e) {
      toast(String(e), 'error');
    }
    busy = null;
  }
  async function rebuild() {
    const ok = confirm(
      '重新生成全部缩略图？\n\n会在后台把每张照片和视频的缩略图重新做一遍，照片很多时要花不少时间。期间可以照常使用，旧的缩略图会一直显示到新的做好。查看时用的大图也会清掉，下次打开时重新生成。\n\n只处理栖光自己生成的文件，你的照片和视频不受影响。'
    );
    if (!ok) return;
    busy = 'rebuild';
    try {
      // No count here: `reset` leaves out thumbnails that were already waiting (after a clear, say),
      // which the same pass makes too. The progress line has the real numbers.
      const r = await media.rebuildThumbs();
      // Not started: another task got in first, and the server starts the pass when it ends
      // (unless it is stopped by hand; then at the next start of the program).
      toast(r.started ? '已开始在后台重新生成全部缩略图' : '现在有其他任务在运行，等它正常结束后会自动开始重新生成全部缩略图');
      refreshStatus();
      await load();
      onchanged?.();
    } catch (e) {
      const old = e instanceof ApiError && (e.status === 404 || e.status === 405);
      toast(old ? '当前运行的后台版本还不支持重新生成全部缩略图，请先更新栖光' : String(e), 'error');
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
      {@const waits = k.kind === 'thumbs' && !!task}
      <div class="kind">
        <div class="km">
          <div><b>{k.name}</b> <span class="muted small tnum">{k.files.toLocaleString()} 个文件</span></div>
          <div class="muted small">{about[k.kind] ?? ''}</div>
          {#if waits && task}
            <div class="task small">
              <LoaderCircle size={13} class="spin" />
              <span>后台正在{stageName(task)}{#if task.total}{' '}<span class="tnum">{task.done.toLocaleString()} / {task.total.toLocaleString()}</span>{/if}，结束后才能清空或重新生成</span>
            </div>
          {/if}
        </div>
        <span class="size tnum">{fmtBytes(k.bytes)}</span>
        {#if k.kind === 'thumbs'}
          <button onclick={rebuild} disabled={busy !== null || waits} title="把全部缩略图重新做一遍，旧图会留到新图做好">
            {#if busy === 'rebuild'}<LoaderCircle size={15} class="spin" />{:else}<RefreshCw size={15} />{/if}重新生成
          </button>
        {/if}
        <button onclick={() => clear(k.kind, k.name, k.bytes)} disabled={busy !== null || waits || !k.files}>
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
  .task { display: flex; gap: 6px; align-items: baseline; margin-top: 3px; color: var(--text); }
  .task :global(svg) { flex: none; align-self: center; }
  .size { flex: none; font-weight: 600; min-width: 5.5em; text-align: right; }
  .path { color: var(--faint); word-break: break-all; margin-top: 8px; }
  @media (max-width: 760px) {
    .kind { flex-wrap: wrap; gap: 8px; }
    .km { flex-basis: 100%; }
    .size { text-align: left; flex: 1; }
  }
</style>

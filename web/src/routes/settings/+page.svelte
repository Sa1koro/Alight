<script lang="ts">
  import { onMount } from 'svelte';
  import { api, type Root, type Status } from '$lib/api';

  let roots = $state<Root[]>([]);
  let status = $state<Status | null>(null);
  let path = $state('');
  let msg = $state('');

  async function refresh() {
    [roots, status] = await Promise.all([api.roots(), api.status()]);
  }
  onMount(() => {
    refresh();
    const t = setInterval(() => api.status().then((s) => (status = s)), 1500);
    return () => clearInterval(t);
  });

  async function add() {
    msg = '';
    try {
      await api.addRoot(path);
      path = '';
      await refresh();
    } catch (e) {
      msg = String(e);
    }
  }
  async function remove(r: Root) {
    if (!confirm(`从素材库中移除「${r.path}」？\n\n只会删除软件里的索引记录，硬盘上的文件不受影响。`)) return;
    await api.removeRoot(r.id);
    await refresh();
  }
  async function scan() {
    msg = '';
    const r = await api.scan();
    if (!r.started) msg = '已经在扫描中';
  }
</script>

<div class="wrap">
  <h1>素材文件夹</h1>
  <p class="muted">添加硬盘上的文件夹，软件会就地建立索引。原文件不会被复制、移动或修改；数据库和缩略图存放在单独的库目录里。</p>

  <div class="add">
    <input type="text" bind:value={path} placeholder="例如 E:\手机备份 或 F:\" onkeydown={(e) => e.key === 'Enter' && add()} />
    <button class="primary" onclick={add} disabled={!path.trim()}>添加</button>
  </div>
  {#if msg}<p class="err">{msg}</p>{/if}

  <table>
    <thead><tr><th>文件夹</th><th>硬盘</th><th>文件数</th><th>上次扫描</th><th></th></tr></thead>
    <tbody>
      {#each roots as r (r.id)}
        <tr>
          <td class="mono">{r.path}</td>
          <td>{r.volume_label ?? ''} {#if r.online}<span class="ok">在线</span>{:else}<span class="off">离线</span>{/if}</td>
          <td>{r.files}</td>
          <td class="muted">{r.last_scan_at?.replace('T', ' ').replace('Z', ' UTC') ?? '从未'}</td>
          <td><button onclick={() => remove(r)}>移除</button></td>
        </tr>
      {:else}
        <tr><td colspan="5" class="muted">还没有添加文件夹</td></tr>
      {/each}
    </tbody>
  </table>

  <div class="actions">
    {#if status?.progress.running}
      <button onclick={() => api.cancel()}>停止</button>
      <span>{status.progress.stage} {status.progress.total ? `${status.progress.done}/${status.progress.total}` : ''}</span>
    {:else}
      <button class="primary" onclick={scan} disabled={!roots.length}>扫描全部</button>
    {/if}
  </div>

  {#if status}
    {#if status.progress.last_error}<p class="err">{status.progress.last_error}</p>{/if}
    {#if status.progress.log.length}
      <pre class="log">{status.progress.log.join('\n')}</pre>
    {/if}
    <h2>工具</h2>
    <ul>
      <li>ExifTool：{#if status.tools.exiftool}<span class="mono">{status.tools.exiftool}</span>{:else}<span class="off">未找到</span>（拍摄时间只能从文件名推断）{/if}</li>
      <li>FFmpeg：{#if status.tools.ffmpeg}<span class="mono">{status.tools.ffmpeg}</span>{:else}<span class="off">未找到</span>（视频和 HEIC 没有缩略图）{/if}</li>
    </ul>
    <h2>统计</h2>
    <ul>
      <li>照片和视频：{status.counts.assets}</li>
      <li>文件：{status.counts.files}（已消失 {status.counts.missing_files}）</li>
      <li>有 GPS：{status.counts.with_gps}</li>
      <li>缩略图失败：{status.counts.thumbs_failed}</li>
      <li>重复文件组：{status.counts.duplicate_groups}</li>
    </ul>
  {/if}
</div>

<style>
  .wrap { max-width: 960px; padding: 24px 32px; }
  h1 { font-size: 22px; margin: 0 0 8px; } h2 { font-size: 15px; margin: 24px 0 8px; }
  .add { display: flex; gap: 8px; margin: 16px 0; } .add input { flex: 1; }
  table { width: 100%; border-collapse: collapse; margin-top: 8px; }
  th, td { text-align: left; padding: 8px; border-bottom: 1px solid var(--line); }
  th { color: var(--muted); font-weight: 500; }
  .ok { color: var(--good); font-size: 12px; } .off { color: var(--bad); font-size: 12px; }
  .err { color: var(--bad); }
  .actions { display: flex; gap: 12px; align-items: center; margin-top: 16px; }
  .log { background: var(--panel); padding: 8px 12px; border-radius: 6px; font-size: 12px; white-space: pre-wrap; }
</style>

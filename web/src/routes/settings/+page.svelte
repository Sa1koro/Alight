<script lang="ts">
  import { onMount } from 'svelte';
  import { api, fmtBytes, type Root, type EagleReport, type StorageInfo } from '$lib/api';
  import { ui, setTheme, toast } from '$lib/ui.svelte';
  import { live } from '$lib/live.svelte';
  import { server, refreshStatus, stageName } from '$lib/server.svelte';
  import Plus from '@lucide/svelte/icons/plus';
  import HardDrive from '@lucide/svelte/icons/hard-drive';
  import RefreshCw from '@lucide/svelte/icons/refresh-cw';
  import Square from '@lucide/svelte/icons/square';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import Trash from '@lucide/svelte/icons/trash-2';
  import Smartphone from '@lucide/svelte/icons/smartphone';
  import Database from '@lucide/svelte/icons/database';
  import Clapperboard from '@lucide/svelte/icons/clapperboard';
  import MapIcon from '@lucide/svelte/icons/map';
  import Archive from '@lucide/svelte/icons/archive';
  import MapSettings from '$lib/MapSettings.svelte';
  import MediaSettings from '$lib/MediaSettings.svelte';
  import SmartSettings from '$lib/SmartSettings.svelte';
  import ScanSearch from '@lucide/svelte/icons/scan-search';
  import CacheSettings from '$lib/CacheSettings.svelte';

  let roots = $state<Root[]>([]);
  const status = $derived(server.status);
  let path = $state('');
  let msg = $state('');

  let storage = $state<StorageInfo | null>(null);
  let storePath = $state('');
  let storeMsg = $state('');
  async function refresh() {
    api.storage().then((s) => (storage = s)).catch(() => {});
    refreshStatus();
    try {
      roots = await api.roots();
    } catch (e) {
      msg = String(e);
    }
  }
  onMount(() => {
    // The list above changes the height: go to the section asked for once it is there.
    refresh().then(() => setTimeout(() => location.hash && document.getElementById(location.hash.slice(1))?.scrollIntoView(), 50));
    const t = setInterval(() => {
      // A small library copies faster than one poll, so watch the storage card directly after a move.
      if (storeMsg && !storage?.next_dir) api.storage().then((s) => (storage = s)).catch(() => {});
    }, 1500);
    return () => clearInterval(t);
  });

  async function add() {
    msg = '';
    try {
      const r = (await api.addRoot(path.trim())) as { id: number; scanning?: boolean };
      path = '';
      if (r.scanning === false) msg = '已添加。现在有任务在运行，结束后点这个文件夹的「扫描」。';
      await refresh();
    } catch (e) {
      msg = String(e);
    }
  }
  async function remove(r: Root) {
    if (!confirm(`从素材库中移除「${r.path}」？\n\n只会删除软件里的索引记录，硬盘上的文件不受影响。`)) return;
    await api.removeRoot(r.id).catch((e) => toast(String(e), 'error'));
    await refresh();
  }
  async function scan(root?: number) {
    msg = '';
    const r = await api.scan(root).catch((e) => ((msg = String(e)), null));
    if (r && !r.started) msg = '已经在扫描或执行其他任务，请等它结束';
    refreshStatus();
  }
  async function stop() {
    await api.cancel().catch((e) => toast(String(e), 'error'));
    refreshStatus();
  }
  async function moveStorage() {
    storeMsg = '';
    const p = storePath.trim();
    if (!confirm(`把数据库和缩略图复制到「${p}」？\n\n复制在后台进行，完成后重启栖光才会改用新位置；原位置的数据会保留，确认没问题后可以自己删除。`)) return;
    try {
      await api.moveStorage(p);
      storeMsg = '正在复制，进度显示在上方的扫描进度里。';
      refreshStatus();
    } catch (e) {
      storeMsg = String(e);
    }
  }
  // Refresh the storage card when a background task (e.g. the copy) finishes.
  let wasRunning = false;
  $effect(() => {
    const r = !!status?.progress.running;
    if (wasRunning && !r) api.storage().then((s) => (storage = s)).catch(() => {});
    wasRunning = r;
  });

  // Eagle import: preview first, then apply.
  let eaglePath = $state('');
  let eagle = $state<EagleReport | null>(null);
  let eagleBusy = $state(false);
  async function eagleRun(dry: boolean) {
    eagleBusy = true;
    try {
      eagle = await api.importEagle(eaglePath.trim(), dry);
      if (!dry) {
        toast('已从 Eagle 导入');
        live.tick++;
      }
    } catch (e) {
      toast(String(e), 'error');
    }
    eagleBusy = false;
  }

  const running = $derived(!!status?.progress.running);
  const pct = $derived(status && status.progress.total ? Math.min(100, (status.progress.done / status.progress.total) * 100) : null);
  const fmtTime = (s: string | null) => (s ? new Date(s).toLocaleString('zh-CN', { dateStyle: 'medium', timeStyle: 'short' }) : '从未');
  const themes = [
    { v: 'system', label: '跟随系统' },
    { v: 'dark', label: '深色' },
    { v: 'light', label: '浅色' }
  ] as const;
  const onLocalhost = typeof location !== 'undefined' && /^(localhost|127\.)/.test(location.hostname);
</script>

<div class="page-pad">
  <h1 class="page-title">素材与设置</h1>
  <p class="muted lead">添加硬盘上的文件夹，软件会就地建立索引。原文件不会被复制、移动或修改；数据库和缩略图存放在单独的库目录里。</p>

  <section class="card">
    <h2>素材文件夹</h2>
    <div class="add">
      <input type="text" bind:value={path} placeholder="例如 E:\手机备份 或 F:\" onkeydown={(e) => e.key === 'Enter' && path.trim() && add()} />
      <button class="primary" onclick={add} disabled={!path.trim()}><Plus size={16} />添加</button>
    </div>
    {#if msg}<p class="bad">{msg}</p>{/if}
    <div class="roots">
      {#each roots as r (r.id)}
        <div class="root">
          <span class="ic" class:on={r.online}><HardDrive size={18} /></span>
          <div class="rmain">
            <div class="mono rpath">{r.path}</div>
            <div class="muted small tnum">
              {r.volume_label ?? ''} · {r.online ? '在线' : '离线'} · {r.files.toLocaleString()} 个文件 · 上次扫描 {fmtTime(r.last_scan_at)}
            </div>
          </div>
          <button class="icon" onclick={() => scan(r.id)} disabled={running || !r.online} title="只扫描这个文件夹（只读取新增或变化的文件）"><RefreshCw size={16} /></button>
          <button class="icon" onclick={() => remove(r)} title="移除"><Trash size={16} /></button>
        </div>
      {:else}
        <p class="muted">还没有添加文件夹。</p>
      {/each}
    </div>
    <div class="scan">
      {#if running}
        <button onclick={stop}><Square size={14} />停止</button>
        <div class="prog">
          <div class="st"><LoaderCircle size={14} class="spin" />{status ? stageName(status.progress) : ''}{#if pct !== null}<span class="muted tnum"> {status?.progress.done.toLocaleString()} / {status?.progress.total.toLocaleString()}</span>{/if}</div>
          {#if pct !== null}<div class="bar"><span style:width="{pct}%"></span></div>{/if}
        </div>
      {:else}
        <button class="primary" onclick={() => scan()} disabled={!roots.length}><RefreshCw size={15} />扫描全部</button>
        <span class="muted small">重新扫描只读取新增或改动过的文件。</span>
      {/if}
    </div>
    {#if status}
      {#if status.progress.last_error}<p class="bad">{status.progress.last_error}</p>{/if}
      {#if status.progress.log.length}
        <details>
          <summary class="muted small">扫描日志</summary>
          <pre class="log">{status.progress.log.join('\n')}</pre>
        </details>
      {/if}
    {/if}
  </section>

  <section class="card" id="smart">
    <h2><ScanSearch size={17} />智能识别</h2>
    <SmartSettings />
  </section>

  {#if storage}
    <section class="card">
      <h2><Database size={17} />数据存储位置</h2>
      <p class="muted small">数据库和缓存（缩略图、预览图、转码后的视频、地图）都放在这里，不含你的照片本身。照片多时缓存会占不少空间，可以迁到其他硬盘，最好是 SSD。</p>
      <div class="mono rpath store">{storage.dir}</div>
      <div class="stats tnum">
        <div><b>{fmtBytes(storage.db_bytes)}</b><span>数据库</span></div>
        <div><b>{fmtBytes(storage.cache_bytes)}</b><span>缓存 {storage.cache_files.toLocaleString()} 个文件</span></div>
        {#if storage.free_bytes !== null}<div><b>{fmtBytes(storage.free_bytes)}</b><span>这块盘剩余</span></div>{/if}
      </div>
      {#if storage.next_dir}
        <p class="warn small">已迁移到 <span class="mono">{storage.next_dir}</span>，重启栖光后生效。</p>
      {/if}
      <div class="add">
        <input type="text" bind:value={storePath} placeholder="新位置（空文件夹），例如 D:\Alight" />
        <button onclick={moveStorage} disabled={running || !storePath.trim()}>迁移到这里</button>
      </div>
      {#if storeMsg && !storage.next_dir}<p class="muted small">{storeMsg}</p>{/if}
    </section>
  {/if}

  <section class="card" id="cache">
    <h2><Archive size={17} />缓存</h2>
    <CacheSettings onchanged={() => api.storage().then((s) => (storage = s)).catch(() => {})} />
  </section>

  <section class="card" id="media">
    <h2><Clapperboard size={17} />解码工具与视频</h2>
    <MediaSettings />
  </section>

  <section class="card" id="map">
    <h2><MapIcon size={17} />地图</h2>
    <MapSettings />
  </section>

  <section class="card">
    <h2>从 Eagle 导入</h2>
    <p class="muted small">读取 Eagle 素材库里的标签、文件夹（变成相册）、备注和评分，按文件内容对应到这里已索引的照片。只读 Eagle，不会改它。先预览，确认后再写入。</p>
    <div class="add">
      <input type="text" bind:value={eaglePath} placeholder="Eagle 的 .library 文件夹，例如 D:\Eagle\我的素材.library" />
      <button onclick={() => eagleRun(true)} disabled={eagleBusy || !eaglePath.trim()}>{eagleBusy ? '正在读取…' : '预览'}</button>
    </div>
    {#if eagle}
      <div class="report">
        <div class="stats tnum">
          <div><b>{eagle.items.toLocaleString()}</b><span>Eagle 条目</span></div>
          <div><b>{eagle.matched.toLocaleString()}</b><span>对应上</span></div>
          <div><b>{eagle.unmatched.toLocaleString()}</b><span>没对应上</span></div>
          <div><b>{eagle.tags_applied.toLocaleString()}</b><span>标签</span></div>
          <div><b>{eagle.albums_applied.toLocaleString()}</b><span>相册</span></div>
          <div><b>{eagle.notes_applied.toLocaleString()}</b><span>备注</span></div>
          <div><b>{eagle.ratings_applied.toLocaleString()}</b><span>评分</span></div>
        </div>
        {#if eagle.unmatched_examples.length}
          <details><summary class="muted small">没对应上的例子</summary><ul class="mono small">{#each eagle.unmatched_examples as x}<li>{x}</li>{/each}</ul></details>
        {/if}
        {#if eagle.dry_run}
          <button class="primary" onclick={() => eagleRun(false)} disabled={eagleBusy || !eagle.matched}>确认导入</button>
        {:else}
          <p class="good small">已导入。</p>
        {/if}
      </div>
    {/if}
  </section>

  <section class="card">
    <h2>外观</h2>
    <div class="seg">
      {#each themes as t}<button class:on={ui.theme === t.v} onclick={() => setTheme(t.v)}>{t.label}</button>{/each}
    </div>
  </section>

  <section class="card">
    <h2><Smartphone size={17} />在手机或平板上使用</h2>
    {#if onLocalhost}
      <p class="muted small">
        手机和电脑在同一个局域网时，用 <code>alight-server.exe --listen 0.0.0.0:7878</code> 启动（Windows 防火墙会询问是否允许），
        然后在手机浏览器打开 <code>http://电脑的局域网 IP:7878</code>。只在可信的家庭网络里这样做。
      </p>
    {:else}
      <p class="muted small">当前通过 <code>{location.host}</code> 访问。</p>
    {/if}
    <p class="muted small">在手机浏览器的菜单里选「添加到主屏幕」，栖光会像应用一样全屏打开。</p>
  </section>

  {#if status}
    <section class="card">
      <h2>状态</h2>
      <div class="stats tnum">
        <div><b>{status.counts.assets?.toLocaleString()}</b><span>照片和视频</span></div>
        <div><b>{status.counts.files?.toLocaleString()}</b><span>文件</span></div>
        <div><b>{status.counts.with_gps?.toLocaleString()}</b><span>有位置</span></div>
        <div><b>{status.counts.duplicate_groups?.toLocaleString()}</b><span>重复组</span></div>
        <div><b>{status.counts.missing_files?.toLocaleString()}</b><span>已消失</span></div>
        <div><b>{status.counts.thumbs_failed?.toLocaleString()}</b><span>缩略图失败</span></div>
      </div>
    </section>
  {/if}
</div>

<style>
  .lead { max-width: 720px; line-height: 1.7; }
  section { padding: 18px 20px; margin-top: 16px; max-width: 900px; scroll-margin-top: 16px; }
  h2 { font-size: 15px; margin: 0 0 12px; display: flex; align-items: center; gap: 8px; }
  .add { display: flex; gap: 8px; margin: 8px 0 12px; }
  .add input { flex: 1; }
  .roots { display: flex; flex-direction: column; gap: 2px; }
  .root { display: flex; align-items: center; gap: 12px; padding: 10px 4px; border-top: 1px solid var(--line); }
  .ic { width: 36px; height: 36px; border-radius: 10px; display: grid; place-items: center; background: var(--panel-2); color: var(--bad); flex: none; }
  .ic.on { color: var(--good); }
  .rmain { flex: 1; min-width: 0; }
  .rpath { font-size: 13px; word-break: break-all; color: var(--text); }
  .store { margin: 4px 0 12px; }
  .scan { display: flex; gap: 14px; align-items: center; margin-top: 14px; }
  .prog { flex: 1; min-width: 0; }
  .st { display: flex; gap: 6px; align-items: center; font-size: 13px; }
  .bar { height: 5px; border-radius: 5px; background: var(--panel-3); margin-top: 6px; overflow: hidden; }
  .bar span { display: block; height: 100%; background: var(--accent); transition: width .4s; }
  .log { background: var(--bg-2); padding: 10px 12px; border-radius: 8px; font-size: 12px; white-space: pre-wrap; max-height: 280px; overflow: auto; }
  details { margin-top: 10px; } summary { cursor: pointer; }
  .seg { display: inline-flex; background: var(--bg-2); border: 1px solid var(--line); border-radius: 10px; padding: 3px; gap: 2px; }
  .seg button { border: 0; background: transparent; padding: 6px 14px; border-radius: 7px; font-size: 13px; color: var(--muted); }
  .seg button.on { background: var(--panel-3); color: var(--text); }
  .stats { display: grid; grid-template-columns: repeat(auto-fill, minmax(110px, 1fr)); gap: 10px; margin-bottom: 12px; }
  .stats div { background: var(--bg-2); border-radius: 10px; padding: 10px 12px; display: flex; flex-direction: column; }
  .stats b { font-size: 18px; }
  .stats span { font-size: 12px; color: var(--muted); }
  .report { margin-top: 6px; }
  code { background: var(--panel-2); padding: 1px 6px; border-radius: 4px; font-size: 12px; }
</style>

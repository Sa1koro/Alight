<script lang="ts">
  import { api, viewUrl, fileUrl, fmtBytes, fmtDuration, dateSourceLabel, kindLabel, type AssetDetail, type FileInfo } from './api';
  import { viewer, closeViewer, step } from './viewer-state.svelte';

  let detail = $state<AssetDetail | null>(null);
  let error = $state('');
  let playLive = $state(false);
  let showRaw = $state<number | null>(null);

  $effect(() => {
    const id = viewer.id;
    if (id === null) return;
    detail = null;
    error = '';
    playLive = false;
    showRaw = null;
    api.asset(id).then((d) => { if (viewer.id === id) detail = d; }).catch((e) => (error = String(e)));
  });

  const a = $derived(detail?.asset);
  const files = $derived(detail?.files ?? []);
  const primary = $derived(files.find((f) => f.role === 'primary') ?? files[0]);
  const liveVideo = $derived(files.find((f) => f.role === 'live_video'));
  const proxy = $derived(files.find((f) => f.role === 'proxy'));
  const isMotion = $derived(!!primary && ['video', 'insta_video', 'insta_proxy'].includes(primary.media_class));

  function onkey(e: KeyboardEvent) {
    if (e.key === 'Escape') closeViewer();
    else if (e.key === 'ArrowLeft') step(-1);
    else if (e.key === 'ArrowRight') step(1);
  }

  function groups(meta: Record<string, unknown> | null) {
    const out: Record<string, [string, string][]> = {};
    if (!meta) return out;
    for (const [k, v] of Object.entries(meta)) {
      if (k === 'SourceFile') continue;
      const [g, tag] = k.includes(':') ? k.split(':', 2) : ['Other', k];
      (out[g] ??= []).push([tag, typeof v === 'object' ? JSON.stringify(v) : String(v)]);
    }
    return out;
  }
  function fmtLocal(s: string | null, off: number | null) {
    if (!s) return '未知';
    const t = s.replace('T', ' ');
    if (off === null || off === undefined) return t;
    const sign = off >= 0 ? '+' : '-';
    const m = Math.abs(off);
    return `${t} (UTC${sign}${String(Math.floor(m / 60)).padStart(2, '0')}:${String(m % 60).padStart(2, '0')})`;
  }
  function roleLabel(f: FileInfo) {
    return ({ primary: '主文件', raw: 'RAW', live_video: '动态视频', proxy: '预览代理', sidecar: '旁车文件', member: '同组文件' } as Record<string, string>)[f.role ?? ''] ?? f.role ?? '';
  }
</script>

<svelte:window onkeydown={onkey} />

<div class="overlay">
  <div class="stage">
    <button class="close" onclick={closeViewer} title="关闭 (Esc)">✕</button>
    <button class="nav prev" onclick={() => step(-1)} title="上一张 (←)">‹</button>
    <button class="nav next" onclick={() => step(1)} title="下一张 (→)">›</button>
    {#if error}
      <p class="muted">{error}</p>
    {:else if a && primary}
      {#if !primary.online}
        <div class="offline">
          <p>这个文件所在的硬盘{primary.volume_label ? `「${primary.volume_label}」` : ''}没有连接。</p>
          <img src={'/api/assets/' + a.id + '/thumb'} alt="" />
        </div>
      {:else if isMotion}
        {#key a.id}
          <!-- svelte-ignore a11y_media_has_caption -->
          <video src={fileUrl(proxy?.id ?? primary.id)} controls autoplay playsinline></video>
        {/key}
      {:else if liveVideo && playLive}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video src={fileUrl(liveVideo.id)} autoplay playsinline onended={() => (playLive = false)}></video>
      {:else}
        {#key a.id}<img src={viewUrl(a.id)} alt={primary.name} />{/key}
      {/if}
      {#if liveVideo && primary.online}
        <button class="live" onmouseenter={() => (playLive = true)} onclick={() => (playLive = !playLive)}>LIVE</button>
      {/if}
    {/if}
  </div>

  <aside class="info">
    {#if a}
      <h3>{kindLabel[a.kind] ?? a.kind}</h3>
      <dl>
        <dt>拍摄时间</dt><dd>{fmtLocal(a.taken_at_local, a.tz_offset_min)}</dd>
        <dt>时间来源</dt><dd class:warn={a.date_confidence === 0}>{dateSourceLabel[a.date_source] ?? a.date_source ?? '无'}</dd>
        {#if a.width}<dt>尺寸</dt><dd>{a.width} × {a.height}</dd>{/if}
        {#if a.duration_ms}<dt>时长</dt><dd>{fmtDuration(a.duration_ms)}</dd>{/if}
        {#if a.make || a.model}<dt>相机</dt><dd>{[a.make, a.model].filter(Boolean).join(' ')}</dd>{/if}
        {#if a.lens}<dt>镜头</dt><dd>{a.lens}</dd>{/if}
        {#if a.latitude !== null}
          <dt>位置</dt>
          <dd>
            <a target="_blank" rel="noreferrer" href={`https://www.openstreetmap.org/?mlat=${a.latitude}&mlon=${a.longitude}#map=15/${a.latitude}/${a.longitude}`}>
              {a.latitude.toFixed(5)}, {a.longitude.toFixed(5)}
            </a>
          </dd>
        {/if}
      </dl>

      <h4>文件</h4>
      {#each files as f (f.id)}
        <div class="file">
          <div><span class="role">{roleLabel(f)}</span> {f.name} <span class="muted">{fmtBytes(f.size)}</span></div>
          <div class="mono path" title={f.path}>{f.path}</div>
          {#if !f.online}<div class="warn">硬盘未连接</div>{/if}
          {#if f.state !== 'present'}<div class="warn">文件已不在原位置</div>{/if}
          {#if f.metadata}
            <button class="link" onclick={() => (showRaw = showRaw === f.id ? null : f.id)}>
              {showRaw === f.id ? '收起' : '查看'}全部元数据（{Object.keys(f.metadata).length} 项）
            </button>
            {#if showRaw === f.id}
              {#each Object.entries(groups(f.metadata)) as [g, rows]}
                <details open={g === 'ExifIFD' || g === 'IFD0' || g === 'Composite'}>
                  <summary>{g} <span class="muted">{rows.length}</span></summary>
                  <table>
                    <tbody>
                      {#each rows as [k, v]}<tr><td>{k}</td><td>{v}</td></tr>{/each}
                    </tbody>
                  </table>
                </details>
              {/each}
            {/if}
          {/if}
        </div>
      {/each}
    {/if}
  </aside>
</div>

<style>
  .overlay { position: fixed; inset: 0; background: #000; display: flex; z-index: 100; }
  .stage { flex: 1; min-width: 0; position: relative; display: flex; align-items: center; justify-content: center; }
  .stage img, .stage video { max-width: 100%; max-height: 100vh; object-fit: contain; }
  .close { position: absolute; top: 12px; left: 12px; z-index: 2; }
  .nav { position: absolute; top: 50%; transform: translateY(-50%); font-size: 28px; background: rgba(0,0,0,.3); border: 0; z-index: 2; }
  .prev { left: 8px; } .next { right: 8px; }
  .live { position: absolute; top: 12px; left: 64px; font-size: 12px; }
  .offline { text-align: center; color: var(--muted); }
  .offline img { max-width: 480px; opacity: .6; }
  .info { width: 360px; flex: none; background: var(--panel); border-left: 1px solid var(--line); overflow: auto; padding: 16px; }
  h3 { margin: 0 0 12px; font-size: 16px; }
  h4 { margin: 20px 0 8px; font-size: 13px; color: var(--muted); }
  dl { display: grid; grid-template-columns: 72px 1fr; gap: 6px 8px; margin: 0; }
  dt { color: var(--muted); } dd { margin: 0; word-break: break-all; }
  dd a { color: var(--accent); }
  .warn { color: var(--warn); }
  .file { border-top: 1px solid var(--line); padding: 8px 0; }
  .role { font-size: 11px; background: var(--panel-2); border-radius: 3px; padding: 0 5px; }
  .path { color: var(--muted); word-break: break-all; }
  .link { background: none; border: 0; padding: 4px 0; color: var(--accent); }
  details { margin: 4px 0; } summary { cursor: pointer; }
  table { width: 100%; border-collapse: collapse; font-size: 12px; }
  td { border-bottom: 1px solid var(--line); padding: 2px 4px; vertical-align: top; word-break: break-all; }
  td:first-child { color: var(--muted); width: 45%; }
</style>

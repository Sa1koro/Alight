<script lang="ts">
  // Decoding tools (ExifTool, FFmpeg), how videos the browser cannot play are converted, and
  // the files that got no thumbnail.
  import { onMount } from 'svelte';
  import { media, type MediaSettings, type ToolsInfo } from './api';
  import { toast } from './ui.svelte';
  import { refreshStatus } from './server.svelte';
  import { openViewer } from './viewer-state.svelte';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import CircleCheck from '@lucide/svelte/icons/circle-check';
  import CircleAlert from '@lucide/svelte/icons/circle-alert';
  import RefreshCw from '@lucide/svelte/icons/refresh-cw';

  let tools = $state<ToolsInfo | null>(null);
  let cfg = $state<MediaSettings | null>(null);
  let error = $state('');
  let busy = $state<'detect' | 'save' | 'retry' | null>(null);
  let ffmpegPath = $state('');
  let exiftoolPath = $state('');

  async function load(refresh = false) {
    try {
      const [t, c] = await Promise.all([media.tools(refresh), media.settings()]);
      tools = t;
      cfg = c;
      ffmpegPath = c.ffmpeg_path;
      exiftoolPath = c.exiftool_path;
      error = '';
    } catch (e) {
      error = String(e);
    }
  }
  onMount(() => {
    load();
  });

  /** A different FFmpeg makes the server redo the thumbnails that depend on it: say so. */
  const remade = (before: string | null) => {
    const now = tools?.ffmpeg?.version ?? null;
    if (!now || now === before) return '';
    return `。${before ? 'FFmpeg 换了版本' : '找到了 FFmpeg'}，受影响的缩略图会在后台重新生成`;
  };
  async function detect() {
    busy = 'detect';
    const before = tools?.ffmpeg?.version ?? null;
    await load(true);
    busy = null;
    if (!error) toast((tools?.problems.length ? '检测完成，仍有问题需要处理' : '检测完成，解码工具都正常') + remade(before));
    // The check may have started a background pass and changed the picture addresses.
    refreshStatus();
  }
  /** Switches and choices are saved as soon as they change. */
  async function set(patch: Partial<MediaSettings>) {
    if (!cfg) return;
    const before = cfg;
    cfg = { ...cfg, ...patch };
    try {
      cfg = await media.save(patch);
      tools = await media.tools();
    } catch (e) {
      cfg = before;
      toast(String(e), 'error');
    }
  }
  const pathsDirty = $derived(!!cfg && (ffmpegPath.trim() !== cfg.ffmpeg_path || exiftoolPath.trim() !== cfg.exiftool_path));
  async function savePaths() {
    busy = 'save';
    const before = tools?.ffmpeg?.version ?? null;
    try {
      cfg = await media.save({ ffmpeg_path: ffmpegPath.trim(), exiftool_path: exiftoolPath.trim() });
      ffmpegPath = cfg.ffmpeg_path;
      exiftoolPath = cfg.exiftool_path;
      tools = await media.tools(true);
      toast('已保存并重新检测' + remade(before));
    } catch (e) {
      toast(String(e), 'error');
    }
    busy = null;
    refreshStatus();
  }
  async function retryThumbs() {
    busy = 'retry';
    try {
      const r = await media.retryThumbs();
      toast(r.reset ? `正在后台重新生成 ${r.reset.toLocaleString()} 个缩略图` : '没有需要重试的缩略图');
      tools = await media.tools();
    } catch (e) {
      toast(String(e), 'error');
    }
    busy = null;
    refreshStatus();
  }

  const encoderName: Record<string, string> = {
    h264_nvenc: 'NVIDIA 显卡（NVENC）',
    h264_qsv: 'Intel 核显（Quick Sync）',
    h264_amf: 'AMD 显卡（AMF）',
    libx264: 'CPU（x264）',
    libopenh264: 'CPU（OpenH264）'
  };
  const choices = [
    { v: 'auto', label: '自动', enc: '' },
    { v: 'nvenc', label: 'NVIDIA 显卡', enc: 'h264_nvenc' },
    { v: 'qsv', label: 'Intel 核显', enc: 'h264_qsv' },
    { v: 'amf', label: 'AMD 显卡', enc: 'h264_amf' },
    { v: 'software', label: '只用 CPU', enc: '' }
  ] as const;
  /** '' = usable, otherwise why a hardware encoder cannot be chosen. */
  function unavailable(enc: string): string {
    if (!enc) return '';
    const hw = tools?.ffmpeg?.hardware_encoders.find((h) => h.name === enc);
    if (!tools?.ffmpeg) return '没有找到 FFmpeg';
    if (!hw) return '这个 FFmpeg 里没有它';
    return hw.works ? '' : '在这台电脑上试过，用不了（没有对应的显卡或驱动）';
  }
  const heights = [
    { v: 720, label: '720p（省空间）' },
    { v: 1080, label: '1080p' },
    { v: 1440, label: '1440p' },
    { v: 2160, label: '4K' },
    { v: 0, label: '保持原始尺寸' }
  ];
  const failures = $derived(tools?.thumb_failures ?? []);
  const failTotal = $derived(failures.reduce((n, f) => n + f.count, 0));
</script>

{#if error}
  <p class="bad small">{error}</p>
{:else if !tools || !cfg}
  <p class="muted small"><LoaderCircle size={14} class="spin" /> 正在检测…</p>
{:else}
  <div class="md">
    <div class="tools">
      <div class="tool">
        {#if tools.exiftool}<CircleCheck size={17} class="ok" />{:else}<CircleAlert size={17} class="no" />{/if}
        <div>
          <b>ExifTool</b> <span class="muted small">{tools.exiftool ? (tools.exiftool.version ?? '') : '没有找到'}</span>
          <div class="muted small">读取拍摄时间、地点、相机和镜头</div>
          {#if tools.exiftool}<div class="mono path">{tools.exiftool.path}</div>{/if}
        </div>
      </div>
      <div class="tool">
        {#if tools.ffmpeg?.heif_tiles}<CircleCheck size={17} class="ok" />{:else}<CircleAlert size={17} class="no" />{/if}
        <div>
          <b>FFmpeg</b> <span class="muted small">{tools.ffmpeg ? tools.ffmpeg.version : '没有找到'}</span>
          <div class="muted small">生成 HEIC、AVIF 等图片和所有视频的缩略图，转码视频</div>
          {#if tools.ffmpeg}<div class="mono path">{tools.ffmpeg.path}</div>{/if}
        </div>
      </div>
      <button onclick={detect} disabled={busy !== null}>
        {#if busy === 'detect'}<LoaderCircle size={15} class="spin" />{:else}<RefreshCw size={15} />{/if}重新检测
      </button>
    </div>
    {#each tools.problems as p}
      <p class="problem"><CircleAlert size={16} /><span>{p}</span></p>
    {/each}
    <!-- One line: a line break between two Chinese sentences would show as a space. -->
    <p class="muted small">
      升级或换了 FFmpeg 之后，重启栖光或点“重新检测”，HEIC、AVIF 这类靠它解码的图片会自动在后台重新生成缩略图，之前失败的也会再试一次。想把全部缩略图重做一遍，到<a href="/settings#cache">缓存</a>里点“重新生成”。
    </p>

    <h3>浏览器播不了的视频</h3>
    <p class="muted small">
      浏览器能直接播放的视频（H.264、多数 HEVC 等）原样播放，不做任何处理。播不了的（部分相机格式、AVI、MKV 等）第一次打开时转成 H.264，边转边播；转好的文件存在缓存里，之后再看就能立刻播放和拖动进度。原文件不会被改动。
    </p>
    <div class="row">
      <span class="lbl">转码用</span>
      <div class="seg" role="radiogroup" aria-label="转码方式">
        {#each choices as c (c.v)}
          {@const why = unavailable(c.enc)}
          <button class:on={cfg.video_encoder === c.v} disabled={!!why && cfg.video_encoder !== c.v} title={why} onclick={() => set({ video_encoder: c.v })}>{c.label}</button>
        {/each}
      </div>
    </div>
    {#if tools.ffmpeg}
      <p class="muted small">
        {#if tools.ffmpeg.encoder_in_use}
          现在实际使用：<b class="txt">{encoderName[tools.ffmpeg.encoder_in_use] ?? tools.ffmpeg.encoder_in_use}</b>。
        {:else}
          <span class="bad">这个 FFmpeg 里没有可用的 H.264 编码器，无法转码。</span>
        {/if}
        “自动”会先试显卡，不行再用 CPU。显卡转码快得多，也不占 CPU。
      </p>
    {/if}
    <label class="row switch">
      <input type="checkbox" checked={cfg.hw_decode} onchange={(e) => set({ hw_decode: e.currentTarget.checked })} />
      <span>转码时用显卡解码源视频<span class="muted small">（遇到花屏或转码失败可以关掉）</span></span>
    </label>
    <label class="row">
      <span class="lbl">转码后的清晰度</span>
      <select value={cfg.max_height} onchange={(e) => set({ max_height: Number(e.currentTarget.value) })}>
        {#each heights as h}<option value={h.v}>{h.label}</option>{/each}
        {#if !heights.some((h) => h.v === cfg!.max_height)}<option value={cfg.max_height}>{cfg.max_height}p</option>{/if}
      </select>
    </label>

    <details>
      <summary class="muted small">手动指定程序位置</summary>
      <p class="muted small">留空表示自动寻找（程序旁边、PATH、常见安装位置）。可以填程序本身，也可以填它所在的文件夹。</p>
      <label class="row"><span class="lbl">FFmpeg</span><input type="text" bind:value={ffmpegPath} placeholder={'例如 D:\\Tools\\ffmpeg\\bin'} spellcheck="false" /></label>
      <label class="row"><span class="lbl">ExifTool</span><input type="text" bind:value={exiftoolPath} placeholder={'例如 D:\\Tools\\exiftool.exe'} spellcheck="false" /></label>
      <button onclick={savePaths} disabled={busy !== null || !pathsDirty}>保存并重新检测</button>
    </details>

    {#if failures.length}
      <h3>没能生成缩略图的文件 <span class="muted small tnum">{failTotal.toLocaleString()} 个</span></h3>
      <ul class="fails">
        {#each failures as f}
          <li>
            <span class="cnt tnum">{f.count.toLocaleString()}</span>
            <span class="why">{f.reason}</span>
            {#if f.example_asset !== null}<button class="link" onclick={() => openViewer(f.example_asset!, [f.example_asset!])}>看一个例子</button>{/if}
          </li>
        {/each}
      </ul>
      <div>
        <button onclick={retryThumbs} disabled={busy !== null}>
          {#if busy === 'retry'}<LoaderCircle size={15} class="spin" />{:else}<RefreshCw size={15} />{/if}重新生成这些缩略图
        </button>
        <span class="muted small">装好或升级 FFmpeg 之后点这里，不需要重新扫描。</span>
      </div>
    {/if}
  </div>
{/if}

<style>
  .md { display: flex; flex-direction: column; gap: 10px; }
  p { margin: 0; line-height: 1.65; }
  p a { color: var(--accent); }
  p a:hover { text-decoration: underline; }
  h3 { font-size: 13px; font-weight: 600; margin: 12px 0 0; }
  .tools { display: flex; gap: 14px; align-items: flex-start; flex-wrap: wrap; }
  .tool { display: flex; gap: 10px; flex: 1 1 260px; min-width: 0; line-height: 1.5; }
  .tool :global(svg) { flex: none; margin-top: 3px; }
  .tool :global(.ok) { color: var(--good); }
  .tool :global(.no) { color: var(--warn); }
  .path { color: var(--faint); word-break: break-all; }
  .problem { display: flex; gap: 8px; align-items: flex-start; padding: 9px 12px; border-radius: 10px; font-size: 13px;
    background: color-mix(in srgb, var(--warn) 12%, transparent); border: 1px solid color-mix(in srgb, var(--warn) 35%, transparent); }
  .problem :global(svg) { color: var(--warn); flex: none; margin-top: 2px; }
  .problem span { overflow-wrap: anywhere; }
  .row { display: flex; align-items: center; gap: 12px; flex-wrap: wrap; }
  .lbl { flex: none; min-width: 7em; font-size: 13px; color: var(--muted); }
  .row input[type='text'] { flex: 1; min-width: 200px; font-family: 'Cascadia Mono', Consolas, ui-monospace, monospace; font-size: 12.5px; }
  .switch { cursor: pointer; font-size: 14px; flex-wrap: nowrap; align-items: flex-start; line-height: 1.5; }
  .switch span { min-width: 0; }
  .switch input { width: 18px; height: 18px; accent-color: var(--accent); flex: none; margin: 2px 0 0; }
  .seg { display: inline-flex; background: var(--bg-2); border: 1px solid var(--line); border-radius: 10px; padding: 3px; gap: 2px; flex-wrap: wrap; }
  .seg button { border: 0; background: transparent; padding: 6px 13px; border-radius: 7px; font-size: 13px; color: var(--muted); }
  .seg button.on { background: var(--panel-3); color: var(--text); }
  .seg button:disabled { opacity: .4; }
  .txt { color: var(--text); }
  details { display: flex; flex-direction: column; }
  details[open] { display: flex; gap: 8px; }
  details > :global(*) { margin-top: 8px; }
  summary { cursor: pointer; margin-top: 0 !important; }
  .fails { list-style: none; padding: 0; margin: 0; border-top: 1px solid var(--line); }
  .fails li { display: flex; gap: 12px; align-items: baseline; padding: 8px 0; border-bottom: 1px solid var(--line); font-size: 13px; }
  .cnt { flex: none; min-width: 3.5em; text-align: right; font-weight: 600; }
  .why { flex: 1; min-width: 0; overflow-wrap: anywhere; }
  .fails .link { flex: none; white-space: nowrap; }
</style>

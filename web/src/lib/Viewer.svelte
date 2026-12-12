<script lang="ts">
  // Full-screen viewer. Touch: swipe left/right to browse, swipe down to close, swipe up for info,
  // pinch or double-tap to zoom, tap to hide the controls. Mouse/keyboard: arrows, wheel zoom at the
  // cursor, drag to pan, double-click, I / S / 0-5 / F / Esc.
  import { goto } from '$app/navigation';
  import { api, org, viewUrl, thumbUrl, fileUrl, fmtBytes, fmtDuration, dateSourceLabel, kindLabel, type AssetDetail, type FileInfo } from './api';
  import { viewer, closeViewer, step, neighbour } from './viewer-state.svelte';
  import { live } from './live.svelte';
  import { ui, save, copyText, toast } from './ui.svelte';
  import TagSheet from './TagSheet.svelte';
  import AlbumSheet from './AlbumSheet.svelte';
  import Sheet from './Sheet.svelte';
  import X from '@lucide/svelte/icons/x';
  import ArrowLeft from '@lucide/svelte/icons/arrow-left';
  import ChevronLeft from '@lucide/svelte/icons/chevron-left';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import Heart from '@lucide/svelte/icons/heart';
  import Info from '@lucide/svelte/icons/info';
  import Star from '@lucide/svelte/icons/star';
  import Tag from '@lucide/svelte/icons/tag';
  import Ellipsis from '@lucide/svelte/icons/ellipsis';
  import Download from '@lucide/svelte/icons/download';
  import Copy from '@lucide/svelte/icons/copy';
  import FolderOpen from '@lucide/svelte/icons/folder-open';
  import MapPin from '@lucide/svelte/icons/map-pin';
  import Camera from '@lucide/svelte/icons/camera';
  import Calendar from '@lucide/svelte/icons/calendar';
  import FileIcon from '@lucide/svelte/icons/file';
  import BookImage from '@lucide/svelte/icons/book-image';
  import Maximize from '@lucide/svelte/icons/maximize';
  import Plus from '@lucide/svelte/icons/plus';
  import HardDriveDownload from '@lucide/svelte/icons/hard-drive-download';

  let detail = $state<AssetDetail | null>(null);
  let error = $state('');
  let playLive = $state(false);
  let showRaw = $state<number | null>(null);
  let infoOpen = $state(!ui.compact && (localStorage.getItem('alight.viewerInfo') ?? 'true') === 'true');
  let chromeOn = $state(true);
  let sheet = $state<'tags' | 'album' | 'more' | null>(null);
  let notes = $state('');
  let fullOk = $state(false);

  const id = $derived(viewer.id!);
  const prevId = $derived(viewer.id !== null ? neighbour(-1) : null);
  const nextId = $derived(viewer.id !== null ? neighbour(1) : null);

  $effect(() => {
    const cur = viewer.id;
    if (cur === null) return;
    detail = null;
    error = '';
    playLive = false;
    showRaw = null;
    fullOk = false;
    resetZoom(false);
    api
      .asset(cur)
      .then((d) => {
        if (viewer.id === cur) {
          detail = d;
          notes = (d.asset.notes as string) ?? '';
        }
      })
      .catch((e) => (error = String(e)));
    // Warm the cache for the neighbours.
    for (const n of [neighbour(1), neighbour(-1)]) if (n !== null) new Image().src = viewUrl(n);
  });

  const a = $derived(detail?.asset);
  const files = $derived(detail?.files ?? []);
  const primary = $derived(files.find((f) => f.role === 'primary') ?? files[0]);
  const liveVideo = $derived(files.find((f) => f.role === 'live_video'));
  const proxy = $derived(files.find((f) => f.role === 'proxy'));
  const isMotion = $derived(!!primary && ['video', 'insta_video', 'insta_proxy'].includes(primary.media_class));

  function close() {
    if (viewer.dirty) live.tick++;
    closeViewer();
  }
  function go(d: number) {
    if (zoom.s > 1.01) resetZoom(false);
    step(d);
  }

  // ---- organising ----
  async function setFavorite(on: boolean) {
    if (!a) return;
    a.favorite = on;
    viewer.dirty = true;
    try {
      await org.update([a.id], { favorite: on });
    } catch (e) {
      a.favorite = !on;
      toast(String(e), 'error');
    }
  }
  async function setRating(r: number) {
    if (!a) return;
    const old = a.rating;
    a.rating = r === old ? 0 : r;
    viewer.dirty = true;
    try {
      await org.update([a.id], { rating: a.rating });
    } catch (e) {
      a.rating = old;
      toast(String(e), 'error');
    }
  }
  async function saveNotes() {
    if (!a || notes === (a.notes ?? '')) return;
    try {
      await org.update([a.id], { notes });
      a.notes = notes;
      toast('备注已保存');
    } catch (e) {
      toast(String(e), 'error');
    }
  }
  async function reloadDetail() {
    viewer.dirty = true;
    const cur = viewer.id;
    if (cur === null) return;
    const d = await api.asset(cur).catch(() => null);
    if (d && viewer.id === cur) detail = d;
  }
  function showFolder(f: FileInfo) {
    if (f.volume_id === undefined || f.rel_path === undefined) return;
    const dir = f.rel_path.includes('/') ? f.rel_path.slice(0, f.rel_path.lastIndexOf('/')) : '';
    const target = `/folders?vol=${f.volume_id}&dir=${encodeURIComponent(dir)}&focus=${id}`;
    close();
    setTimeout(() => goto(target), 30);
  }
  function showMap() {
    if (!a || a.latitude === null) return;
    const target = `/map?lat=${a.latitude}&lon=${a.longitude}&focus=${a.id}`;
    close();
    setTimeout(() => goto(target), 30);
  }
  function download(f: FileInfo) {
    const el = document.createElement('a');
    el.href = fileUrl(f.id);
    el.download = f.name;
    el.click();
  }

  // ---- zoom / pan ----
  let zoom = $state({ s: 1, x: 0, y: 0 });
  let animate = $state(true);
  let stage = $state<HTMLDivElement>();
  let stageW = $state(1);
  let stageH = $state(1);
  let imgEl = $state<HTMLImageElement>();
  function resetZoom(anim = true) {
    animate = anim;
    zoom = { s: 1, x: 0, y: 0 };
  }
  // Fitted size of the current image at scale 1.
  function fitted() {
    const nw = imgEl?.naturalWidth || a?.width || stageW;
    const nh = imgEl?.naturalHeight || a?.height || stageH;
    const k = Math.min(stageW / nw, stageH / nh);
    return { w: nw * k, h: nh * k };
  }
  function clamp(z: { s: number; x: number; y: number }) {
    const f = fitted();
    const mx = Math.max(0, (f.w * z.s - stageW) / 2);
    const my = Math.max(0, (f.h * z.s - stageH) / 2);
    return { s: z.s, x: Math.min(mx, Math.max(-mx, z.x)), y: Math.min(my, Math.max(-my, z.y)) };
  }
  /** Zoom to scale s keeping the stage point (px, py) (relative to centre) fixed. */
  function zoomAt(s: number, px: number, py: number, anim = false) {
    s = Math.min(8, Math.max(1, s));
    const k = s / zoom.s;
    animate = anim;
    zoom = clamp({ s, x: px - (px - zoom.x) * k, y: py - (py - zoom.y) * k });
  }
  function rel(cx: number, cy: number) {
    const r = stage!.getBoundingClientRect();
    return { x: cx - r.left - r.width / 2, y: cy - r.top - r.height / 2 };
  }
  function onwheel(e: WheelEvent) {
    if (isMotion) return;
    e.preventDefault();
    const p = rel(e.clientX, e.clientY);
    zoomAt(zoom.s * Math.exp(-e.deltaY * (e.ctrlKey ? 0.01 : 0.0025)), p.x, p.y);
  }
  function toggleZoom(cx: number, cy: number) {
    const p = rel(cx, cy);
    if (zoom.s > 1.01) resetZoom();
    else zoomAt(2.5, p.x * 1, p.y * 1, true);
  }

  // ---- gestures ----
  const pts = new Map<number, { x: number; y: number }>();
  let g: {
    mode: 'none' | 'swipe' | 'dismiss' | 'info' | 'pan' | 'pinch';
    x0: number; y0: number; t0: number;
    z0: { s: number; x: number; y: number };
    d0: number; m0: { x: number; y: number };
    moved: boolean;
  } | null = null;
  let dragX = $state(0);
  let dragY = $state(0);
  let lastTap = { t: 0, x: 0, y: 0 };
  let tapTimer: ReturnType<typeof setTimeout>;

  function down(e: PointerEvent) {
    if ((e.target as HTMLElement).closest('button, video, a, input, textarea')) return;
    stage!.setPointerCapture(e.pointerId);
    pts.set(e.pointerId, { x: e.clientX, y: e.clientY });
    animate = false;
    if (pts.size === 2) {
      const [p1, p2] = [...pts.values()];
      const m = rel((p1.x + p2.x) / 2, (p1.y + p2.y) / 2);
      dragX = 0;
      dragY = 0;
      g = { mode: 'pinch', x0: 0, y0: 0, t0: Date.now(), z0: { ...zoom }, d0: Math.hypot(p1.x - p2.x, p1.y - p2.y), m0: m, moved: true };
      return;
    }
    g = { mode: 'none', x0: e.clientX, y0: e.clientY, t0: Date.now(), z0: { ...zoom }, d0: 0, m0: { x: 0, y: 0 }, moved: false };
  }
  function move(e: PointerEvent) {
    if (!pts.has(e.pointerId) || !g) return;
    pts.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (g.mode === 'pinch' && pts.size >= 2) {
      const [p1, p2] = [...pts.values()];
      const d = Math.hypot(p1.x - p2.x, p1.y - p2.y);
      const m = rel((p1.x + p2.x) / 2, (p1.y + p2.y) / 2);
      const s = Math.min(8, Math.max(0.6, g.z0.s * (d / g.d0)));
      const k = s / g.z0.s;
      zoom = { s, x: m.x - (g.m0.x - g.z0.x) * k, y: m.y - (g.m0.y - g.z0.y) * k };
      return;
    }
    const dx = e.clientX - g.x0;
    const dy = e.clientY - g.y0;
    if (!g.moved && Math.hypot(dx, dy) < 8) return;
    if (!g.moved) {
      g.moved = true;
      if (zoom.s > 1.01) g.mode = 'pan';
      else if (e.pointerType === 'mouse') g.mode = Math.abs(dx) > Math.abs(dy) ? 'swipe' : 'none';
      else if (Math.abs(dx) > Math.abs(dy)) g.mode = 'swipe';
      else g.mode = dy > 0 ? 'dismiss' : 'info';
    }
    if (g.mode === 'pan') zoom = clamp({ s: zoom.s, x: g.z0.x + dx, y: g.z0.y + dy });
    else if (g.mode === 'swipe') {
      // Rubber-band at the ends of the list.
      const edge = (dx > 0 && prevId === null) || (dx < 0 && nextId === null);
      dragX = edge ? dx / 3 : dx;
    } else if (g.mode === 'dismiss') dragY = Math.max(0, dy);
    else if (g.mode === 'info') dragY = Math.min(0, dy);
  }
  function up(e: PointerEvent) {
    if (!pts.has(e.pointerId)) return;
    pts.delete(e.pointerId);
    if (!g) return;
    const cur = g;
    if (cur.mode === 'pinch') {
      if (pts.size === 0) {
        g = null;
        animate = true;
        if (zoom.s < 1.05) resetZoom();
        else zoom = clamp(zoom);
      } else {
        // One finger left: continue as a pan from here.
        const [p] = [...pts.values()];
        g = { mode: 'pan', x0: p.x, y0: p.y, t0: Date.now(), z0: { ...zoom }, d0: 0, m0: { x: 0, y: 0 }, moved: true };
      }
      return;
    }
    g = null;
    animate = true;
    const dt = Math.max(1, Date.now() - cur.t0);
    if (cur.mode === 'swipe') {
      const v = dragX / dt;
      const go_ = Math.abs(dragX) > stageW * 0.2 || Math.abs(v) > 0.5;
      if (go_ && dragX < 0 && nextId !== null) slide(1);
      else if (go_ && dragX > 0 && prevId !== null) slide(-1);
      else dragX = 0;
      return;
    }
    if (cur.mode === 'dismiss') {
      if (dragY > 110 || dragY / dt > 0.6) close();
      dragY = 0;
      return;
    }
    if (cur.mode === 'info') {
      if (dragY < -60) infoOpen = true;
      dragY = 0;
      return;
    }
    if (cur.mode === 'pan') return;
    // A tap: double-tap zooms; single tap toggles the controls (touch only).
    if (!cur.moved) {
      const now = Date.now();
      if (now - lastTap.t < 300 && Math.hypot(e.clientX - lastTap.x, e.clientY - lastTap.y) < 40) {
        clearTimeout(tapTimer);
        lastTap.t = 0;
        if (!isMotion) toggleZoom(e.clientX, e.clientY);
        return;
      }
      lastTap = { t: now, x: e.clientX, y: e.clientY };
      if (e.pointerType !== 'mouse') tapTimer = setTimeout(() => (chromeOn = !chromeOn), 280);
    }
  }
  // Animate the strip to the neighbour, then switch.
  let sliding = false;
  function slide(d: number) {
    if (sliding) return;
    sliding = true;
    animate = true;
    dragX = -d * (stageW + 24);
    setTimeout(() => {
      animate = false;
      step(d);
      dragX = 0;
      sliding = false;
    }, 220);
  }

  function onkey(e: KeyboardEvent) {
    const t = e.target as HTMLElement;
    if (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || sheet) return;
    if (e.key === 'Escape') {
      if (zoom.s > 1.01) resetZoom();
      else close();
    } else if (e.key === 'ArrowLeft') go(-1);
    else if (e.key === 'ArrowRight') go(1);
    else if (e.key === 'i' || e.key === 'I') toggleInfo();
    else if (e.key === 's' || e.key === 'S') a && setFavorite(!a.favorite);
    else if (/^[0-5]$/.test(e.key) && !e.ctrlKey) setRating(Number(e.key));
    else if (e.key === 'f' || e.key === 'F') document.fullscreenElement ? document.exitFullscreen() : document.documentElement.requestFullscreen?.();
    else if (e.key === '+' || e.key === '=') zoomAt(zoom.s * 1.4, 0, 0, true);
    else if (e.key === '-') zoomAt(zoom.s / 1.4, 0, 0, true);
    else if (e.key === 't' || e.key === 'T') sheet = 'tags';
    else return;
    e.preventDefault();
  }
  function toggleInfo() {
    infoOpen = !infoOpen;
    if (!ui.compact) localStorage.setItem('alight.viewerInfo', String(infoOpen));
  }

  // ---- formatting ----
  function fmtTaken(s: string | null) {
    if (!s) return '时间未知';
    const d = new Date(s.length > 10 ? s : s + 'T00:00:00');
    if (isNaN(+d)) return s.replace('T', ' ');
    return d.toLocaleDateString('zh-CN', { year: 'numeric', month: 'long', day: 'numeric', weekday: 'short' });
  }
  function fmtClock(s: string | null, off: number | null) {
    if (!s || s.length <= 10) return '';
    let t = s.slice(11, 16);
    if (off !== null && off !== undefined) {
      const sign = off >= 0 ? '+' : '-';
      const m = Math.abs(off);
      t += ` · UTC${sign}${Math.floor(m / 60)}${m % 60 ? ':' + String(m % 60).padStart(2, '0') : ''}`;
    }
    return t;
  }
  function exposure(a: Record<string, any>) {
    const out: string[] = [];
    if (a.f_number) out.push(`ƒ/${+a.f_number.toFixed(1)}`);
    if (a.exposure_s) out.push(a.exposure_s >= 1 ? `${+a.exposure_s.toFixed(1)}s` : `1/${Math.round(1 / a.exposure_s)}s`);
    if (a.focal_mm) out.push(`${+a.focal_mm.toFixed(1)}mm${a.focal_35mm && Math.round(a.focal_35mm) !== Math.round(a.focal_mm) ? `（等效 ${Math.round(a.focal_35mm)}mm）` : ''}`);
    if (a.iso) out.push(`ISO ${a.iso}`);
    return out.join(' · ');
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
  function roleLabel(f: FileInfo) {
    return ({ primary: '主文件', raw: 'RAW', live_video: '动态视频', proxy: '预览代理', sidecar: '旁车文件', member: '同组文件' } as Record<string, string>)[f.role ?? ''] ?? f.role ?? '';
  }
  const mp = $derived(a?.width && a?.height ? ((a.width * a.height) / 1e6).toFixed(1) : null);
  const stripStyle = $derived(`transform: translate3d(${dragX}px, ${Math.max(0, dragY)}px, 0) scale(${dragY > 0 ? 1 - Math.min(0.25, dragY / 1500) : 1})`);
  const bgOpacity = $derived(dragY > 0 ? Math.max(0.2, 1 - dragY / 400) : 1);
</script>

<svelte:window onkeydown={onkey} />

<div class="viewer" class:compact={ui.compact} class:chromeoff={!chromeOn} class:info={infoOpen && !ui.compact} role="dialog" aria-modal="true" aria-label="查看">
  <div class="bg" style:opacity={bgOpacity}></div>

  <div
    class="stage"
    bind:this={stage}
    bind:clientWidth={stageW}
    bind:clientHeight={stageH}
    onpointerdown={down}
    onpointermove={move}
    onpointerup={up}
    onpointercancel={up}
    {onwheel}
    ondblclick={(e) => !ui.touch && !isMotion && toggleZoom(e.clientX, e.clientY)}
    role="presentation"
  >
    <div class="strip" class:anim={animate} style={stripStyle}>
      {#if prevId !== null}
        <div class="slide" style:transform="translateX(calc(-100% - 24px))">
          <img class="full" src={viewUrl(prevId)} alt="" draggable="false" />
        </div>
      {/if}
      <div class="slide cur">
        {#key id}
          <div class="zoom" class:anim={animate} style:transform="translate3d({zoom.x}px, {zoom.y}px, 0) scale({zoom.s})">
            {#if error}
              <p class="muted">{error}</p>
            {:else if primary && !primary.online}
              <div class="offline">
                <img src={thumbUrl(id)} alt="" />
                <p><HardDriveDownload size={18} /> 文件所在的硬盘{primary.volume_label ? `「${primary.volume_label}」` : ''}没有连接，只能看缩略图。</p>
              </div>
            {:else if primary && isMotion}
              <!-- svelte-ignore a11y_media_has_caption -->
              <video src={fileUrl(proxy?.id ?? primary.id)} controls autoplay playsinline poster={thumbUrl(id)}></video>
            {:else if liveVideo && playLive}
              <!-- svelte-ignore a11y_media_has_caption -->
              <video class="full" src={fileUrl(liveVideo.id)} autoplay playsinline onended={() => (playLive = false)}></video>
            {:else}
              {#if !fullOk}<img class="ph" src={thumbUrl(id)} alt="" draggable="false" />{/if}
              <img class="full" class:ok={fullOk} bind:this={imgEl} src={viewUrl(id)} alt={primary?.name ?? ''} draggable="false"
                onload={() => (fullOk = true)} />
            {/if}
          </div>
        {/key}
      </div>
      {#if nextId !== null}
        <div class="slide" style:transform="translateX(calc(100% + 24px))">
          <img class="full" src={viewUrl(nextId)} alt="" draggable="false" />
        </div>
      {/if}
    </div>

    {#if !ui.compact}
      {#if prevId !== null}<button class="nav prev" onclick={() => go(-1)} title="上一张 (←)"><ChevronLeft size={28} /></button>{/if}
      {#if nextId !== null}<button class="nav next" onclick={() => go(1)} title="下一张 (→)"><ChevronRight size={28} /></button>{/if}
    {/if}
  </div>

  <header class="bar">
    <button class="icon" onclick={close} title="关闭 (Esc)" aria-label="关闭">{#if ui.compact}<ArrowLeft size={22} />{:else}<X size={22} />{/if}</button>
    <div class="when">
      {#if a}
        <b>{fmtTaken(a.taken_at_local)}</b>
        <span>{fmtClock(a.taken_at_local, a.tz_offset_min)}{#if viewer.count > 1}<span class="pos"> · {viewer.index + 1} / {viewer.count.toLocaleString()}</span>{/if}</span>
      {/if}
    </div>
    <span class="grow"></span>
    {#if liveVideo && primary?.online}
      <button class="livebtn" class:on={playLive}
        onpointerenter={(e) => e.pointerType === 'mouse' && (playLive = true)}
        onpointerdown={(e) => e.pointerType !== 'mouse' && (playLive = true)}
        onclick={(e) => e.detail && (playLive = !playLive)}>LIVE</button>
    {/if}
    {#if !ui.compact}
      {#if a}
        <button class="icon" class:fav={a.favorite} onclick={() => setFavorite(!a.favorite)} title="收藏 (S)"><Heart size={20} fill={a.favorite ? 'currentColor' : 'none'} /></button>
        <button class="icon" onclick={() => (sheet = 'tags')} title="标签 (T)"><Tag size={19} /></button>
      {/if}
      <button class="icon" class:on={infoOpen} onclick={toggleInfo} title="信息 (I)"><Info size={20} /></button>
      <button class="icon" onclick={() => document.documentElement.requestFullscreen?.()} title="全屏 (F)"><Maximize size={18} /></button>
    {/if}
    <button class="icon" onclick={() => (sheet = 'more')} title="更多"><Ellipsis size={20} /></button>
  </header>

  {#if ui.compact}
    <footer class="actions">
      {#if a}
        <button class:fav={a.favorite} onclick={() => setFavorite(!a.favorite)}><Heart size={22} fill={a.favorite ? 'currentColor' : 'none'} /><span>收藏</span></button>
      {/if}
      <button onclick={() => (sheet = 'tags')}><Tag size={22} /><span>标签</span></button>
      <button onclick={() => (sheet = 'album')}><BookImage size={22} /><span>相册</span></button>
      <button onclick={() => (infoOpen = true)}><Info size={22} /><span>信息</span></button>
    </footer>
  {/if}

  {#if infoOpen}
    {#if ui.compact}<div class="scrim" onclick={() => (infoOpen = false)} role="presentation"></div>{/if}
    <aside class="panel">
      {#if ui.compact}<div class="grab" onclick={() => (infoOpen = false)} role="presentation"><span></span></div>{/if}
      {#if !a}
        <p class="muted">正在读取…</p>
      {:else}
        <div class="rating" role="radiogroup" aria-label="评分">
          {#each [1, 2, 3, 4, 5] as r}
            <button class:on={a.rating >= r} onclick={() => setRating(r)} aria-label="{r} 星"><Star size={20} fill={a.rating >= r ? 'currentColor' : 'none'} /></button>
          {/each}
          <span class="grow"></span>
          <span class="kind">{kindLabel[a.kind] ?? a.kind}</span>
        </div>

        <textarea class="notes" placeholder="添加备注…" rows="2" bind:value={notes} onblur={saveNotes}></textarea>

        <div class="tags">
          {#each a.tags ?? [] as t (t.id)}<span class="chip on">#{t.name}</span>{/each}
          <button class="chip" onclick={() => (sheet = 'tags')}><Plus size={13} />{a.tags?.length ? '编辑标签' : '添加标签'}</button>
        </div>
        {#if a.albums?.length}
          <div class="tags">
            {#each a.albums as al (al.id)}<a class="chip" href="/albums" onclick={() => close()}><BookImage size={13} />{al.name}</a>{/each}
          </div>
        {/if}

        <ul class="facts">
          <li>
            <Calendar size={18} />
            <div>
              <div>{fmtTaken(a.taken_at_local)} {fmtClock(a.taken_at_local, a.tz_offset_min)}</div>
              <div class="muted small" class:warn={a.date_confidence === 0}>来源：{dateSourceLabel[a.date_source] ?? a.date_source ?? '无'}</div>
            </div>
          </li>
          {#if a.make || a.model || a.lens}
            <li>
              <Camera size={18} />
              <div>
                <div>{[a.make, a.model].filter(Boolean).join(' ')}</div>
                {#if a.lens}<div class="muted small">{a.lens}</div>{/if}
                {#if exposure(a)}<div class="muted small">{exposure(a)}</div>{/if}
              </div>
            </li>
          {/if}
          {#if primary}
            <li>
              <FileIcon size={18} />
              <div>
                <div class="name">{primary.name}</div>
                <div class="muted small">
                  {#if a.width}{a.width} × {a.height}{#if mp} · {mp} MP{/if} · {/if}{fmtBytes(primary.size)}{#if a.duration_ms} · {fmtDuration(a.duration_ms)}{/if}
                </div>
              </div>
            </li>
          {/if}
          {#if a.latitude !== null && a.latitude !== undefined}
            <li>
              <MapPin size={18} />
              <div>
                <button class="link" onclick={showMap}>{a.latitude.toFixed(5)}, {a.longitude.toFixed(5)}</button>
                <div class="muted small">在地图上查看这一带的照片</div>
              </div>
            </li>
          {/if}
        </ul>

        <h4>文件</h4>
        {#each files as f (f.id)}
          <div class="file">
            <div class="fhead"><span class="role">{roleLabel(f)}</span><span class="fname">{f.name}</span><span class="muted small">{fmtBytes(f.size)}</span></div>
            <div class="mono path">{f.path}</div>
            {#if !f.online}<div class="warn small">硬盘未连接</div>{/if}
            {#if f.state !== 'present'}<div class="warn small">文件已不在原位置</div>{/if}
            <div class="fact">
              <button class="link" onclick={() => copyText(f.path, '路径')}><Copy size={13} />复制路径</button>
              <button class="link" onclick={() => showFolder(f)}><FolderOpen size={13} />所在文件夹</button>
              {#if f.online}<button class="link" onclick={() => download(f)}><Download size={13} />下载</button>{/if}
              {#if f.metadata}
                <button class="link" onclick={() => (showRaw = showRaw === f.id ? null : f.id)}>
                  {showRaw === f.id ? '收起' : '全部'}元数据 {Object.keys(f.metadata).length}
                </button>
              {/if}
            </div>
            {#if showRaw === f.id && f.metadata}
              {#each Object.entries(groups(f.metadata)) as [g, rows]}
                <details open={g === 'ExifIFD' || g === 'IFD0' || g === 'Composite'}>
                  <summary>{g} <span class="muted">{rows.length}</span></summary>
                  <table><tbody>{#each rows as [k, v]}<tr><td>{k}</td><td>{v}</td></tr>{/each}</tbody></table>
                </details>
              {/each}
            {/if}
          </div>
        {/each}
      {/if}
    </aside>
  {/if}
</div>

{#if sheet === 'tags' && a}
  <TagSheet ids={[a.id]} current={a.tags ?? []} onclose={(c) => ((sheet = null), c && reloadDetail())} />
{:else if sheet === 'album' && a}
  <AlbumSheet ids={[a.id]} onclose={(c) => ((sheet = null), c && reloadDetail())} />
{:else if sheet === 'more'}
  <Sheet title="更多" onclose={() => (sheet = null)} width={420}>
    <div class="menu">
      {#if primary}
        <button onclick={() => ((sheet = null), download(primary))}><Download size={18} />下载原文件</button>
        <button onclick={() => ((sheet = null), copyText(primary.path, '路径'))}><Copy size={18} />复制文件路径</button>
        <button onclick={() => ((sheet = null), showFolder(primary))}><FolderOpen size={18} />在文件夹中显示</button>
      {/if}
      {#if a && a.latitude !== null}<button onclick={() => ((sheet = null), showMap())}><MapPin size={18} />在地图上查看</button>{/if}
      <button onclick={() => (sheet = 'album')}><BookImage size={18} />加入相册…</button>
    </div>
  </Sheet>
{/if}

<style>
  .viewer { position: fixed; inset: 0; z-index: 200; display: flex; color: #fff; --vbar: 60px; animation: fade-in .15s; }
  .bg { position: absolute; inset: 0; background: #000; }
  .stage { position: relative; flex: 1; min-width: 0; overflow: hidden; touch-action: none; user-select: none; -webkit-user-select: none; }
  .strip { position: absolute; inset: 0; will-change: transform; }
  .strip.anim { transition: transform .22s var(--ease); }
  .slide { position: absolute; inset: 0; display: grid; place-items: center; }
  .zoom { position: absolute; inset: 0; display: grid; place-items: center; transform-origin: center; will-change: transform; }
  .zoom.anim { transition: transform .25s var(--ease); }
  .zoom > *, .slide > img { grid-area: 1 / 1; }
  .slide img, .slide video { max-width: 100%; max-height: 100%; object-fit: contain; display: block; }
  .zoom img.ph { width: 100%; height: 100%; object-fit: contain; filter: blur(8px); transform: scale(1.01); }
  .zoom img.full { width: 100%; height: 100%; object-fit: contain; opacity: 0; transition: opacity .2s; }
  .zoom img.full.ok { opacity: 1; }
  .slide > img.full { width: 100%; height: 100%; object-fit: contain; }
  .zoom video { max-width: 100%; max-height: 100%; }
  .offline { text-align: center; color: #bbb; display: flex; flex-direction: column; align-items: center; gap: 10px; }
  .offline img { max-width: min(480px, 80vw); opacity: .6; border-radius: 8px; }
  .offline p { display: flex; gap: 8px; align-items: center; padding: 0 20px; }

  .bar { position: absolute; top: 0; left: 0; right: 0; z-index: 3; display: flex; align-items: center; gap: 4px; padding: calc(8px + var(--sat)) 12px 24px;
    background: linear-gradient(rgba(0,0,0,.6), transparent); transition: opacity .2s; }
  .info .bar { right: 380px; }
  .bar .icon, .actions button { color: #fff; }
  .bar .icon:hover:not(:disabled) { background: rgba(255,255,255,.12); }
  .bar .icon.on { color: var(--accent); background: rgba(255,255,255,.1); }
  .fav { color: #ff6b81 !important; }
  .when { display: flex; flex-direction: column; line-height: 1.3; margin-left: 6px; min-width: 0; }
  .when b { font-size: 15px; font-weight: 600; white-space: nowrap; }
  .when span { font-size: 12px; opacity: .75; white-space: nowrap; }
  .livebtn { background: rgba(0,0,0,.35); border: 1px solid rgba(255,255,255,.5); color: #fff; font-size: 11px; font-weight: 700; letter-spacing: .06em;
    padding: 4px 10px; border-radius: 999px; margin-right: 4px; }
  .livebtn.on { background: #fff; color: #000; }
  .nav { position: absolute; top: 50%; translate: 0 -50%; width: 48px; height: 48px; border-radius: 50%; padding: 0; z-index: 2;
    background: rgba(0,0,0,.35); border: 0; color: #fff; opacity: 0; transition: opacity .2s; }
  .stage:hover .nav { opacity: 1; }
  .nav:hover:not(:disabled) { background: rgba(0,0,0,.6); }
  .prev { left: 16px; } .next { right: 16px; }
  .chromeoff .bar, .chromeoff .actions { opacity: 0; pointer-events: none; }

  .actions { position: absolute; left: 0; right: 0; bottom: 0; z-index: 3; display: flex; padding: 24px 8px calc(8px + var(--sab));
    background: linear-gradient(transparent, rgba(0,0,0,.65)); transition: opacity .2s; }
  .actions button { flex: 1; flex-direction: column; gap: 3px; background: none; border: 0; font-size: 11px; padding: 6px 0; }

  .panel { width: 380px; flex: none; position: relative; z-index: 4; background: var(--panel); color: var(--text); border-left: 1px solid var(--line);
    overflow: auto; padding: 18px 20px 32px; animation: fade-in .2s; }
  .compact .panel { position: fixed; left: 0; right: 0; bottom: 0; width: auto; max-height: 72vh; border-radius: 20px 20px 0 0; border-left: 0;
    padding: 0 18px calc(24px + var(--sab)); animation: slide-up .25s var(--ease); z-index: 6; }
  .scrim { position: fixed; inset: 0; z-index: 5; background: rgba(0,0,0,.3); }
  .grab { position: sticky; top: 0; display: grid; place-items: center; padding: 10px 0 8px; background: var(--panel); z-index: 1; }
  .grab span { width: 40px; height: 5px; border-radius: 5px; background: var(--line-2); }
  @keyframes slide-up { from { transform: translateY(100%); } to { transform: none; } }

  .rating { display: flex; align-items: center; gap: 2px; margin-bottom: 10px; }
  .rating button { background: none; border: 0; padding: 4px; color: var(--faint); }
  .rating button.on { color: var(--accent); }
  .kind { font-size: 12px; color: var(--muted); background: var(--panel-2); padding: 2px 10px; border-radius: 999px; }
  .notes { width: 100%; resize: vertical; min-height: 40px; background: transparent; border-color: transparent; padding: 6px 8px; margin: 0 -8px; width: calc(100% + 16px); }
  .notes:hover { border-color: var(--line); }
  .tags { display: flex; flex-wrap: wrap; gap: 6px; margin: 8px 0; }
  .tags .chip { height: 26px; font-size: 12px; padding: 0 10px; gap: 4px; }
  .facts { list-style: none; padding: 0; margin: 16px 0 0; display: flex; flex-direction: column; gap: 16px; }
  .facts li { display: flex; gap: 14px; align-items: flex-start; }
  .facts li > :global(svg) { color: var(--muted); flex: none; margin-top: 2px; }
  .facts .name { word-break: break-all; }
  .facts .link { padding: 0; }
  h4 { margin: 24px 0 6px; font-size: 12px; color: var(--muted); font-weight: 600; }
  .file { border-top: 1px solid var(--line); padding: 10px 0; }
  .fhead { display: flex; gap: 8px; align-items: baseline; }
  .fname { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .role { font-size: 11px; background: var(--panel-2); border-radius: 5px; padding: 1px 6px; flex: none; }
  .path { color: var(--muted); word-break: break-all; margin-top: 4px; }
  .fact { display: flex; flex-wrap: wrap; gap: 4px 14px; margin-top: 6px; }
  .fact .link { font-size: 12.5px; gap: 4px; padding: 2px 0; }
  details { margin: 6px 0; } summary { cursor: pointer; font-size: 13px; }
  table { width: 100%; border-collapse: collapse; font-size: 12px; }
  td { border-bottom: 1px solid var(--line); padding: 3px 4px; vertical-align: top; word-break: break-all; }
  td:first-child { color: var(--muted); width: 42%; }
  .menu { display: flex; flex-direction: column; }
  .menu button { justify-content: flex-start; gap: 12px; height: 48px; background: none; border: 0; font-size: 15px; }
</style>

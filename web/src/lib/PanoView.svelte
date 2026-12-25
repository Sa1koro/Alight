<script lang="ts">
  // Look around inside a 360° photo or video: drag to turn, wheel or two fingers to zoom, all the way out
  // to a "small planet". Raw camera files (two circles) are joined here, in the browser.
  import { onMount, untrack } from 'svelte';
  import { PanoRenderer, fitRig, rigFrom, type Camera, type PanoKind, type Rig } from './pano';
  import { ui } from './ui.svelte';
  import { fmtDuration } from './api';
  import Plus from '@lucide/svelte/icons/plus';
  import Minus from '@lucide/svelte/icons/minus';
  import Globe from '@lucide/svelte/icons/globe';
  import RotateCw from '@lucide/svelte/icons/rotate-cw';
  import LocateFixed from '@lucide/svelte/icons/locate-fixed';
  import Play from '@lucide/svelte/icons/play';
  import Pause from '@lucide/svelte/icons/pause';
  import Volume2 from '@lucide/svelte/icons/volume-2';
  import VolumeX from '@lucide/svelte/icons/volume-x';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';

  let {
    kind,
    src = null,
    video = null,
    calibration = null,
    camera = '',
    ontap,
    onfail
  }: {
    kind: PanoKind;
    /** Photo address; or `video`, a playing element that is kept out of sight. */
    src?: string | null;
    video?: HTMLVideoElement | null;
    /** ExifTool's "Parameters" of an Insta360 file. */
    calibration?: unknown;
    /** Which way is up is remembered per camera model. */
    camera?: string;
    ontap?: () => void;
    /** Not a 360° picture after all, or no WebGL: show it flat. */
    onfail: (why: string) => void;
  } = $props();

  const START: Camera = { yaw: 0, pitch: 0, fov: 95 };
  const MIN = 25;
  const MAX = 320;
  let canvas = $state<HTMLCanvasElement>();
  let r: PanoRenderer | undefined;
  let rig: Rig;
  let cam: Camera = { ...START };
  let ready = $state(false);
  let wide = $state(false);

  // ---- which way is up ----
  const UP = 'alight.panoUp';
  function savedUp(): Record<string, number> {
    try {
      return JSON.parse(localStorage.getItem(UP) ?? '{}') ?? {};
    } catch {
      return {};
    }
  }
  let up = untrack(() => (kind === 'fisheye' ? (savedUp()[camera] ?? 0) : 0));
  function turnUp() {
    up = (up + 90) % 360;
    localStorage.setItem(UP, JSON.stringify({ ...savedUp(), [camera]: up }));
    redraw();
  }

  // ---- drawing: only when something changed ----
  let frame = 0;
  let spin = { x: 0, y: 0 };
  let goal: Camera | null = null;
  function redraw() {
    if (!frame && r && ready) frame = requestAnimationFrame(tick);
  }
  function tick() {
    frame = 0;
    if (!r || !canvas) return;
    let more = false;
    if (goal) {
      for (const k of ['yaw', 'pitch', 'fov'] as const) cam[k] += (goal[k] - cam[k]) * 0.16;
      if (Math.abs(goal.yaw - cam.yaw) + Math.abs(goal.pitch - cam.pitch) + Math.abs(goal.fov - cam.fov) < 0.1) {
        cam = goal;
        goal = null;
      } else more = true;
    } else if (!drags.size && Math.hypot(spin.x, spin.y) > 0.02) {
      turn(spin.x, spin.y);
      spin = { x: spin.x * 0.93, y: spin.y * 0.93 };
      more = true;
    }
    wide = cam.fov > 200;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const [w, h] = [Math.round(canvas.clientWidth * dpr), Math.round(canvas.clientHeight * dpr)];
    if (canvas.width !== w || canvas.height !== h) [canvas.width, canvas.height] = [w, h];
    r.draw(kind, rig, cam, up);
    if (more) redraw();
  }
  function turn(yaw: number, pitch: number) {
    cam.yaw = ((((cam.yaw + yaw) % 360) + 540) % 360) - 180;
    cam.pitch = Math.min(90, Math.max(-90, cam.pitch + pitch));
  }
  function zoom(k: number) {
    goal = null;
    cam.fov = Math.min(MAX, Math.max(MIN, cam.fov * k));
    redraw();
  }
  function planet() {
    spin = { x: 0, y: 0 };
    goal = wide ? { ...START, yaw: cam.yaw } : { yaw: cam.yaw, pitch: -90, fov: 280 };
    redraw();
  }
  function reset() {
    spin = { x: 0, y: 0 };
    goal = { ...START };
    redraw();
  }
  export function key(k: string): boolean {
    const step = Math.min(20, cam.fov / 8);
    if (k === 'w' || k === 'ArrowUp') turn(0, step);
    else if (k === 'ArrowDown') turn(0, -step);
    else if (k === 'a') turn(-step, 0);
    else if (k === 'd') turn(step, 0);
    else if (k === '+' || k === '=') zoom(0.8);
    else if (k === '-') zoom(1.25);
    else if (k === ' ' && video) toggle();
    else return false;
    redraw();
    return true;
  }

  // ---- picture ----
  /** Read the picture small and let the two circles be fitted to each other. */
  function fit(pic: CanvasImageSource, first: Rig) {
    const c = document.createElement('canvas');
    [c.width, c.height] = [1536, 768];
    const g = c.getContext('2d', { willReadFrequently: true })!;
    g.drawImage(pic, 0, 0, c.width, c.height);
    return fitRig(g.getImageData(0, 0, c.width, c.height), first);
  }
  const twoToOne = (w: number, h: number) => Math.abs(w / h - 2) < 0.06;

  async function still(url: string, gone: () => boolean) {
    const im = new Image();
    im.src = url;
    await im.decode();
    if (gone()) return;
    if (!twoToOne(im.naturalWidth, im.naturalHeight)) return onfail('');
    if (kind === 'fisheye') rig = fit(im, rig).rig;
    // Phones have small texture limits, and a 72 MP picture is more than any screen shows.
    const limit = Math.min(r!.maxSize, ui.touch ? 4096 : 8192);
    if (im.naturalWidth > limit) {
      const small = await createImageBitmap(im, { resizeWidth: limit, resizeHeight: Math.round((limit * im.naturalHeight) / im.naturalWidth), resizeQuality: 'high' });
      if (gone()) return small.close();
      r!.upload(small, small.width, small.height, true);
      small.close();
    } else r!.upload(im, im.naturalWidth, im.naturalHeight, true);
    ready = true;
    redraw();
  }

  let playing = $state(false);
  let at = $state(0);
  let length = $state(0);
  let muted = $state(false);
  let seekable = $state(false);
  let seeking = false;
  function follow(v: HTMLVideoElement) {
    let handle = 0;
    let stop = false;
    let fitted = false;
    let tries = 0;
    const byFrame = 'requestVideoFrameCallback' in v;
    const next = () => {
      if (!stop) handle = byFrame ? v.requestVideoFrameCallback(show) : requestAnimationFrame(show);
    };
    const show = () => {
      next();
      if (!r || v.readyState < 2 || !v.videoWidth) return;
      if (!twoToOne(v.videoWidth, v.videoHeight)) {
        stop = true;
        return onfail('');
      }
      // The first frames can be black: try again until the halves agree.
      if (kind === 'fisheye' && !fitted && tries++ % 15 === 0) {
        const f = fit(v, rigFrom(calibration));
        rig = f.rig;
        fitted = f.score > 0.6 || tries > 150;
      }
      try {
        r.upload(v, v.videoWidth, v.videoHeight, false);
      } catch {
        stop = true;
        return onfail('这个浏览器不能把视频画到环视画面上');
      }
      ready = true;
      redraw();
    };
    const state = () => {
      playing = !v.paused && !v.ended;
      muted = v.muted;
      length = isFinite(v.duration) ? v.duration : 0;
      seekable = v.seekable.length > 0 && v.seekable.end(v.seekable.length - 1) > 0;
      if (!seeking) at = v.currentTime;
    };
    const events = ['play', 'pause', 'ended', 'timeupdate', 'durationchange', 'loadedmetadata', 'volumechange', 'progress', 'seeked'];
    events.forEach((e) => v.addEventListener(e, state));
    state();
    next();
    // A paused video that is already there sends no new frame.
    if (byFrame && v.readyState >= 2) show();
    return () => {
      stop = true;
      if (byFrame) v.cancelVideoFrameCallback(handle);
      else cancelAnimationFrame(handle);
      events.forEach((e) => v.removeEventListener(e, state));
    };
  }
  function toggle() {
    if (!video) return;
    if (video.paused || video.ended) video.play().catch(() => {});
    else video.pause();
  }
  function seek(e: Event) {
    at = Number((e.currentTarget as HTMLInputElement).value);
    if (video) video.currentTime = at;
  }

  onMount(() => {
    let gone = false;
    rig = rigFrom(calibration);
    try {
      r = new PanoRenderer(canvas!);
    } catch {
      onfail('这个浏览器没有打开 WebGL，不能环视');
      return;
    }
    const lost = (e: Event) => {
      e.preventDefault();
      if (!gone) onfail('显卡中断了环视画面，请重新打开这张照片');
    };
    canvas!.addEventListener('webglcontextlost', lost);
    const size = new ResizeObserver(redraw);
    size.observe(canvas!);
    if (src) still(src, () => gone).catch(() => !gone && onfail('环视画面加载失败'));
    return () => {
      gone = true;
      cancelAnimationFrame(frame);
      size.disconnect();
      canvas?.removeEventListener('webglcontextlost', lost);
      r?.dispose();
      r = undefined;
    };
  });
  $effect(() => {
    const v = video;
    if (v) return untrack(() => follow(v));
  });

  // ---- hand ----
  const drags = new Map<number, { x: number; y: number }>();
  let moved = 0;
  let gap = 0;
  let last = 0;
  function down(e: PointerEvent) {
    // The viewer around this must not take the drag for a swipe to the next photo.
    e.stopPropagation();
    if (e.pointerType === 'mouse' && e.button !== 0) return;
    canvas!.setPointerCapture(e.pointerId);
    drags.set(e.pointerId, { x: e.clientX, y: e.clientY });
    goal = null;
    spin = { x: 0, y: 0 };
    if (drags.size === 1) moved = 0;
    else gap = spread();
  }
  const spread = () => {
    const [p, q] = [...drags.values()];
    return Math.hypot(p.x - q.x, p.y - q.y) || 1;
  };
  function move(e: PointerEvent) {
    const p = drags.get(e.pointerId);
    if (!p || !canvas) return;
    const dx = e.clientX - p.x;
    const dy = e.clientY - p.y;
    drags.set(e.pointerId, { x: e.clientX, y: e.clientY });
    moved += Math.hypot(dx, dy);
    if (drags.size > 1) {
      const now = spread();
      zoom(gap / now);
      gap = now;
      return;
    }
    // The picture sticks to the finger at ordinary zoom.
    const k = Math.min(cam.fov, 160) / Math.max(canvas.clientWidth, canvas.clientHeight);
    turn(-dx * k, dy * k);
    const t = performance.now();
    const f = Math.min(1, 16 / Math.max(1, t - last));
    spin = { x: spin.x * 0.6 - dx * k * f * 0.4, y: spin.y * 0.6 + dy * k * f * 0.4 };
    last = t;
    redraw();
  }
  function upEvent(e: PointerEvent) {
    if (!drags.delete(e.pointerId)) return;
    if (drags.size) return;
    if (performance.now() - last > 80) spin = { x: 0, y: 0 };
    if (moved < 6 && e.type === 'pointerup') {
      spin = { x: 0, y: 0 };
      ontap?.();
    }
    redraw();
  }
  function wheel(e: WheelEvent) {
    e.preventDefault();
    e.stopPropagation();
    const unit = e.deltaMode === 1 ? 33 : 1;
    zoom(Math.exp(e.deltaY * unit * (e.ctrlKey ? 0.01 : 0.0012)));
  }
</script>

<canvas bind:this={canvas} class:ready onpointerdown={down} onpointermove={move} onpointerup={upEvent} onpointercancel={upEvent} onwheel={wheel} aria-label="360° 环视画面，拖动可以转动"></canvas>
{#if !ready}<div class="wait"><LoaderCircle size={22} class="spin" /></div>{/if}

<div class="tools" class:compact={ui.compact} onpointerdown={(e) => e.stopPropagation()} role="presentation">
  {#if video}
    <div class="play glass">
      <button onclick={toggle} aria-label={playing ? '暂停' : '播放'} title={playing ? '暂停 (空格)' : '播放 (空格)'}>{#if playing}<Pause size={17} />{:else}<Play size={17} />{/if}</button>
      <span class="tnum">{fmtDuration(at * 1000)}</span>
      <input type="range" min="0" max={length || 1} step="0.1" value={at} disabled={!seekable || !length} onpointerdown={() => (seeking = true)} oninput={seek} onchange={() => (seeking = false)} aria-label="播放进度" />
      <span class="tnum">{length ? fmtDuration(length * 1000) : ''}</span>
      <button onclick={() => video && (video.muted = !video.muted)} aria-label={muted ? '打开声音' : '静音'} title={muted ? '打开声音' : '静音'}>{#if muted}<VolumeX size={17} />{:else}<Volume2 size={17} />{/if}</button>
    </div>
  {/if}
  <div class="look glass">
    {#if !ui.compact}
      <button onclick={() => zoom(1.25)} title="看得更广 (-)" aria-label="看得更广"><Minus size={16} /></button>
      <button onclick={() => zoom(0.8)} title="拉近 (+)" aria-label="拉近"><Plus size={16} /></button>
    {/if}
    <button class:on={wide} onclick={planet} title="小行星视角" aria-label="小行星视角"><Globe size={16} /></button>
    <button onclick={reset} title="回到正前方" aria-label="回到正前方"><LocateFixed size={16} /></button>
    {#if kind === 'fisheye'}
      <button onclick={turnUp} title="画面躺着或倒着时，转 90 度扶正；同一型号的相机会记住" aria-label="扶正画面，转 90 度"><RotateCw size={16} /></button>
    {/if}
  </div>
</div>

<style>
  canvas { position: absolute; inset: 0; width: 100%; height: 100%; display: block; touch-action: none; cursor: grab; opacity: 0; transition: opacity .2s; }
  canvas.ready { opacity: 1; }
  canvas:active { cursor: grabbing; }
  .wait { position: absolute; inset: 0; display: grid; place-items: center; pointer-events: none; color: #fff; }
  .tools { position: absolute; left: 50%; bottom: 16px; translate: -50% 0; z-index: 3; display: flex; gap: 8px; max-width: calc(100% - 24px); }
  .tools.compact { flex-direction: column-reverse; align-items: center; bottom: calc(74px + var(--sab)); width: calc(100% - 24px); }
  .glass { background: rgba(20, 20, 22, .62); color: #fff; border: 0; display: flex; align-items: center; gap: 2px; padding: 4px; border-radius: 12px; }
  .play { gap: 8px; padding: 4px 6px; font-size: 12.5px; }
  .compact .play { width: 100%; }
  .play input { width: 260px; min-width: 60px; flex: 1; accent-color: var(--accent); }
  button { width: 34px; height: 32px; padding: 0; border: 0; background: none; color: inherit; border-radius: 8px; }
  button:hover { background: rgba(255, 255, 255, .14); }
  button.on { color: var(--accent); }
  .compact button { width: 44px; height: 40px; }
</style>

<script lang="ts">
  // Full-screen viewer.
  // Touch: swipe left/right to browse, swipe down to close, swipe up for info, pinch or double-tap to
  // zoom, tap to hide the controls. Mouse / keyboard: arrows, wheel zoom at the cursor, drag to pan,
  // double-click for 100%, Z / X for the zoom modes, E / R for crop and turn, P for the slideshow,
  // I / S / 0-5 / F / T / Esc.
  //
  // The picture is laid out from its pixel size rather than by CSS fitting, and zooming changes the
  // element's real size instead of a transform scale, so it stays sharp at any zoom in every browser.
  import { onDestroy, untrack } from 'svelte';
  import { SvelteMap } from 'svelte/reactivity';
  import { api, org, ops, type OpView, viewUrl, viewFullUrl, faceUrl, type Face, thumbUrl, fileUrl, fmtBytes, fmtDuration, placePath, dateSourceLabel, kindLabel, type AssetDetail, type FileInfo, type StreamStatus } from './api';
  import { viewer, closeViewer as close, leaveViewer as leave, step, neighbour, dropCurrent, viewerList, show } from './viewer-state.svelte';
  import { filter } from './filter.svelte';
  import { chrome } from './chrome.svelte';
  import { live } from './live.svelte';
  import { ui, copyText, toast } from './ui.svelte';
  import PictureEditor from './PictureEditor.svelte';
  import { editedSize, type PictureEdit } from './crop';
  import { playList } from './slideshow-state.svelte';
  import { refreshStatus } from './server.svelte';
  import OpDialog from './OpDialog.svelte';
  import MiniMap from './MiniMap.svelte';
  import TagSheet from './TagSheet.svelte';
  import AlbumSheet from './AlbumSheet.svelte';
  import PersonSheet from './PersonSheet.svelte';
  import EditSheet from './EditSheet.svelte';
  import Sheet from './Sheet.svelte';
  import X from '@lucide/svelte/icons/x';
  import ArrowLeft from '@lucide/svelte/icons/arrow-left';
  import ArrowUpRight from '@lucide/svelte/icons/arrow-up-right';
  import ChevronLeft from '@lucide/svelte/icons/chevron-left';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import Trash from '@lucide/svelte/icons/trash-2';
  import Eye from '@lucide/svelte/icons/eye';
  import EyeOff from '@lucide/svelte/icons/eye-off';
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
  import PanoView from './PanoView.svelte';
  import Rotate3d from '@lucide/svelte/icons/rotate-3d';
  import Pencil from '@lucide/svelte/icons/pencil';
  import CalendarClock from '@lucide/svelte/icons/calendar-clock';
  import Calendar from '@lucide/svelte/icons/calendar';
  import FileIcon from '@lucide/svelte/icons/file';
  import BookImage from '@lucide/svelte/icons/book-image';
  import Maximize from '@lucide/svelte/icons/maximize';
  import Crop from '@lucide/svelte/icons/crop';
  import RotateSquare from '@lucide/svelte/icons/rotate-cw-square';
  import Presentation from '@lucide/svelte/icons/presentation';
  import ImageDown from '@lucide/svelte/icons/image-down';
  import ScanSearch from '@lucide/svelte/icons/scan-search';
  import Plus from '@lucide/svelte/icons/plus';
  import Minus from '@lucide/svelte/icons/minus';
  import Lock from '@lucide/svelte/icons/lock';
  import LockOpen from '@lucide/svelte/icons/lock-open';
  import ImageOff from '@lucide/svelte/icons/image-off';
  import VideoOff from '@lucide/svelte/icons/video-off';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import RotateCw from '@lucide/svelte/icons/rotate-cw';
  import HardDriveDownload from '@lucide/svelte/icons/hard-drive-download';

  type Size = { w: number; h: number };
  type View = { s: number; x: number; y: number };
  /** fit = whole picture; fill = cover the screen and scroll along the long side; one = 1 image pixel per screen pixel. */
  type Mode = 'fit' | 'fill' | 'one' | 'free';

  let detail = $state<AssetDetail | null>(null);
  let error = $state('');
  let playLive = $state(false);
  let showRaw = $state<number | null>(null);
  let infoOpen = $state(!ui.compact && (localStorage.getItem('alight.viewerInfo') ?? 'true') === 'true');
  let chromeOn = $state(true);
  let textOpen = $state(false);
  let sheet = $state<'tags' | 'album' | 'more' | 'edit' | null>(null);
  let notes = $state('');
  // Per picture: load state of the full image, and what we know about its shape so far.
  let fullOk = $state(false);
  let fade = $state(false);
  let imgErr = $state(false);
  let retry = $state(0);
  let phSize = $state<Size | null>(null);
  let vidSize = $state<Size | null>(null);
  /** Original-resolution version, fetched when the normal view is a reduced preview and the zoom needs more. */
  let hi = $state<'none' | 'loading' | 'ok' | 'failed'>('none');
  // Video playback steps down one level each time the browser cannot play what it got:
  //   0  the original file as it is (H.264, and HEVC / VP9 / AV1 where the browser has them);
  //   1  the server's stream: repacked or converted as the server sees fit, playable while it is being made;
  //   2  the stream forced to a real H.264 re-encode.
  type Vid = { level: 0 | 1 | 2 | null; failed: boolean; n: number; status: StreamStatus | null; ready: boolean };
  const VID0: Vid = { level: null, failed: false, n: 0, status: null, ready: false };
  let vid = $state<Vid>({ ...VID0 });
  let liveStep = $state(0);
  let phErr = $state(false);
  let videoEl = $state<HTMLVideoElement>();
  let born = 0;
  /** Pixel size of the pictures loaded so far (as the browser shows them, i.e. after EXIF rotation). */
  const natOf = new SvelteMap<number, Size>();

  const id = $derived(viewer.id!);
  const prevId = $derived(viewer.id !== null ? neighbour(-1) : null);
  const nextId = $derived(viewer.id !== null ? neighbour(1) : null);

  const a = $derived(detail?.asset);
  const files = $derived(detail?.files ?? []);
  const primary = $derived(files.find((f) => f.role === 'primary') ?? files[0]);
  const liveVideo = $derived(files.find((f) => f.role === 'live_video'));
  const proxy = $derived(files.find((f) => f.role === 'proxy'));
  const isMotion = $derived(!!primary && ['video', 'insta_video', 'insta_proxy'].includes(primary.media_class));
  const offline = $derived(!!primary && !primary.online);

  // ---- 360° ----
  /** Flat view chosen for this photo, or the 360° view does not work for it. */
  let flat = $state(false);
  /** 360° view asked for although nothing in the file says so. */
  let asPano = $state(false);
  /** 360° video: join the full-size lens pictures instead of playing the camera's small preview. */
  let sharp = $state(false);
  let pano = $state<PanoView>();
  function metaValue(name: string): unknown {
    for (const f of files) for (const [k, v] of Object.entries(f.metadata ?? {})) if (k.endsWith(':' + name) || k === name) return v;
    return null;
  }
  const is2to1 = $derived(!!a?.width && !!a?.height && Math.abs(a.width / a.height - 2) < 0.02);
  const panoKind = $derived.by<'fisheye' | 'equirect' | null>(() => {
    if (!primary || !a) return null;
    if (primary.media_class.startsWith('insta_')) return 'fisheye';
    if (is2to1 && String(metaValue('ProjectionType') ?? '').toLowerCase() === 'equirectangular') return 'equirect';
    return null;
  });
  const maybePano = $derived(!panoKind && is2to1 && (a?.width ?? 0) >= 3000);
  const panoOn = $derived(!offline && !error && !flat && (!!panoKind || asPano));
  const lensPair = $derived(panoKind === 'fisheye' && isMotion && primary?.media_class === 'insta_video');
  function togglePano() {
    if (panoOn) {
      flat = true;
      asPano = false;
    } else {
      flat = false;
      asPano = !panoKind;
    }
  }
  function panoFailed(why: string) {
    flat = true;
    asPano = false;
    if (why) toast(why, 'error');
  }
  const zoomable = $derived(!isMotion && !offline && !error && !imgErr && !panoOn);

  // Closing through browser Back also has to refresh a filtered list. A save can finish
  // after the viewer has closed, in which case there is no later close to wait for.
  onDestroy(() => {
    if (viewer.dirty) live.tick++;
  });
  function saved() {
    if (viewer.id === null) live.tick++;
    else viewer.dirty = true;
  }
  function go(d: number) {
    step(d);
  }

  // ---- organising ----
  async function setFavorite(on: boolean) {
    if (!a) return;
    const asset = a;
    asset.favorite = on;
    try {
      await org.update([asset.id], { favorite: on });
      saved();
    } catch (e) {
      asset.favorite = !on;
      toast(String(e), 'error');
    }
  }
  async function setRating(r: number) {
    if (!a) return;
    const asset = a;
    const old = asset.rating;
    asset.rating = r === old ? 0 : r;
    try {
      await org.update([asset.id], { rating: asset.rating });
      saved();
    } catch (e) {
      asset.rating = old;
      toast(String(e), 'error');
    }
  }
  let plan = $state<OpView | null>(null);
  async function remove() {
    if (!a || plan) return;
    const cur = a.id;
    sheet = null;
    try {
      const p = await ops.planDelete([cur]);
      if (viewer.id === cur) plan = p;
      else ops.discard(p.id).catch(() => {});
    } catch (e) {
      toast(String(e), 'error');
    }
  }
  function planClosed(changed: boolean) {
    plan = null;
    if (!changed) return;
    saved();
    // Undone in the same dialog: the photo is still there.
    const cur = id;
    api.asset(cur).then((d) => {
      if (viewer.id === cur && !d.files.some((f) => f.state === 'present')) dropCurrent();
    }, () => viewer.id === cur && dropCurrent());
  }
  async function hide(on: boolean) {
    if (!a) return;
    const cur = a.id;
    sheet = null;
    try {
      await org.update([cur], { hidden: on });
      saved();
      toast(on ? '已隐藏，可以在「相册 → 已隐藏」里找到' : '已恢复显示');
      if (viewer.id === cur) dropCurrent();
    } catch (e) {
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
    saved();
    const cur = viewer.id;
    if (cur === null) return;
    const d = await api.asset(cur).catch(() => null);
    if (d && viewer.id === cur) detail = d;
  }
  // ---- turning and cropping (kept in the library, the file stays as it is) ----
  let editing = $state(false);
  const editable = $derived(!!a && ['photo', 'live'].includes(a.kind) && !isMotion && !offline && !error && !imgErr && !panoOn);
  /** The picture looks different now: forget what was known about it and load it again. */
  async function pictureChanged(cur: number) {
    natOf.delete(cur);
    if (viewer.id === cur) {
      fullOk = false;
      phSize = null;
      hi = 'none';
      playLive = false;
      setView('fit', 1, { x: 0, y: 0 });
      auto = true;
    }
    await reloadDetail();
  }
  let turning = false;
  async function turn(by: 1 | 3) {
    if (!a || !editable || turning) return;
    const cur = a.id;
    turning = true;
    try {
      await org.editPictures([cur], { turn: by });
      await refreshStatus();
      await pictureChanged(cur);
    } catch (e) {
      toast(String(e), 'error');
    }
    turning = false;
  }
  function downloadEdited() {
    const el = document.createElement('a');
    el.href = viewFullUrl(id);
    el.download = (primary?.name.replace(/\.[^.]+$/, '') ?? String(id)) + '-edited.jpg';
    el.click();
  }
  function play() {
    sheet = null;
    videoEl?.pause();
    playList(viewerList(), id, show);
  }
  function download(f: FileInfo) {
    const el = document.createElement('a');
    el.href = fileUrl(f.id);
    el.download = f.name;
    el.click();
  }

  // ---- jumping from the details to related photos ----
  const day = $derived((a?.taken_at_local as string | null | undefined)?.slice(0, 10) || null);
  function showFolder(f: FileInfo) {
    if (f.volume_id === undefined || f.rel_path === undefined) return;
    const dir = f.rel_path.includes('/') ? f.rel_path.slice(0, f.rel_path.lastIndexOf('/')) : '';
    leave(`/folders?vol=${f.volume_id}&dir=${encodeURIComponent(dir)}&focus=${id}`);
  }
  const gps = $derived(a && typeof a.latitude === 'number' && typeof a.longitude === 'number' ? { lat: a.latitude, lon: a.longitude } : null);
  function showMap() {
    if (!a || !gps) return;
    leave(`/map?lat=${gps.lat}&lon=${gps.lon}&focus=${a.id}`);
  }
  /** That day in the full timeline, with this photo highlighted. */
  function showDay() {
    if (day) leave(`/?day=${day}&focus=${id}`);
  }
  /** Everything taken with the same camera or lens. */
  function showSame(key: 'model' | 'lens', value: string) {
    filter.f = { [key]: [value] };
    leave('/');
  }
  function showPlace(level: 'city' | 'district') {
    if (!a?.place) return;
    filter.f = { place: [placePath(a.place, level)] };
    leave('/');
  }
  function showTag(t: { id: number }) {
    filter.f = { tag: [String(t.id)] };
    leave('/');
  }
  function showPerson(p: number) {
    filter.f = { person: [String(p)] };
    leave('/');
  }
  function showSimilar() {
    leave(`/search?similar=${id}`);
  }
  /** The face whose person is being corrected. */
  let naming = $state<Face | null>(null);
  /** The face pointed at in the panel, framed in the picture. */
  let framed = $state<Face | null>(null);
  $effect(() => {
    viewer.id;
    framed = null;
  });
  function showAlbum(al: { id: number; name: string }) {
    chrome.albumName = al.name;
    filter.f = { album: String(al.id) };
    leave('/');
  }

  // ---- geometry ----
  let stage = $state<HTMLDivElement>();
  let stageW = $state(1);
  let stageH = $state(1);
  /** "Fit" never blows a small picture up beyond this many CSS pixels per image pixel. */
  const MAX_UPSCALE = 2;
  const dpr = () => window.devicePixelRatio || 1;
  const clampN = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

  // Size from the index, turned the way the picture is displayed.
  const metaSize = $derived.by<Size | null>(() => {
    if (!a?.width || !a?.height) return null;
    const s = a.orientation >= 5 && a.orientation <= 8 ? { w: a.height, h: a.width } : { w: a.width, h: a.height };
    return editedSize(s, a.picture_edit as PictureEdit | null);
  });
  const fullSize = $derived(natOf.get(id) ?? null);
  const shape = $derived<Size | null>(isMotion ? (vidSize ?? metaSize) : (fullSize ?? metaSize ?? phSize));
  /** What is loaded is a reduced preview of a larger original (RAW, HEIC, TIFF...). */
  const reduced = $derived(!isMotion && !!fullSize && !!metaSize && fullSize.w * 1.02 < metaSize.w);
  /** Width in real image pixels that "100%" refers to; null until it is known. */
  const pixW = $derived.by(() => {
    if (isMotion) return null;
    if (reduced) return hi === 'failed' ? fullSize!.w : metaSize!.w;
    return fullSize?.w ?? metaSize?.w ?? null;
  });
  function fitBox(sh: Size | null, px: number | null): Size {
    if (!sh || stageW < 2 || stageH < 2) return { w: stageW, h: stageH };
    const ar = sh.w / sh.h;
    let w = Math.min(stageW, stageH * ar);
    if (px) w = Math.min(w, px * MAX_UPSCALE);
    return { w, h: w / ar };
  }
  /** The picture at "fit": whole picture visible. Every zoom scale is relative to this box. */
  const fit = $derived(fitBox(shape, pixW));
  const s100 = $derived(pixW ? pixW / dpr() / fit.w : null);
  /** Long screenshots, comics: at "fit" they are an unreadable sliver. */
  const long = $derived(!!shape && shape.h / shape.w >= 3);
  /**
   * "Fill": cover the stage and move along the side that overflows. A long picture stops at a
   * comfortable reading width instead of being blown up across a wide screen.
   */
  const sFill = $derived.by(() => {
    const cover = Math.max(stageW / fit.w, stageH / fit.h);
    return long && s100 ? Math.min(cover, Math.max(1, s100 * 1.25)) : cover;
  });
  const sMin = $derived(Math.min(1, s100 ?? 1));
  const sMax = $derived(Math.max(8, (s100 ?? 1) * 4, sFill));

  // ---- zoom / pan ----
  let mode = $state<Mode>('fit');
  let freeS = $state(1);
  /** Offset of the picture's centre from the stage centre; clamped when used, so it may hold TOP. */
  let pan = $state({ x: 0, y: 0 });
  const TOP = 1e7;
  /** Pinch in progress: let the picture go past its limits, it springs back on release. */
  let loose = $state(false);
  let tween = $state<View | null>(null);
  let lock = $state(localStorage.getItem('alight.zoomLock') === 'true');
  /** The picture is still on its automatic starting view; the first zoom or pan ends that. */
  let auto = $state(true);

  const scaleOf = (m: Mode) => (!zoomable || m === 'fit' ? 1 : m === 'fill' ? sFill : m === 'one' ? (s100 ?? 1) : freeS);
  function limits(s: number) {
    return { mx: Math.max(0, (fit.w * s - stageW) / 2), my: Math.max(0, (fit.h * s - stageH) / 2) };
  }
  function clampPan(p: { x: number; y: number }, s: number) {
    const { mx, my } = limits(s);
    return { x: clampN(p.x, -mx, mx), y: clampN(p.y, -my, my) };
  }
  const target = $derived.by<View>(() => {
    const s = scaleOf(mode);
    return loose ? { s, x: pan.x, y: pan.y } : { s, ...clampPan(pan, s) };
  });
  const view = $derived(tween ?? target);
  /** Position and size on screen, snapped to device pixels so a 1:1 view is exactly 1:1. */
  const box = $derived.by(() => {
    const d = dpr();
    const snap = (v: number) => Math.round(v * d) / d;
    const w = snap(fit.w * view.s);
    const h = snap(fit.h * view.s);
    return { w, h, x: snap((stageW - w) / 2 + view.x), y: snap((stageH - h) / 2 + view.y) };
  });
  const pct = $derived(s100 ? Math.round((view.s / s100) * 100) : null);
  const canPan = $derived(fit.w * target.s > stageW + 1 || fit.h * target.s > stageH + 1);

  let raf = 0;
  const calm = matchMedia('(prefers-reduced-motion: reduce)').matches;
  function stopTween() {
    cancelAnimationFrame(raf);
    tween = null;
  }
  /** Animate from where the picture is now to the current target. */
  function glide(from: View, ms = 200) {
    cancelAnimationFrame(raf);
    if (calm || ms <= 0) return void (tween = null);
    const t0 = performance.now();
    tween = from;
    const frame = (now: number) => {
      const t = Math.min(1, (now - t0) / ms);
      if (t >= 1) return void (tween = null);
      const e = 1 - (1 - t) ** 3;
      const to = target;
      // Scale moves geometrically; position follows the scale, so the point under the cursor stays put.
      const s = from.s * (to.s / from.s) ** e;
      const u = Math.abs(to.s - from.s) > 1e-6 ? (s - from.s) / (to.s - from.s) : e;
      tween = { s, x: from.x + (to.x - from.x) * u, y: from.y + (to.y - from.y) * u };
      raf = requestAnimationFrame(frame);
    };
    raf = requestAnimationFrame(frame);
  }
  function setView(m: Mode, s: number, p: { x: number; y: number }, anim: boolean | number = false) {
    const from = { ...view };
    auto = false;
    mode = m;
    if (m === 'free') freeS = s;
    pan = p;
    if (anim) glide(from, anim === true ? 200 : anim);
    else stopTween();
  }
  /** Zoom to scale `to`, keeping the stage point (px, py), measured from the centre, where it is. */
  function zoomAt(to: number, px: number, py: number, anim: boolean | number = false) {
    if (!zoomable) return;
    const cur = target;
    let s = clampN(to, sMin, sMax);
    // A step that would cross "fit" or 100% stops exactly there.
    if (s100 && Math.abs(s100 - 1) > 0.02 && (cur.s - s100) * (s - s100) < 0) s = s100;
    if ((cur.s - 1) * (s - 1) < 0) s = 1;
    if (Math.abs(s - 1) < 0.01) return setView('fit', 1, { x: 0, y: 0 }, anim);
    const k = s / cur.s;
    const m: Mode = s100 && Math.abs(s / s100 - 1) < 0.01 ? 'one' : 'free';
    setView(m, s, { x: px - (px - cur.x) * k, y: py - (py - cur.y) * k }, anim);
  }
  function setMode(m: 'fit' | 'fill' | 'one', at?: { x: number; y: number }, anim: boolean | number = true) {
    if (!zoomable) return;
    if (m === 'fit') return setView('fit', 1, { x: 0, y: 0 }, anim);
    // Long pictures start at the top, panoramas in the middle.
    if (m === 'fill') return setView('fill', sFill, { x: 0, y: TOP }, anim);
    if (!s100) return;
    const cur = target;
    const p = at ?? { x: 0, y: 0 };
    const k = s100 / cur.s;
    setView('one', s100, { x: p.x - (p.x - cur.x) * k, y: p.y - (p.y - cur.y) * k }, anim);
  }
  function scrollBy(dx: number, dy: number, anim: boolean | number = 160) {
    setView(mode, target.s, { x: target.x - dx, y: target.y - dy }, anim);
  }
  function toggleLock() {
    lock = !lock;
    localStorage.setItem('alight.zoomLock', String(lock));
    toast(lock ? '已锁定缩放：切换照片时保持当前的缩放方式' : '已取消锁定：每张照片都从“适应”开始');
  }
  function rel(cx: number, cy: number) {
    const r = stage!.getBoundingClientRect();
    return { x: cx - r.left - r.width / 2, y: cy - r.top - r.height / 2 };
  }
  function onwheel(e: WheelEvent) {
    if (!zoomable || (e.target as HTMLElement).closest('.zoombar')) return;
    e.preventDefault();
    const unit = e.deltaMode === 1 ? 33 : e.deltaMode === 2 ? stageH : 1;
    let dx = e.deltaX * unit;
    let dy = e.deltaY * unit;
    const p = rel(e.clientX, e.clientY);
    // Trackpad pinch arrives as Ctrl + wheel.
    if (e.ctrlKey || e.metaKey) return zoomAt(target.s * Math.exp(-dy * 0.01), p.x, p.y);
    if (e.shiftKey && !dx) [dx, dy] = [dy, 0];
    const { mx, my } = limits(target.s);
    const notch = Math.abs(dx) + Math.abs(dy) >= 50;
    if (mode === 'fill') {
      // Reading mode: the wheel moves along the picture; a panorama scrolls sideways.
      if (!my && mx && !dx) [dx, dy] = [dy, 0];
      return scrollBy(dx, dy, notch ? 140 : false);
    }
    if (Math.abs(dx) > Math.abs(dy)) return void (mx && scrollBy(dx, 0, false));
    zoomAt(target.s * Math.exp(-dy * 0.0025), p.x, p.y, notch ? 120 : false);
    poke();
  }
  function toggleZoom(cx: number, cy: number, touch: boolean) {
    if (!zoomable) return;
    if (mode !== 'fit') return setMode('fit');
    const p = rel(cx, cy);
    // Mouse: straight to real pixels when that is a magnification; otherwise a fixed step.
    if (!touch && s100 && s100 > 1.15) setMode('one', p);
    else zoomAt(touch ? 2.5 : 2, p.x, p.y, true);
  }

  // Very tall pictures (long screenshots, comics) open filling the width from the top: fitted whole
  // they are an unreadable sliver. Decided once per picture, when its size is known.
  $effect(() => {
    if (!auto || !zoomable || !shape || !s100) return;
    const read = long && sFill >= 1.5;
    untrack(() => {
      auto = false;
      if (read && !lock && mode === 'fit') {
        mode = 'fill';
        pan = { x: 0, y: TOP };
      }
    });
  });

  // Fetch the original resolution once a reduced preview is shown larger than its own pixels.
  $effect(() => {
    if (!reduced || hi !== 'none' || !fullSize) return;
    if (fit.w * view.s * dpr() > fullSize.w * 1.15) untrack(() => loadHi(id));
  });
  function loadHi(cur: number) {
    hi = 'loading';
    const im = new Image();
    im.onload = () => {
      if (viewer.id !== cur) return;
      hi = im.naturalWidth > (natOf.get(cur)?.w ?? 0) * 1.02 ? 'ok' : 'failed';
    };
    im.onerror = () => viewer.id === cur && (hi = 'failed');
    im.src = viewFullUrl(cur);
  }
  const src = $derived(hi === 'ok' ? viewFullUrl(id) : viewUrl(id, retry));
  function fullLoaded(e: Event) {
    const im = e.currentTarget as HTMLImageElement;
    const cur = id;
    if (!im.src.includes('size=full')) natOf.set(cur, { w: im.naturalWidth, h: im.naturalHeight });
    const done = () => {
      if (viewer.id !== cur || fullOk) return;
      fade = performance.now() - born > 150;
      fullOk = true;
    };
    // Wait for the decode, so the thumbnail underneath stays until the picture can really be painted.
    if (im.decode) im.decode().then(done, done);
    else done();
  }
  function phLoaded(e: Event) {
    const im = e.currentTarget as HTMLImageElement;
    phSize = { w: im.naturalWidth, h: im.naturalHeight };
  }
  function sideLoaded(nid: number, e: Event) {
    const im = e.currentTarget as HTMLImageElement;
    natOf.set(nid, { w: im.naturalWidth, h: im.naturalHeight });
  }

  // ---- video: originals the browser cannot play fall back to the server's converted stream ----
  const motionFile = $derived(isMotion ? (sharp ? primary : (proxy ?? primary)) : undefined);
  /** The two lens pictures live in separate tracks or files: ask the server for both in one. */
  const wantLenses = $derived(lensPair && panoOn && motionFile === primary);
  const level = $derived(vid.level ?? (wantLenses ? 1 : motionFile?.playable === false && motionFile.stream_url ? 1 : 0));
  const useStream = $derived(level > 0 && !!motionFile?.stream_url);
  // Safari (and every browser on iOS) only plays a file it can request in ranges, which a stream that is
  // still being written is not: there the player waits for the finished conversion.
  const wholeFileOnly = typeof navigator !== 'undefined' && /apple/i.test(navigator.vendor ?? '');
  const waitingForFile = $derived(useStream && wholeFileOnly && !vid.ready && !vid.failed);
  const videoSrc = $derived.by(() => {
    const f = motionFile;
    if (!f) return '';
    if (!useStream) return fileUrl(f.id);
    if (waitingForFile) return '';
    const q = [wantLenses ? 'pano=1' : '', level === 2 ? 'force=1' : '', vid.n ? `r=${vid.n}` : ''].filter(Boolean).join('&');
    return f.stream_url! + (q ? `?${q}` : '');
  });
  async function videoError() {
    const f = motionFile;
    const cur = id;
    if (!f || vid.failed) return;
    if (!f.stream_url || level === 2) {
      vid.failed = true;
      return;
    }
    let next: 1 | 2 = 2;
    if (level === 0) {
      next = 1;
      // When the server finds the original fine as it is, its stream is the same file again: skip that step.
      try {
        const st = await api.streamStatus(f.stream_url, { start: true });
        if (st.state === 'direct') next = 2;
      } catch {}
      // Another photo by now, or a second error event already moved this one on.
      if (viewer.id !== cur || level !== 0) return;
    }
    vid = { ...vid, level: next, status: null, ready: false };
  }
  function videoMeta(e: Event) {
    const v = e.currentTarget as HTMLVideoElement;
    if (v.videoWidth) vidSize = { w: v.videoWidth, h: v.videoHeight };
    // Sound but no picture: the browser lacks the video codec and plays the audio track alone.
    else if (isFinite(v.duration) && v.duration > 0) videoError();
  }
  function toggleSharp() {
    sharp = !sharp;
    vid = { ...VID0 };
  }
  function retryVideo() {
    vid = { level: 2, failed: false, n: vid.n + 1, status: null, ready: false };
  }
  // Live photo clip: same steps, without the progress display (the clips are a few seconds long).
  const liveLevel = $derived(Math.max(liveStep, liveVideo?.playable === false && liveVideo.stream_url ? 1 : 0));
  const liveSrc = $derived(
    !liveVideo ? '' : liveLevel === 0 || !liveVideo.stream_url ? fileUrl(liveVideo.id) : liveVideo.stream_url + (liveLevel === 2 ? '?force=1' : '')
  );
  function liveError() {
    if (liveVideo?.stream_url && liveLevel < 2) {
      liveStep = liveLevel + 1;
      return;
    }
    playLive = false;
    toast('这段实况视频无法在浏览器里播放', 'error');
  }
  // While the stream is being made: show progress, and switch to the finished (seekable) file once it is ready.
  $effect(() => {
    const url = useStream && !vid.failed ? motionFile?.stream_url : null;
    const force = level === 2;
    const both = wantLenses;
    vid.n;
    if (!url) return;
    let alive = true;
    let timer: ReturnType<typeof setTimeout>;
    let wasRunning = false;
    let fails = 0;
    const tick = async () => {
      try {
        // start=1 also begins the conversion, which a browser that waits for the whole file needs.
        const st = await api.streamStatus(url, { force, pano: both, start: wholeFileOnly });
        if (!alive) return;
        vid.status = st;
        if (st.state === 'running' || st.state === 'none') {
          wasRunning ||= st.state === 'running';
          timer = setTimeout(tick, 1500);
        } else if (st.state === 'ready' || st.state === 'direct') {
          if (wholeFileOnly) vid.ready = true;
          else if (st.state === 'ready') switchToFinished(wasRunning);
        } else if (wholeFileOnly) videoError();
      } catch {
        if (alive && ++fails < 3) timer = setTimeout(tick, 3000);
      }
    };
    timer = setTimeout(tick, wholeFileOnly ? 0 : 600);
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  });
  /** The conversion is done: if the player is still on the growing stream (which cannot seek), reload it. */
  function switchToFinished(sawRunning: boolean) {
    const v = videoEl;
    if (!v) return;
    const check = () => {
      const canSeek = v.seekable.length > 0 && v.seekable.end(v.seekable.length - 1) > 0;
      if (sawRunning || !canSeek) reloadKeepingTime();
    };
    // A short clip can be finished before the player has even read its header.
    if (v.readyState >= 1) check();
    else v.addEventListener('loadedmetadata', check, { once: true });
  }
  function reloadKeepingTime() {
    const v = videoEl;
    if (!v) return;
    const t = v.currentTime;
    const paused = v.paused || v.ended;
    v.addEventListener(
      'loadedmetadata',
      () => {
        if (isFinite(v.duration) && t < v.duration - 0.3) v.currentTime = t;
        if (!paused) v.play().catch(() => {});
      },
      { once: true }
    );
    v.load();
  }
  const streamPct = $derived.by(() => {
    const p = vid.status?.progress;
    if (p === null || p === undefined) return null;
    return Math.round(clampN(p <= 1 ? p * 100 : p, 0, 100));
  });

  // ---- gestures ----
  const pts = new Map<number, { x: number; y: number }>();
  let g: {
    mode: 'none' | 'swipe' | 'dismiss' | 'info' | 'pan' | 'pinch';
    x0: number; y0: number; t0: number;
    z0: View;
    d0: number; m0: { x: number; y: number };
    moved: boolean; mouse: boolean;
  } | null = null;
  let dragX = $state(0);
  let dragY = $state(0);
  let stripAnim = $state(true);
  let grabbing = $state(false);
  let lastTap = { t: 0, x: 0, y: 0 };
  let tapTimer: ReturnType<typeof setTimeout>;
  let trail: { t: number; x: number; y: number }[] = [];

  function down(e: PointerEvent) {
    if ((e.target as HTMLElement).closest('button, video, a, input, textarea, .zoombar, .notice')) return;
    if (e.pointerType === 'mouse' && e.button !== 0) return;
    stage!.setPointerCapture(e.pointerId);
    pts.set(e.pointerId, { x: e.clientX, y: e.clientY });
    stripAnim = false;
    stopTween();
    if (pts.size === 2) {
      if (!zoomable) return;
      const [p1, p2] = [...pts.values()];
      const z0 = { ...target };
      dragX = 0;
      dragY = 0;
      // From here the scale is free and may overshoot its limits until the fingers lift.
      auto = false;
      loose = true;
      mode = 'free';
      freeS = z0.s;
      pan = { x: z0.x, y: z0.y };
      g = { mode: 'pinch', x0: 0, y0: 0, t0: Date.now(), z0, d0: Math.hypot(p1.x - p2.x, p1.y - p2.y) || 1, m0: rel((p1.x + p2.x) / 2, (p1.y + p2.y) / 2), moved: true, mouse: false };
      return;
    }
    trail = [];
    g = { mode: 'none', x0: e.clientX, y0: e.clientY, t0: Date.now(), z0: { ...target }, d0: 0, m0: { x: 0, y: 0 }, moved: false, mouse: e.pointerType === 'mouse' };
  }
  function move(e: PointerEvent) {
    if (e.pointerType === 'mouse') poke();
    if (!pts.has(e.pointerId) || !g) return;
    pts.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (g.mode === 'pinch') {
      if (pts.size < 2) return;
      const [p1, p2] = [...pts.values()];
      const d = Math.hypot(p1.x - p2.x, p1.y - p2.y);
      const m = rel((p1.x + p2.x) / 2, (p1.y + p2.y) / 2);
      const s = clampN(g.z0.s * (d / g.d0), sMin * 0.6, sMax * 1.3);
      const k = s / g.z0.s;
      freeS = s;
      pan = { x: m.x - (g.m0.x - g.z0.x) * k, y: m.y - (g.m0.y - g.z0.y) * k };
      return;
    }
    const dx = e.clientX - g.x0;
    const dy = e.clientY - g.y0;
    if (!g.moved) {
      if (Math.hypot(dx, dy) < (g.mouse ? 4 : 8)) return;
      g.moved = true;
      const { mx, my } = limits(g.z0.s);
      const horiz = Math.abs(dx) > Math.abs(dy);
      // Reading a long picture on a phone: pulling down at its top still closes, pulling up at its end opens the info.
      const atTop = my > 0.5 && g.z0.y >= my - 0.5;
      const atEnd = my > 0.5 && g.z0.y <= -my + 0.5;
      if (!g.mouse && !horiz && mx <= 0.5 && ((dy > 0 && atTop) || (dy < 0 && atEnd))) g.mode = dy > 0 ? 'dismiss' : 'info';
      // Drag moves the picture along any side that overflows; otherwise it is a swipe.
      else if (horiz ? mx > 0.5 : my > 0.5) g.mode = 'pan';
      else if (horiz) g.mode = 'swipe';
      else if (!g.mouse) g.mode = dy > 0 ? 'dismiss' : 'info';
      else g.mode = mx > 0.5 ? 'pan' : 'none';
      grabbing = g.mode === 'pan';
    }
    if (g.mode === 'pan') {
      const raw = { x: g.z0.x + dx, y: g.z0.y + dy };
      const c = clampPan(raw, g.z0.s);
      pan = c;
      // Past the side edge the drag carries on into the neighbouring picture, like a swipe.
      const over = raw.x - c.x;
      const end = (over > 0 && prevId === null) || (over < 0 && nextId === null);
      dragX = end ? over / 3 : over;
      const now = performance.now();
      trail.push({ t: now, x: e.clientX, y: e.clientY });
      while (trail.length > 2 && now - trail[0].t > 90) trail.shift();
    } else if (g.mode === 'swipe') {
      // Rubber-band at the ends of the list.
      const end = (dx > 0 && prevId === null) || (dx < 0 && nextId === null);
      dragX = end ? dx / 3 : dx;
    } else if (g.mode === 'dismiss') dragY = Math.max(0, dy);
    else if (g.mode === 'info') dragY = Math.min(0, dy);
  }
  /** Finish a sideways drag of the strip: go to the neighbour or spring back. */
  function settleStrip(dt: number) {
    const v = dragX / dt;
    const far = Math.abs(dragX) > stageW * 0.2 || Math.abs(v) > 0.5;
    if (far && dragX < 0 && nextId !== null) slide(1);
    else if (far && dragX > 0 && prevId !== null) slide(-1);
    else dragX = 0;
  }
  function up(e: PointerEvent) {
    if (!pts.has(e.pointerId)) return;
    pts.delete(e.pointerId);
    if (!g) return;
    const cur = g;
    if (cur.mode === 'pinch') {
      // Back inside the limits; close to "fit" or 100% snaps onto it.
      const from = { ...view };
      loose = false;
      const s = clampN(freeS, sMin, sMax);
      if (Math.abs(s - 1) < 0.06) setView('fit', 1, { x: 0, y: 0 });
      else if (s100 && Math.abs(s / s100 - 1) < 0.03) mode = 'one';
      else freeS = s;
      glide(from);
      if (pts.size === 0) g = null;
      else {
        // One finger left: continue as a pan from here.
        const [p] = [...pts.values()];
        trail = [];
        g = { mode: 'pan', x0: p.x, y0: p.y, t0: Date.now(), z0: { ...target }, d0: 0, m0: { x: 0, y: 0 }, moved: true, mouse: false };
      }
      return;
    }
    g = null;
    grabbing = false;
    stripAnim = true;
    const dt = Math.max(1, Date.now() - cur.t0);
    if (cur.mode === 'swipe') return settleStrip(dt);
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
    if (cur.mode === 'pan') {
      if (dragX) return settleStrip(dt);
      // A flick keeps the picture gliding for a moment (touch only).
      if (!cur.mouse && trail.length > 1) {
        const a0 = trail[0];
        const a1 = trail[trail.length - 1];
        const span = Math.max(1, a1.t - a0.t);
        const vx = (a1.x - a0.x) / span;
        const vy = (a1.y - a0.y) / span;
        if (performance.now() - a1.t < 60 && Math.hypot(vx, vy) > 0.25) scrollBy(-vx * 260, -vy * 260, 420);
      }
      return;
    }
    // A tap: double-tap zooms; a single tap toggles the controls. The mouse uses dblclick instead.
    if (!cur.moved && !cur.mouse) {
      const now = Date.now();
      if (now - lastTap.t < 300 && Math.hypot(e.clientX - lastTap.x, e.clientY - lastTap.y) < 40) {
        clearTimeout(tapTimer);
        lastTap.t = 0;
        toggleZoom(e.clientX, e.clientY, true);
        return;
      }
      lastTap = { t: now, x: e.clientX, y: e.clientY };
      tapTimer = setTimeout(() => (chromeOn = !chromeOn), 280);
    }
  }
  function dblclick(e: MouseEvent) {
    if (ui.touch || (e.target as HTMLElement).closest('button, video, a, .zoombar, .notice')) return;
    toggleZoom(e.clientX, e.clientY, false);
  }
  // Animate the strip to the neighbour, then switch.
  let sliding = false;
  function slide(d: number) {
    if (sliding) return;
    sliding = true;
    stripAnim = true;
    dragX = -d * (stageW + 24);
    setTimeout(() => {
      stripAnim = false;
      step(d);
      dragX = 0;
      sliding = false;
    }, 220);
  }

  // Mouse: the on-picture controls fade out when the pointer rests.
  let idle = $state(false);
  let overBar = false;
  let idleTimer: ReturnType<typeof setTimeout>;
  function poke() {
    idle = false;
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => (idle = !overBar), 2600);
  }
  $effect(() => {
    poke();
    return () => {
      clearTimeout(idleTimer);
      clearTimeout(tapTimer);
      cancelAnimationFrame(raf);
    };
  });

  function onkey(e: KeyboardEvent) {
    const t = e.target as HTMLElement;
    if (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || sheet || plan || naming) return;
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const k = e.key.length === 1 ? e.key.toLowerCase() : e.key;
    if (panoOn && pano?.key(k)) return e.preventDefault();
    const { my } = limits(target.s);
    const pageY = stageH * 0.85;
    if (k === 'Escape') {
      if (mode !== 'fit' && zoomable) setMode('fit');
      else close();
    } else if (k === 'ArrowLeft') go(-1);
    else if (k === 'ArrowRight') go(1);
    else if (k === 'ArrowUp' && my) scrollBy(0, -stageH * 0.25);
    else if (k === 'ArrowDown' && my) scrollBy(0, stageH * 0.25);
    else if ((k === 'PageDown' || k === ' ') && my) scrollBy(0, e.shiftKey ? -pageY : pageY, 220);
    else if (k === 'PageUp' && my) scrollBy(0, -pageY, 220);
    else if (k === 'Home' && my) setView(mode, target.s, { x: target.x, y: TOP }, true);
    else if (k === 'End' && my) setView(mode, target.s, { x: target.x, y: -TOP }, true);
    else if (k === 'z') {
      if (mode === 'one' || (!s100 && mode !== 'fit')) setMode('fit');
      else if (s100) setMode('one');
      else zoomAt(2.5, 0, 0, true);
    } else if (k === 'x') setMode(mode === 'fill' ? 'fit' : 'fill');
    else if (k === 'i') toggleInfo();
    else if (k === 's') a && setFavorite(!a.favorite);
    else if (/^[0-5]$/.test(k)) setRating(Number(k));
    else if (k === 'f') document.fullscreenElement ? document.exitFullscreen() : document.documentElement.requestFullscreen?.();
    else if (k === '+' || k === '=') zoomAt(target.s * 1.4, 0, 0, 160);
    else if (k === '-') zoomAt(target.s / 1.4, 0, 0, 160);
    else if (k === 't') sheet = 'tags';
    else if (k === 'e' && editable) editing = true;
    else if (k === 'r' && editable) turn(e.shiftKey ? 3 : 1);
    else if (k === 'p') play();
    else if (k === 'Delete') remove();
    else if (k === 'h') hide(!a?.hidden);
    else return;
    e.preventDefault();
  }
  function toggleInfo() {
    infoOpen = !infoOpen;
    if (!ui.compact) localStorage.setItem('alight.viewerInfo', String(infoOpen));
  }

  // ---- switching pictures ----
  // Runs before the DOM updates, so a new picture never shows a frame with the previous one's state.
  // (Declared last: it runs right away and touches the state above.)
  $effect.pre(() => {
    const cur = viewer.id;
    if (cur === null) return;
    untrack(() => {
      detail = null;
      error = '';
      editing = false;
      playLive = false;
      flat = false;
      asPano = false;
      sharp = false;
      showRaw = null;
      fullOk = false;
      fade = false;
      imgErr = false;
      retry = 0;
      phSize = null;
      vidSize = null;
      hi = 'none';
      vid = { ...VID0 };
      liveStep = 0;
      phErr = false;
      born = performance.now();
      stopTween();
      loose = false;
      if (!lock) setView('fit', 1, { x: 0, y: 0 });
      else if (mode === 'fill') pan = { x: 0, y: TOP };
      auto = true;
      api
        .asset(cur)
        .then((d) => {
          if (viewer.id === cur) {
            detail = d;
            notes = (d.asset.notes as string) ?? '';
          }
        })
        .catch((e) => viewer.id === cur && (error = String(e)));
    });
  });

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
  /** "Canon" + "Canon EOS R5" reads better as just the model. */
  function camName(a: Record<string, any>) {
    const make = (a.make ?? '').trim();
    const model = (a.model ?? '').trim();
    if (!make || model.toLowerCase().startsWith(make.toLowerCase().split(' ')[0])) return model || make;
    return `${make} ${model}`.trim();
  }
  const fileFacts = $derived.by(() => {
    if (!a || !primary) return '';
    const out: string[] = [];
    const d = metaSize;
    if (d) out.push(`${d.w} × ${d.h}`, `${((d.w * d.h) / 1e6).toFixed(1)} MP`);
    out.push(fmtBytes(primary.size));
    if (a.duration_ms) out.push(fmtDuration(a.duration_ms));
    return out.join(' · ');
  });
  const stripStyle = $derived(`transform: translate3d(${dragX}px, ${Math.max(0, dragY)}px, 0) scale(${dragY > 0 ? 1 - Math.min(0.25, dragY / 1500) : 1})`);
  const bgOpacity = $derived(dragY > 0 ? Math.max(0.2, 1 - dragY / 400) : 1);
  const boxStyle = $derived(`width:${box.w}px;height:${box.h}px;transform:translate3d(${box.x}px,${box.y}px,0)`);
  const barShown = $derived(zoomable && !ui.compact && chromeOn && (ui.touch || !idle));
</script>

<svelte:window onkeydown={onkey} />

{#snippet side(nid: number, dir: number)}
  {@const b = natOf.has(nid) ? fitBox(natOf.get(nid)!, natOf.get(nid)!.w) : null}
  <div class="slide" style:transform="translateX(calc({dir * 100}% + {dir * 24}px))">
    <img src={viewUrl(nid)} alt="" draggable="false" style:width={b ? `${b.w}px` : null} style:height={b ? `${b.h}px` : null} onload={(e) => sideLoaded(nid, e)} />
  </div>
{/snippet}

<div class="viewer" class:compact={ui.compact} class:chromeoff={!chromeOn} class:info={infoOpen && !ui.compact} class:idle={idle && !ui.touch} role="dialog" aria-modal="true" aria-label="查看">
  <div class="bg" style:opacity={bgOpacity}></div>

  <div
    class="stage"
    class:pannable={canPan && zoomable}
    class:grabbing
    bind:this={stage}
    bind:clientWidth={stageW}
    bind:clientHeight={stageH}
    onpointerdown={down}
    onpointermove={move}
    onpointerup={up}
    onpointercancel={up}
    {onwheel}
    ondblclick={dblclick}
    role="presentation"
  >
    <div class="strip" class:anim={stripAnim} style={stripStyle}>
      {#if prevId !== null}{@render side(prevId, -1)}{/if}
      <div class="slide cur">
        {#key id}
          {#if error}
            <div class="notice"><ImageOff size={30} /><b>读取失败</b><p>{error}</p></div>
          {:else if offline}
            <div class="offline">
              <img src={thumbUrl(id)} alt="" />
              <p><HardDriveDownload size={18} /> 文件所在的硬盘{primary?.volume_label ? `「${primary.volume_label}」` : ''}没有连接，只能看缩略图。</p>
            </div>
          {:else if motionFile}
            {#if vid.failed}
              <div class="notice">
                <VideoOff size={30} />
                <b>这个视频无法在浏览器里播放</b>
                <p>{vid.status?.error ? `${vid.status.error}。` : motionFile.stream_url ? '转码没有成功。' : '浏览器不支持它的编码格式（常见于 HEVC、ProRes）。'}可以下载原文件，用本地播放器打开。</p>
                <div class="nrow">
                  {#if motionFile.stream_url}<button onclick={retryVideo}><RotateCw size={15} />重新转码</button>{/if}
                  <button onclick={() => download(motionFile)}><Download size={15} />下载原文件</button>
                </div>
              </div>
            {:else if waitingForFile}
              <div class="media" style={boxStyle}><img class="ph" src={thumbUrl(id)} alt="" draggable="false" onload={phLoaded} /></div>
              <div class="badge glass"><LoaderCircle size={14} class="spin" />正在转码{streamPct !== null ? ` ${streamPct}%` : ''}，这个浏览器要等转完才能播放</div>
            {:else}
              <!-- svelte-ignore a11y_media_has_caption -->
              <video class="media" class:under={panoOn} bind:this={videoEl} style={boxStyle} src={videoSrc} controls={!panoOn} autoplay playsinline poster={thumbUrl(id)}
                onloadedmetadata={videoMeta} onerror={videoError}></video>
              {#if panoOn && videoEl}
                {#key videoSrc}
                  <PanoView bind:this={pano} kind={panoKind ?? 'equirect'} video={videoEl} calibration={metaValue('Parameters')} camera={a?.model ?? ''} ontap={() => ui.touch && (chromeOn = !chromeOn)} onfail={panoFailed} />
                {/key}
              {/if}
              {#if useStream && vid.status?.state === 'running'}
                <div class="badge glass"><LoaderCircle size={14} class="spin" />正在转码{streamPct !== null ? ` ${streamPct}%` : ''}，完成前不能拖动进度</div>
              {/if}
            {/if}
          {:else if panoOn && primary}
            <PanoView bind:this={pano} kind={panoKind ?? 'equirect'} src={primary.ext === 'insp' ? fileUrl(primary.id) : viewUrl(id)} calibration={metaValue('Parameters')} camera={a?.model ?? ''} ontap={() => ui.touch && (chromeOn = !chromeOn)} onfail={panoFailed} />
          {:else}
            <div class="media" style={boxStyle}>
              {#if !fullOk && !phErr}
                <img class="ph" src={thumbUrl(id)} alt="" draggable="false" onload={phLoaded} onerror={() => (phErr = true)} />
              {/if}
              {#if liveVideo && playLive}
                <!-- svelte-ignore a11y_media_has_caption -->
                <video src={liveSrc} autoplay playsinline onended={() => (playLive = false)} onerror={liveError}></video>
              {:else if !imgErr}
                <img class="full" class:ok={fullOk} class:fade src={src} alt={primary?.name ?? ''} draggable="false" onload={fullLoaded} onerror={() => (imgErr = true)} />
                {#if framed}
                  {@const [x0, y0, x1, y1] = framed.rect}
                  <span class="frame" style:left="{x0 * 100}%" style:top="{y0 * 100}%" style:width="{(x1 - x0) * 100}%" style:height="{(y1 - y0) * 100}%"></span>
                {/if}
              {/if}
            </div>
            {#if imgErr}
              <div class="notice over">
                <ImageOff size={30} />
                <b>无法显示这张图片</b>
                <p>{a?.thumb_error ?? '文件可能已损坏，或者是暂时不支持预览的格式。'}</p>
                <div class="nrow">
                  <button onclick={() => ((imgErr = false), retry++)}><RotateCw size={15} />重试</button>
                  {#if primary}<button onclick={() => download(primary)}><Download size={15} />下载原文件</button>{/if}
                </div>
              </div>
            {/if}
          {/if}
        {/key}
      </div>
      {#if nextId !== null}{@render side(nextId, 1)}{/if}
    </div>

    <!-- Inside a 360° picture a swipe turns the view, so phones get the arrows too. -->
    {#if !ui.compact || (panoOn && chromeOn)}
      {#if prevId !== null}<button class="nav prev" onclick={() => go(-1)} title="上一张 (←)"><ChevronLeft size={28} /></button>{/if}
      {#if nextId !== null}<button class="nav next" onclick={() => go(1)} title="下一张 (→)"><ChevronRight size={28} /></button>{/if}
    {/if}

    {#if zoomable && !ui.compact}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div class="zoombar glass" class:show={barShown} onpointerenter={() => (overBar = true)} onpointerleave={() => ((overBar = false), poke())}>
        <div class="seg" role="group" aria-label="缩放方式">
          <button class:on={mode === 'fit'} onclick={() => setMode('fit')} title="完整显示整张照片 (Z)">适应</button>
          <button class:on={mode === 'fill'} onclick={() => setMode('fill')} disabled={sFill < 1.02} title="铺满屏幕：长图从上往下看，全景从左往右看，滚轮滚动 (X)">填满</button>
          <button class:on={mode === 'one'} onclick={() => setMode('one')} disabled={!s100} title="实际像素，1 个图像像素对应 1 个屏幕像素 (Z)">100%</button>
        </div>
        <span class="sep"></span>
        <button class="zb" onclick={() => zoomAt(target.s / 1.25, 0, 0, 160)} disabled={view.s <= sMin * 1.001} title="缩小 (-)" aria-label="缩小"><Minus size={16} /></button>
        <span class="pct tnum" title={reduced && hi === 'failed' ? '这种格式只能显示缩小的预览图，百分比按预览图计算' : '当前缩放比例'}>
          {#if hi === 'loading'}<LoaderCircle size={13} class="spin" />{/if}{pct !== null ? `${pct}%` : '…'}
        </span>
        <button class="zb" onclick={() => zoomAt(target.s * 1.25, 0, 0, 160)} disabled={view.s >= sMax * 0.999} title="放大 (+)" aria-label="放大"><Plus size={16} /></button>
        <span class="sep"></span>
        <button class="zb" class:on={lock} onclick={toggleLock} title={lock ? '已锁定：切换照片时保持当前的缩放方式和位置，点击取消' : '锁定缩放：切换照片时保持当前的缩放方式和位置（逐张对比细节时有用）'} aria-label="锁定缩放" aria-pressed={lock}>
          {#if lock}<Lock size={15} />{:else}<LockOpen size={15} />{/if}
        </button>
      </div>
      {#if reduced && hi === 'failed' && mode !== 'fit'}
        <div class="badge glass low">当前格式只有预览图，查看更多细节请下载原文件</div>
      {/if}
    {/if}
  </div>

  <header class="bar">
    <button class="icon" onclick={close} title="关闭 (Esc)" aria-label="关闭">{#if ui.compact}<ArrowLeft size={22} />{:else}<X size={22} />{/if}</button>
    <div class="when">
      {#if a}
        <b>{fmtTaken(a.taken_at_local)}</b>
        <span>{[fmtClock(a.taken_at_local, a.tz_offset_min), viewer.count > 1 ? `${viewer.index + 1} / ${viewer.count.toLocaleString()}` : ''].filter(Boolean).join(' · ')}</span>
      {/if}
    </div>
    <span class="grow"></span>
    {#if panoKind || maybePano}
      {#if lensPair && proxy && panoOn}
        <button class="livebtn" class:on={sharp} onclick={toggleSharp} title="相机自带的预览视频打开快但不清晰；高清要先把两个镜头的原画拼到一起">高清</button>
      {/if}
      <button class="livebtn" class:on={panoOn} onclick={togglePano} title={panoOn ? '改看平面画面' : '360° 环视'}><Rotate3d size={14} />360°</button>
    {/if}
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
        <button class="icon" onclick={() => (editing = true)} disabled={!editable} title="旋转和裁剪 (E)"><Crop size={18} /></button>
        <button class="icon" onclick={remove} title="删除：移进隔离区，可以撤销 (Del)"><Trash size={19} /></button>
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
      <button onclick={remove}><Trash size={22} /><span>删除</span></button>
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
          {#each a.tags ?? [] as t (t.id)}<button class="chip on" onclick={() => showTag(t)} title="查看带这个标签的所有照片">#{t.name}</button>{/each}
          <button class="chip" onclick={() => (sheet = 'tags')}><Plus size={13} />{a.tags?.length ? '编辑标签' : '添加标签'}</button>
        </div>
        {#if a.albums?.length}
          <div class="tags">
            {#each a.albums as al (al.id)}<button class="chip" onclick={() => showAlbum(al)} title="打开这个相册"><BookImage size={13} />{al.name}</button>{/each}
          </div>
        {/if}

        {#if a.smart?.faces.length}
          <div class="faces">
            {#each a.smart.faces as f (f.id)}
              <div class="face" role="group" onpointerenter={(e) => e.pointerType === 'mouse' && (framed = f)} onpointerleave={() => (framed = null)}>
                <button class="who" onclick={() => (f.person ? showPerson(f.person) : (naming = f))} title={f.person ? '查看有这个人的所有照片' : '这是谁？'}>
                  <img src={faceUrl(f.id)} alt="" />
                </button>
                <button class="name" class:muted={!f.name} onclick={() => (naming = f)} title="改名字，或者改成别人">{f.name || (f.person ? '添加名字' : '这是谁？')}</button>
              </div>
            {/each}
          </div>
        {/if}
        {#if a.smart?.similar}
          <div class="tags"><button class="chip" onclick={showSimilar}><ScanSearch size={13} />找相似的照片</button></div>
        {/if}

        <ul class="facts">
          <li>
            <Calendar size={18} />
            <div>
              {#if day}
                <div><button class="jump" onclick={showDay} title="跳到时间轴上的这一天">{fmtTaken(a.taken_at_local)}<ArrowUpRight size={13} /></button> <span class="clock">{fmtClock(a.taken_at_local, a.tz_offset_min)}</span>{@render pencil('修改拍摄时间')}</div>
              {:else}
                <div>时间未知{@render pencil('设置拍摄时间')}</div>
              {/if}
              <div class="muted small" class:warn={a.date_confidence === 0}>来源：{dateSourceLabel[a.date_source] ?? a.date_source ?? '无'}</div>
            </div>
          </li>
          {#if a.make || a.model || a.lens}
            <li>
              <Camera size={18} />
              <div>
                {#if a.model}
                  <div><button class="jump" onclick={() => showSame('model', a.model)} title="查看这台设备拍的所有照片">{camName(a)}<ArrowUpRight size={13} /></button></div>
                {:else if a.make}
                  <div>{a.make}</div>
                {/if}
                {#if a.lens}<div class="small"><button class="jump muted" onclick={() => showSame('lens', a.lens)} title="查看这支镜头拍的所有照片">{a.lens}<ArrowUpRight size={12} /></button></div>{/if}
                {#if exposure(a)}<div class="muted small">{exposure(a)}</div>{/if}
              </div>
            </li>
          {/if}
          {#if primary}
            <li>
              <FileIcon size={18} />
              <div>
                <div class="name">{primary.name}</div>
                <div class="muted small">{fileFacts}</div>
                {#if a.picture_edit}<div class="muted small">旋转或裁剪过 <button class="jump" onclick={() => (editing = true)} disabled={!editable}>查看或恢复</button></div>{/if}
              </div>
            </li>
          {/if}
          {#if gps}
            <li>
              <MapPin size={18} />
              <div>
                {#if a.place}
                  <div>
                    {#if a.place.city}<button class="jump" onclick={() => showPlace('city')} title="查看在{a.place.city}拍的所有照片">{a.place.city}<ArrowUpRight size={13} /></button>{/if}
                    {#if a.place.district}{' '}<button class="jump" onclick={() => showPlace('district')} title="查看在{a.place.district}拍的所有照片">{a.place.district}<ArrowUpRight size={13} /></button>{/if}
                  </div>
                  <div class="muted small">{[a.place.state, a.place.country].filter(Boolean).join('，')}</div>
                {/if}
                <button class="jump" class:muted={a.place} class:small={a.place} onclick={showMap} title="在地图上查看这一带的照片">{gps.lat.toFixed(5)}, {gps.lon.toFixed(5)}<ArrowUpRight size={13} /></button>
                {@render pencil('修改位置')}
                {#if a.edited?.location}<div class="muted small">位置来源：手动修改</div>{/if}
              </div>
            </li>
          {:else}
            <li><MapPin size={18} /><div><button class="jump muted" onclick={() => (sheet = 'edit')}>添加位置</button></div></li>
          {/if}
        </ul>
        {#if a.smart?.text}
          <h4 class="texthead">图中文字<button class="link" onclick={() => copyText(a.smart.text, '文字')}><Copy size={13} />复制</button></h4>
          <div class="ocr" class:open={textOpen}>{a.smart.text}</div>
          {#if a.smart.text.split('\n').length > 6 || a.smart.text.length > 200}<button class="link small" onclick={() => (textOpen = !textOpen)}>{textOpen ? '收起' : '显示全部'}</button>{/if}
        {/if}
      {/if}

      <!-- Outside the block above, which is rebuilt for every photo: the map is kept and only moves. -->
      <MiniMap place={gps} onopen={showMap} />

      {#if a}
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

{#snippet pencil(label: string)}
  <button class="pen" onclick={() => (sheet = 'edit')} title={label} aria-label={label}><Pencil size={13} /></button>
{/snippet}

{#if editing && a}
  <PictureEditor id={a.id} edit={a.picture_edit as PictureEdit | null} onclose={(c) => ((editing = false), c && pictureChanged(id))} />
{/if}
{#if plan}<OpDialog {plan} onclose={planClosed} />{/if}
{#if naming}
  <PersonSheet face={naming} onclose={(c) => ((naming = null), c && reloadDetail())} />
{/if}
{#if sheet === 'tags' && a}
  <TagSheet ids={[a.id]} current={a.tags ?? []} onclose={(c) => ((sheet = null), c && reloadDetail())} />
{:else if sheet === 'album' && a}
  <AlbumSheet ids={[a.id]} onclose={(c) => ((sheet = null), c && reloadDetail())} />
{:else if sheet === 'edit' && a}
  <EditSheet ids={[a.id]} onclose={(c) => ((sheet = null), c && (saved(), reloadDetail()))} />
{:else if sheet === 'more'}
  <Sheet title="更多" onclose={() => (sheet = null)} width={420}>
    <div class="menu">
      {#if zoomable && ui.compact}
        <div class="mseg">
          <button class:on={mode === 'fit'} onclick={() => ((sheet = null), setMode('fit'))}>适应屏幕</button>
          <button class:on={mode === 'fill'} disabled={sFill < 1.02} onclick={() => ((sheet = null), setMode('fill'))}>填满屏幕</button>
          <button class:on={mode === 'one'} disabled={!s100} onclick={() => ((sheet = null), setMode('one'))}>100%</button>
        </div>
      {/if}
      <button onclick={play}><Presentation size={18} />从这里开始播放幻灯片</button>
      {#if editable}
        <button onclick={() => ((sheet = null), (editing = true))}><Crop size={18} />旋转和裁剪…</button>
        <button onclick={() => ((sheet = null), turn(1))}><RotateSquare size={18} />向右转 90°</button>
      {/if}
      {#if a?.picture_edit && editable}<button onclick={() => ((sheet = null), downloadEdited())}><ImageDown size={18} />下载修改后的图片</button>{/if}
      {#if primary}
        <button onclick={() => ((sheet = null), download(primary))}><Download size={18} />下载原文件</button>
        <button onclick={() => ((sheet = null), copyText(primary.path, '路径'))}><Copy size={18} />复制文件路径</button>
        <button onclick={() => ((sheet = null), showFolder(primary))}><FolderOpen size={18} />在文件夹中显示</button>
      {/if}
      {#if day}<button onclick={() => ((sheet = null), showDay())}><Calendar size={18} />在时间轴上看这一天</button>{/if}
      {#if gps}<button onclick={() => ((sheet = null), showMap())}><MapPin size={18} />在地图上查看</button>{/if}
      <button onclick={() => (sheet = 'edit')}><CalendarClock size={18} />修改时间和位置…</button>
      <button onclick={() => (sheet = 'album')}><BookImage size={18} />加入相册…</button>
      {#if a}<button onclick={() => hide(!a.hidden)}>{#if a.hidden}<Eye size={18} />恢复显示{:else}<EyeOff size={18} />隐藏（不再出现在时间轴、地图和搜索里）{/if}</button>{/if}
    </div>
  </Sheet>
{/if}

<style>
  .viewer { position: fixed; inset: 0; z-index: 200; display: flex; color: #fff; --vbar: 60px; animation: fade-in .15s; }
  .bg { position: absolute; inset: 0; background: #000; }
  .stage { position: relative; flex: 1; min-width: 0; overflow: hidden; touch-action: none; user-select: none; -webkit-user-select: none; }
  .strip { position: absolute; inset: 0; will-change: transform; }
  .strip.anim { transition: transform .22s var(--ease); }
  /* minmax(0, 1fr): the cell is exactly the stage, so percentages inside it never grow the track. */
  .slide { position: absolute; inset: 0; display: grid; grid-template: minmax(0, 1fr) / minmax(0, 1fr); place-items: center; }
  .slide > img { max-width: 100%; max-height: 100%; object-fit: contain; display: block; }
  /* The current picture: sized and placed in pixels by the script. */
  .media { position: absolute; left: 0; top: 0; will-change: transform; display: block; }
  .media img, .media video { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; display: block; }
  .media img.ph { filter: blur(8px); }
  .media img.full { opacity: 0; }
  .media img.full.fade { transition: opacity .2s; }
  .media img.full.ok { opacity: 1; }
  /* Still playing, only not visible: the 360° view draws its frames. */
  video.media.under { opacity: 0; pointer-events: none; }
  video.media { object-fit: contain; background: #000; }
  .stage.pannable { cursor: grab; }
  .stage.grabbing { cursor: grabbing; }
  .notice { max-width: 420px; padding: 24px; text-align: center; color: #ddd; display: flex; flex-direction: column; align-items: center; gap: 8px; }
  .notice.over { position: relative; z-index: 1; background: rgba(0,0,0,.55); border-radius: 16px; backdrop-filter: blur(8px); }
  .notice b { font-size: 16px; color: #fff; }
  .notice p { margin: 0; font-size: 13px; line-height: 1.6; color: #bbb; }
  .nrow { display: flex; gap: 8px; margin-top: 8px; flex-wrap: wrap; justify-content: center; }
  .nrow button { background: rgba(255,255,255,.12); border-color: transparent; color: #fff; }
  .nrow button:hover:not(:disabled) { background: rgba(255,255,255,.2); }
  .badge { position: absolute; left: 50%; translate: -50% 0; top: calc(var(--vbar) + 8px); z-index: 2; display: flex; align-items: center; gap: 6px;
    padding: 6px 12px; border-radius: 999px; font-size: 12.5px; color: #fff; white-space: nowrap; pointer-events: none;
    --glass: rgba(24,24,26,.72); --glass-line: rgba(255,255,255,.12); max-width: calc(100% - 24px); overflow: hidden; text-overflow: ellipsis; }
  .badge.low { top: auto; bottom: 70px; }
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
  .idle .stage .nav { opacity: 0; }
  .nav:hover:not(:disabled) { background: rgba(0,0,0,.6); }
  .prev { left: 16px; } .next { right: 16px; }

  /* Zoom controls: bottom centre, shown while the mouse is moving. */
  .zoombar { position: absolute; left: 50%; bottom: 18px; translate: -50% 0; z-index: 3; display: flex; align-items: center; gap: 2px; padding: 4px;
    border-radius: 999px; color: #fff; --glass: rgba(24,24,26,.72); --glass-line: rgba(255,255,255,.12);
    opacity: 0; pointer-events: none; transition: opacity .2s; cursor: default; }
  .zoombar.show { opacity: 1; pointer-events: auto; }
  .zoombar button { background: transparent; border: 0; color: #fff; height: 30px; border-radius: 999px; font-size: 13px; }
  .zoombar button:hover:not(:disabled) { background: rgba(255,255,255,.14); }
  .zoombar button:disabled { opacity: .35; }
  .seg { display: flex; gap: 2px; }
  .seg button { padding: 0 12px; }
  .seg button.on { background: #fff; color: #000; font-weight: 600; }
  .zb { width: 30px; padding: 0; }
  .zb.on { background: var(--accent) !important; color: var(--accent-text) !important; }
  .pct { min-width: 52px; text-align: center; font-size: 13px; display: inline-flex; align-items: center; justify-content: center; gap: 4px; }
  .sep { width: 1px; height: 16px; background: rgba(255,255,255,.18); margin: 0 4px; }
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
  .frame { position: absolute; border: 2px solid #fff; border-radius: 8px; box-shadow: 0 0 0 1px rgba(0, 0, 0, .5), inset 0 0 0 1px rgba(0, 0, 0, .3); pointer-events: none; z-index: 2; }
  .faces { display: flex; flex-wrap: wrap; gap: 10px; margin: 12px 0; }
  .face { width: 60px; display: flex; flex-direction: column; align-items: center; gap: 4px; }
  .who { padding: 0; border: 0; border-radius: 50%; background: var(--panel-2); width: 52px; height: 52px; overflow: hidden; }
  .who img { width: 100%; height: 100%; object-fit: cover; display: block; }
  .face .name { display: block; max-width: 100%; padding: 0 2px; border: 0; background: none; font-size: 12px; overflow: hidden; text-overflow: ellipsis; }
  .face .name:hover { background: none; color: var(--accent); }
  .texthead { display: flex; align-items: center; justify-content: space-between; }
  .texthead .link { font-size: 12.5px; gap: 4px; padding: 0; font-weight: 400; }
  .ocr { white-space: pre-wrap; word-break: break-word; font-size: 13px; line-height: 1.6; user-select: text; max-height: 9.6em; overflow: hidden; }
  .ocr.open { max-height: none; }
  .facts { list-style: none; padding: 0; margin: 16px 0 0; display: flex; flex-direction: column; gap: 16px; }
  .facts li { display: flex; gap: 14px; align-items: flex-start; }
  .facts li > :global(svg) { color: var(--muted); flex: none; margin-top: 2px; }
  .facts .name { word-break: break-all; }
  .facts li > div { min-width: 0; }
  /* Facts that lead somewhere (that day, same camera, the place): quiet dotted underline, accent on hover. */
  .jump { display: inline; background: none; border: 0; border-radius: 4px; padding: 0; color: inherit; font-size: inherit; text-align: left; white-space: normal;
    text-decoration: underline dotted var(--faint); text-underline-offset: 4px; }
  .pen { display: inline-flex; width: 24px; height: 24px; padding: 0; margin: -5px 0 -5px 4px; border: 0; background: none; color: var(--muted); vertical-align: middle; }
  .pen:hover { color: var(--accent); }
  :global(.compact) .pen { width: 36px; height: 36px; margin: -10px 0 -10px 4px; }
  .jump.muted { color: var(--muted); }
  .jump:hover:not(:disabled) { background: none; color: var(--accent); text-decoration-style: solid; text-decoration-color: currentColor; }
  .jump:active:not(:disabled) { transform: none; }
  .jump :global(svg) { display: inline; vertical-align: -1px; margin-left: 2px; opacity: .5; }
  .jump:hover :global(svg) { opacity: 1; }
  .clock { color: var(--muted); white-space: nowrap; }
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
  .mseg { display: flex; gap: 6px; padding: 0 0 10px; }
  .menu .mseg button { flex: 1; justify-content: center; height: 40px; background: var(--panel-2); border-radius: 10px; font-size: 14px; }
  .menu .mseg button.on { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
  .menu button { justify-content: flex-start; gap: 12px; height: 48px; background: none; border: 0; font-size: 15px; }
</style>

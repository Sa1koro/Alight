<script lang="ts">
  // Full-screen slideshow. Photos cross-fade after a set time, videos play to their end.
  import { onDestroy, untrack } from 'svelte';
  import { api, thumbUrl, viewUrl, fileUrl, type AssetDetail } from './api';
  import { order, stopSlideshow, type Show } from './slideshow-state.svelte';
  import { stored, save, toast, ui } from './ui.svelte';
  import X from '@lucide/svelte/icons/x';
  import Play from '@lucide/svelte/icons/play';
  import Pause from '@lucide/svelte/icons/pause';
  import SkipBack from '@lucide/svelte/icons/skip-back';
  import SkipForward from '@lucide/svelte/icons/skip-forward';
  import Shuffle from '@lucide/svelte/icons/shuffle';
  import Volume from '@lucide/svelte/icons/volume-2';
  import VolumeOff from '@lucide/svelte/icons/volume-x';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';

  let { show }: { show: Show } = $props();

  type Slide = { id: number; n: number; detail: AssetDetail | null; video: string | null; src: string };
  let secs = $state<number>(stored('slideSecs', 5));
  let shuffle = $state<boolean>(stored('slideShuffle', false));
  let sound = $state<boolean>(stored('slideSound', true));
  let playing = $state(true);
  /** On screen, and underneath it the one that fades away. */
  let shown = $state.raw<Slide[]>([]);
  const cur = $derived(shown.at(-1));
  let videoEl = $state<HTMLVideoElement>();

  // What was played (to go back), and what comes next.
  let past: number[] = [];
  let at = -1;
  // svelte-ignore state_referenced_locally
  let source = order(show, shuffle, show.start);
  // svelte-ignore state_referenced_locally
  if (shuffle && show.start !== undefined) past.push(show.start);
  let ready: { index: number; slide: Promise<Slide> } | null = null;
  let turn = 0;
  let count = 0;
  let misses = 0;

  async function idAt(i: number): Promise<number | null> {
    while (past.length <= i) {
      const r = await source.next();
      if (r.done) return null;
      past.push(r.value);
    }
    return past[i];
  }
  /** Everything needed to put it on screen: the picture is decoded before it appears. */
  async function load(i: number): Promise<Slide> {
    const id = await idAt(i);
    if (id === null) throw new Error('empty');
    const detail = await api.asset(id);
    const f = detail.files.find((x) => x.role === 'proxy') ?? detail.files.find((x) => x.role === 'primary') ?? detail.files[0];
    const motion = !!f && ['video', 'insta_video', 'insta_proxy'].includes(f.media_class) && f.online;
    const slide: Slide = { id, n: ++count, detail, video: null, src: f?.online ? viewUrl(id) : thumbUrl(id) };
    if (motion) {
      slide.video = f.playable === false && f.stream_url ? f.stream_url : fileUrl(f.id);
      slide.src = thumbUrl(id);
    } else {
      const im = new Image();
      im.src = slide.src;
      await im.decode();
    }
    return slide;
  }
  const prepare = (i: number) => {
    if (ready?.index !== i) {
      const slide = load(i);
      slide.catch(() => {});
      ready = { index: i, slide };
    }
    return ready.slide;
  };

  async function go(i: number) {
    const my = ++turn;
    clearTimeout(timer);
    const back = i < at;
    if (i < 0) return;
    try {
      const slide = await prepare(i);
      if (my !== turn) return;
      misses = 0;
      at = i;
      shown = [...shown.slice(-1), slide];
      if (!slide.video) wait();
      else guard(slide);
      prepare(i + 1);
    } catch (e) {
      if (my !== turn) return;
      ready = null;
      if (e instanceof Error && e.message === 'empty') return end('没有可以播放的照片');
      // One bad file is passed over; a whole row of them means something else is wrong.
      if (++misses > 20) return end('这些照片暂时打不开，幻灯片已停止');
      at = i;
      go(back ? i - 1 : i + 1);
    }
  }
  function end(why: string) {
    toast(why, 'error');
    stopSlideshow();
  }
  let timer: ReturnType<typeof setTimeout>;
  function wait() {
    clearTimeout(timer);
    if (playing) timer = setTimeout(() => go(at + 1), secs * 1000);
  }
  /** A video that does not get going is passed over. */
  function guard(s: Slide) {
    clearTimeout(timer);
    timer = setTimeout(() => cur === s && playing && (videoEl?.currentTime ?? 0) < 0.05 && go(at + 1), 20000);
  }
  function started(e: Event) {
    const v = e.currentTarget as HTMLVideoElement;
    if (!playing) return v.pause();
    v.play().catch((err) => {
      // Sound needs a click in this page first: go on without it.
      if (err?.name === 'NotAllowedError') {
        sound = false;
        v.muted = true;
        v.play().catch(() => {});
      }
    });
  }
  function toggle() {
    playing = !playing;
    if (cur?.video) playing ? videoEl?.play().catch(() => {}) : videoEl?.pause();
    else playing ? wait() : clearTimeout(timer);
  }
  function setSecs(n: number) {
    secs = n;
    save('slideSecs', n);
    if (cur && !cur.video) wait();
  }
  function setShuffle(on: boolean) {
    shuffle = on;
    save('slideShuffle', on);
    // What is on screen stays; everything after it follows the new order.
    const id = past[at];
    source = order(show, on, show.ids ? id : undefined);
    past = past.slice(0, at + 1);
    ready = null;
    if (!on && show.ids) source.next().then(() => prepare(at + 1));
    else prepare(at + 1);
  }
  function setSound(on: boolean) {
    sound = on;
    save('slideSound', on);
  }

  // ---- controls fade out when nothing moves ----
  let idle = $state(false);
  let idleTimer: ReturnType<typeof setTimeout>;
  function poke() {
    idle = false;
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => (idle = true), 2600);
  }
  function tap(e: MouseEvent) {
    if ((e.target as HTMLElement).closest('button')) return;
    if (ui.touch && !idle) return void (idle = true);
    poke();
  }

  let wake: { release(): Promise<void> } | null = null;
  async function stayAwake() {
    // Not in every browser, and refused on battery saving: the show goes on regardless.
    wake = await (navigator as any).wakeLock?.request('screen').catch(() => null);
    if (gone) wake?.release();
  }
  let gone = false;
  $effect(() => {
    untrack(() => {
      go(0);
      poke();
      stayAwake();
    });
  });
  onDestroy(() => {
    gone = true;
    turn++;
    clearTimeout(timer);
    clearTimeout(idleTimer);
    wake?.release().catch(() => {});
    if (cur) show.onend?.(cur.id);
  });

  function onkey(e: KeyboardEvent) {
    // Nothing behind the slideshow listens while it runs.
    e.stopImmediatePropagation();
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const k = e.key.toLowerCase();
    if (k === 'escape' || k === 'p') stopSlideshow();
    else if (k === ' ') toggle();
    else if (k === 'arrowright') go(at + 1);
    else if (k === 'arrowleft') go(at - 1);
    else if (k === 'f') document.fullscreenElement ? document.exitFullscreen() : document.documentElement.requestFullscreen?.();
    else return;
    poke();
    e.preventDefault();
  }
  const caption = $derived.by(() => {
    const a = cur?.detail?.asset;
    if (!a) return '';
    const day = (a.taken_at_local as string | null)?.slice(0, 10);
    const when = day ? new Date(day + 'T00:00:00').toLocaleDateString('zh-CN', { year: 'numeric', month: 'long', day: 'numeric' }) : '';
    const where = a.place ? [a.place.city, a.place.district].filter(Boolean).join(' ') : '';
    return [when, where].filter(Boolean).join(' · ');
  });
</script>

<svelte:window onkeydowncapture={onkey} />
<svelte:document onvisibilitychange={() => document.visibilityState === 'visible' && stayAwake()} />

<!-- svelte-ignore a11y_click_events_have_key_events -->
<div class="show" class:idle onpointermove={(e) => e.pointerType === 'mouse' && poke()} onclick={tap} role="dialog" aria-modal="true" aria-label="幻灯片" tabindex="-1">
  {#each shown as s (s.n)}
    <div class="slide">
      <img class="glow" src={thumbUrl(s.id)} alt="" />
      {#if s.video}
        <!-- svelte-ignore a11y_media_has_caption -->
        {#if s === cur}
          <video bind:this={videoEl} src={s.video} poster={s.src} muted={!sound} playsinline onloadedmetadata={started} onended={() => go(at + 1)} onerror={() => go(at + 1)}></video>
        {:else}
          <img src={s.src} alt="" />
        {/if}
      {:else}
        <img src={s.src} alt="" />
      {/if}
    </div>
  {:else}
    <div class="loading"><LoaderCircle size={28} class="spin" /></div>
  {/each}

  {#if caption}<div class="caption">{caption}</div>{/if}
  <button class="icon close" onclick={stopSlideshow} title="结束 (Esc)" aria-label="结束"><X size={22} /></button>
  <div class="ctl glass" class:compact={ui.compact}>
    <button class="icon" onclick={() => go(at - 1)} title="上一张 (←)" aria-label="上一张"><SkipBack size={18} /></button>
    <button class="icon" onclick={toggle} title={playing ? '暂停 (空格)' : '继续 (空格)'} aria-label={playing ? '暂停' : '继续'}>
      {#if playing}<Pause size={20} fill="currentColor" />{:else}<Play size={20} fill="currentColor" />{/if}
    </button>
    <button class="icon" onclick={() => go(at + 1)} title="下一张 (→)" aria-label="下一张"><SkipForward size={18} /></button>
    <span class="sep"></span>
    {#each [3, 5, 10] as n}
      <button class="sec" class:on={secs === n} onclick={() => setSecs(n)} title="每张照片停留 {n} 秒">{n} 秒</button>
    {/each}
    <span class="sep"></span>
    <button class="icon" class:on={shuffle} onclick={() => setShuffle(!shuffle)} title={shuffle ? '随机播放：开' : '随机播放：关'} aria-label="随机播放" aria-pressed={shuffle}><Shuffle size={17} /></button>
    <button class="icon" onclick={() => setSound(!sound)} title={sound ? '关闭视频声音' : '打开视频声音'} aria-label={sound ? '关闭视频声音' : '打开视频声音'}>
      {#if sound}<Volume size={18} />{:else}<VolumeOff size={18} />{/if}
    </button>
  </div>
</div>

<style>
  .show { position: fixed; inset: 0; z-index: 280; background: #000; color: #fff; overflow: hidden; animation: fade-in .3s; outline: none; }
  .show.idle { cursor: none; }
  .slide { position: absolute; inset: 0; animation: appear .9s ease both; background: #000; overflow: hidden; }
  .slide > img, .slide > video { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; }
  .slide > img.glow { inset: -40px; width: calc(100% + 80px); height: calc(100% + 80px); object-fit: cover; filter: blur(36px) brightness(.38) saturate(1.2); }
  @keyframes appear { from { opacity: 0; } to { opacity: 1; } }
  @media (prefers-reduced-motion: reduce) { .slide { animation: none; } }
  .loading { position: absolute; inset: 0; display: grid; place-items: center; }
  .caption, .close, .ctl { position: absolute; transition: opacity .35s; }
  .caption { left: 24px; bottom: calc(24px + var(--sab)); font-size: 15px; text-shadow: 0 1px 6px rgba(0,0,0,.8); pointer-events: none; }
  .close { right: 16px; top: calc(14px + var(--sat)); color: #fff; background: rgba(0,0,0,.35); border-radius: 50%; width: 42px; height: 42px; }
  .ctl { left: 50%; bottom: calc(22px + var(--sab)); translate: -50% 0; display: flex; align-items: center; gap: 2px; padding: 5px 8px; border-radius: 999px;
    --glass: rgba(24,24,26,.72); --glass-line: rgba(255,255,255,.12); }
  .ctl.compact { bottom: calc(56px + var(--sab)); }
  .ctl .icon { color: #fff; border-radius: 50%; }
  .ctl .icon:hover, .close:hover { background: rgba(255,255,255,.14); }
  .ctl .icon.on { background: #fff; color: #000; }
  .sec { background: none; border: 0; color: #ccc; padding: 6px 8px; font-size: 12.5px; border-radius: 999px; white-space: nowrap; }
  .sec.on { color: #fff; background: rgba(255,255,255,.16); }
  .sep { width: 1px; height: 18px; background: rgba(255,255,255,.18); margin: 0 4px; }
  .idle .close, .idle .ctl { opacity: 0; pointer-events: none; }
</style>

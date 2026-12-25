<script lang="ts">
  // Turn, straighten, mirror and crop one photo. Only numbers are saved; the file stays as it is.
  import { org, viewUneditedUrl } from './api';
  import { type PictureEdit, type Rect, type Handle, type Size, WHOLE, settle, move, resize, shaped, turned, turnRect, flipRect } from './crop';
  import { refreshStatus } from './server.svelte';
  import { toast, ui } from './ui.svelte';
  import RotateCcw from '@lucide/svelte/icons/rotate-ccw-square';
  import RotateCw from '@lucide/svelte/icons/rotate-cw-square';
  import Mirror from '@lucide/svelte/icons/carets-to-axis-dashed-vertical';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';

  let { id, edit, onclose }: { id: number; edit: PictureEdit | null; onclose: (saved: boolean) => void } = $props();

  // svelte-ignore state_referenced_locally
  const start: PictureEdit = edit ?? { mirror: false, turn: 0, angle: 0, crop: [0, 0, 1, 1] };
  let mirror = $state(start.mirror);
  let turn = $state(start.turn);
  let angle = $state(start.angle);
  let rect = $state.raw<Rect>({ x: start.crop[0], y: start.crop[1], w: start.crop[2], h: start.crop[3] });
  /** What the user framed; straightening shrinks `rect` from here, and gives it back on the way back. */
  // svelte-ignore state_referenced_locally
  let wanted: Rect = rect;

  let nat = $state<Size | null>(null);
  let failed = $state(false);
  let saving = $state(false);
  let boxW = $state(1);
  let boxH = $state(1);

  const frame = $derived(nat ? turned(nat, turn) : { w: 1, h: 1 });
  const scale = $derived(Math.min((boxW - 48) / frame.w, (boxH - 48) / frame.h, 4));
  const px = $derived({ w: frame.w * scale, h: frame.h * scale });
  const out = $derived({ w: Math.round(frame.w * rect.w), h: Math.round(frame.h * rect.h) });
  const same = $derived(
    mirror === start.mirror && turn === start.turn && angle === start.angle &&
      [rect.x, rect.y, rect.w, rect.h].every((v, i) => Math.abs(v - start.crop[i]) < 1e-6)
  );
  const plain = $derived(!mirror && turn === 0 && angle === 0 && rect.w > 0.9999 && rect.h > 0.9999);

  // ---- shape ----
  type Shape = 'free' | 'original' | '1:1' | '4:3' | '3:2' | '16:9';
  const shapes: { id: Shape; label: string }[] = [
    { id: 'free', label: '自由' },
    { id: 'original', label: '原始比例' },
    { id: '1:1', label: '1:1' },
    { id: '4:3', label: '4:3' },
    { id: '3:2', label: '3:2' },
    { id: '16:9', label: '16:9' }
  ];
  let shape = $state<Shape>('free');
  let tall = $state(false);
  const shapeLabel = (s: { id: Shape; label: string }) => (tall && s.id === shape && s.id.includes(':') ? s.label.split(':').reverse().join(':') : s.label);
  function ratioOf(s: Shape, portrait: boolean): number | null {
    if (s === 'free') return null;
    if (s === 'original') return frame.w / frame.h;
    const [a, b] = s.split(':').map(Number);
    return portrait ? b / a : a / b;
  }
  const ratio = $derived(ratioOf(shape, tall));
  function setShape(s: Shape) {
    // Choosing the same shape again swaps upright and wide.
    tall = s === shape ? !tall : out.h > out.w;
    shape = s;
    const r = ratioOf(s, tall);
    if (r) rect = wanted = shaped(rect, r, frame, angle);
  }

  // ---- turning ----
  function rotate(by: 1 | 3) {
    for (let i = 0; i < by; i++) {
      rect = turnRect(rect);
      wanted = turnRect(wanted);
    }
    turn = (turn + by) % 4;
    tall = !tall;
  }
  function flip() {
    mirror = !mirror;
    turn = (4 - turn) % 4;
    angle = -angle;
    rect = flipRect(rect);
    wanted = flipRect(wanted);
  }
  function straighten(v: number) {
    angle = Math.round(v * 10) / 10;
    rect = settle(wanted, frame, angle);
  }
  function reset() {
    mirror = false;
    turn = 0;
    angle = 0;
    shape = 'free';
    rect = wanted = WHOLE;
  }

  // ---- dragging ----
  const handles: Handle[] = [];
  for (const dy of [-1, 0, 1] as const) for (const dx of [-1, 0, 1] as const) if (dx || dy) handles.push({ dx, dy });
  let drag = $state<{ x: number; y: number; from: Rect; handle: Handle | null } | null>(null);
  let levelling = $state(false);
  function down(e: PointerEvent, handle: Handle | null) {
    if (drag || (e.pointerType === 'mouse' && e.button)) return;
    e.stopPropagation();
    e.preventDefault();
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    drag = { x: e.clientX, y: e.clientY, from: rect, handle };
  }
  function moved(e: PointerEvent) {
    if (!drag) return;
    const dx = (e.clientX - drag.x) / px.w;
    const dy = (e.clientY - drag.y) / px.h;
    rect = drag.handle ? resize(drag.from, drag.handle, dx, dy, frame, angle, ratio) : move(drag.from, dx, dy, frame, angle);
    wanted = rect;
  }
  const cursor = (h: Handle) => (h.dx && h.dy ? (h.dx === h.dy ? 'nwse' : 'nesw') : h.dx ? 'ew' : 'ns') + '-resize';

  function loaded(e: Event) {
    const im = e.currentTarget as HTMLImageElement;
    nat = { w: im.naturalWidth, h: im.naturalHeight };
  }
  async function save() {
    if (saving) return;
    if (same) return onclose(false);
    saving = true;
    try {
      const crop = [rect.x, rect.y, rect.w, rect.h].map((v) => Math.min(1, Math.max(0, v))) as PictureEdit['crop'];
      await org.editPictures([id], plain ? 'reset' : { set: { mirror, turn, angle, crop } });
      // New picture addresses, before anything is drawn again.
      await refreshStatus();
      onclose(true);
    } catch (e) {
      toast(String(e), 'error');
      saving = false;
    }
  }
  function onkey(e: KeyboardEvent) {
    // Nothing behind the editor listens while it is open.
    e.stopImmediatePropagation();
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const k = e.key.toLowerCase();
    if (k === 'escape') onclose(false);
    else if (k === 'enter' && (e.target as HTMLElement).tagName !== 'BUTTON') save();
    else if (k === 'r') rotate(e.shiftKey ? 3 : 1);
    else return;
    e.preventDefault();
  }
</script>

<svelte:window onkeydowncapture={onkey} />

<div class="editor" class:compact={ui.compact} role="dialog" aria-modal="true" aria-label="旋转和裁剪">
  <header>
    <button onclick={() => onclose(false)}>取消</button>
    <span class="grow"></span>
    <span class="size tnum">{#if nat}{out.w} × {out.h}{/if}</span>
    <span class="grow"></span>
    <button class="primary" onclick={save} disabled={!nat || saving}>{#if saving}<LoaderCircle size={15} class="spin" />{/if}保存</button>
  </header>

  <div class="canvas" bind:clientWidth={boxW} bind:clientHeight={boxH}>
    {#if failed}
      <p class="muted">这张照片暂时打不开，不能裁剪。</p>
    {:else if !nat}
      <LoaderCircle size={28} class="spin" />
    {/if}
    <div class="frame" class:ready={nat} style:width="{px.w}px" style:height="{px.h}px">
      <img
        src={viewUneditedUrl(id)}
        alt=""
        draggable="false"
        style:width="{turn % 2 ? px.h : px.w}px"
        style:height="{turn % 2 ? px.w : px.h}px"
        style:transform="translate(-50%, -50%) rotate({angle}deg) rotate({turn * 90}deg) scaleX({mirror ? -1 : 1})"
        onload={loaded}
        onerror={() => (failed = true)}
      />
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        class="crop"
        class:active={drag}
        style:left="{rect.x * px.w}px"
        style:top="{rect.y * px.h}px"
        style:width="{rect.w * px.w}px"
        style:height="{rect.h * px.h}px"
        onpointerdown={(e) => down(e, null)}
        onpointermove={moved}
        onpointerup={() => (drag = null)}
        onpointercancel={() => (drag = null)}
      >
        <div class="grid" class:fine={levelling}></div>
        {#each handles as h}
          <span class="h" class:edge={!h.dx || !h.dy} style:left="{(h.dx + 1) * 50}%" style:top="{(h.dy + 1) * 50}%" style:cursor={cursor(h)}
            onpointerdown={(e) => down(e, h)} onpointermove={moved} onpointerup={() => (drag = null)} onpointercancel={() => (drag = null)}
          ><i class:v={!h.dy} class:u={!h.dx}></i></span>
        {/each}
      </div>
    </div>
  </div>

  <footer>
    <div class="shapes" role="group" aria-label="裁剪比例">
      {#each shapes as s (s.id)}
        <button class:on={shape === s.id} onclick={() => setShape(s.id)} title={s.id.includes(':') && s.id !== '1:1' ? '再点一次横竖互换' : undefined}>{shapeLabel(s)}</button>
      {/each}
    </div>
    <div class="tools">
      <button class="icon" onclick={() => rotate(3)} title="向左转 90° (Shift+R)" aria-label="向左转 90°"><RotateCcw size={20} /></button>
      <button class="icon" onclick={() => rotate(1)} title="向右转 90° (R)" aria-label="向右转 90°"><RotateCw size={20} /></button>
      <button class="icon" onclick={flip} title="左右镜像" aria-label="左右镜像"><Mirror size={20} /></button>
      <label class="level">
        <span>拉直</span>
        <input type="range" min="-45" max="45" step="0.1" value={angle} oninput={(e) => straighten(+e.currentTarget.value)}
          onpointerdown={() => (levelling = true)} onpointerup={() => (levelling = false)} onpointercancel={() => (levelling = false)} aria-label="拉直角度" />
        <button class="deg tnum" onclick={() => straighten(0)} title="回到 0°">{angle.toFixed(1)}°</button>
      </label>
      <button class="link" onclick={reset} disabled={plain}>恢复原图</button>
    </div>
    <p>只改变栖光里的显示，硬盘上的原文件不变，随时可以恢复。</p>
  </footer>
</div>

<style>
  .editor { position: fixed; inset: 0; z-index: 260; display: flex; flex-direction: column; background: #101012; color: #fff; animation: fade-in .15s; }
  header { display: flex; align-items: center; gap: 8px; padding: calc(10px + var(--sat)) 16px 10px; }
  header button:not(.primary) { background: rgba(255,255,255,.1); border-color: transparent; color: #fff; }
  .size { font-size: 13px; color: #bbb; }
  .canvas { position: relative; flex: 1; min-height: 0; overflow: hidden; display: grid; place-items: center; touch-action: none; user-select: none; -webkit-user-select: none; }
  .canvas > :global(*) { grid-area: 1 / 1; }
  .frame { position: relative; visibility: hidden; }
  .frame.ready { visibility: visible; }
  .frame img { position: absolute; left: 50%; top: 50%; max-width: none; }
  .crop { position: absolute; cursor: move; box-shadow: 0 0 0 9999px rgba(16,16,18,.72); outline: 1px solid rgba(255,255,255,.9); touch-action: none; }
  .grid { position: absolute; inset: 0; opacity: .35; pointer-events: none; transition: opacity .15s;
    background: linear-gradient(90deg, transparent calc(100% / 3 - .5px), #fff 0 calc(100% / 3 + .5px), transparent 0 calc(200% / 3 - .5px), #fff 0 calc(200% / 3 + .5px), transparent 0),
      linear-gradient(transparent calc(100% / 3 - .5px), #fff 0 calc(100% / 3 + .5px), transparent 0 calc(200% / 3 - .5px), #fff 0 calc(200% / 3 + .5px), transparent 0); }
  .active .grid { opacity: .7; }
  .grid.fine { opacity: .5; background: repeating-linear-gradient(90deg, transparent 0 calc(10% - 1px), #fff 0 10%), repeating-linear-gradient(transparent 0 calc(10% - 1px), #fff 0 10%); }
  .h { position: absolute; width: 36px; height: 36px; translate: -50% -50%; display: grid; place-items: center; touch-action: none; }
  .h.edge { z-index: 0; }
  .h:not(.edge) { z-index: 1; }
  .h i { width: 14px; height: 14px; border-radius: 50%; background: #fff; box-shadow: 0 1px 4px rgba(0,0,0,.5); }
  .h i.v { width: 5px; height: 26px; border-radius: 3px; }
  .h i.u { width: 26px; height: 5px; border-radius: 3px; }

  footer { display: flex; flex-direction: column; align-items: center; gap: 10px; padding: 10px 16px calc(14px + var(--sab)); }
  footer p { margin: 0; font-size: 12px; color: #999; text-align: center; }
  .shapes { display: flex; gap: 4px; max-width: 100%; overflow-x: auto; scrollbar-width: none; }
  .shapes button { flex: none; background: transparent; border: 0; color: #ccc; font-size: 13px; padding: 6px 12px; border-radius: 999px; }
  .shapes button:hover { background: rgba(255,255,255,.1); }
  .shapes button.on { background: #fff; color: #000; font-weight: 600; }
  .tools { display: flex; align-items: center; justify-content: center; gap: 6px; flex-wrap: wrap; width: 100%; }
  .tools .icon { color: #fff; }
  .tools .icon:hover { background: rgba(255,255,255,.12); }
  .level { display: flex; align-items: center; gap: 10px; font-size: 13px; color: #ccc; margin: 0 10px; }
  .level input { width: min(320px, 40vw); accent-color: var(--accent); }
  .deg { background: none; border: 0; color: #fff; padding: 4px; min-width: 52px; font-size: 13px; }
  .tools .link { color: var(--accent); font-size: 13px; }
  .tools .link:disabled { opacity: .35; }
  .compact .level { order: 9; width: 100%; margin: 0; }
  .compact .level input { flex: 1; width: auto; }
</style>

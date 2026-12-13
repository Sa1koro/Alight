<script lang="ts">
  // Responsive modal surface: bottom sheet on phones (drag the grabber down to dismiss),
  // centered dialog or right-hand drawer on desktop.
  import type { Snippet } from 'svelte';
  import X from '@lucide/svelte/icons/x';
  import { ui } from './ui.svelte';

  let {
    title,
    onclose,
    children,
    footer,
    actions,
    variant = 'dialog',
    width = 560,
    dismissable = true
  }: {
    title?: string;
    onclose: () => void;
    children: Snippet;
    footer?: Snippet;
    actions?: Snippet;
    variant?: 'dialog' | 'drawer';
    width?: number;
    dismissable?: boolean;
  } = $props();

  let dy = $state(0);
  let startY: number | null = null;
  function down(e: PointerEvent) {
    if (!ui.compact || !dismissable || (e.target as HTMLElement).closest('button')) return;
    startY = e.clientY;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function move(e: PointerEvent) {
    if (startY !== null) dy = Math.max(0, e.clientY - startY);
  }
  function up() {
    if (startY === null) return;
    startY = null;
    if (dy > 90) onclose();
    dy = 0;
  }
  function key(e: KeyboardEvent) {
    if (e.key === 'Escape' && dismissable) {
      e.stopPropagation();
      onclose();
    }
  }
</script>

<svelte:window onkeydown={key} />

<div class="backdrop" class:drawer={variant === 'drawer' && !ui.compact} onclick={() => dismissable && onclose()} role="presentation"></div>
<div
  class="sheet"
  class:compact={ui.compact}
  class:drawer={variant === 'drawer' && !ui.compact}
  style:--w="{width}px"
  style:transform={dy ? `translateY(${dy}px)` : null}
  style:transition={dy ? 'none' : null}
  role="dialog"
  aria-modal="true"
  aria-label={title}
>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <header onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={up}>
    {#if ui.compact}<span class="grab"></span>{/if}
    <div class="titlebar">
      {#if title}<h2>{title}</h2>{/if}
      <span class="grow"></span>
      {@render actions?.()}
      {#if dismissable}
        <button class="icon" onclick={onclose} aria-label="关闭"><X size={18} /></button>
      {/if}
    </div>
  </header>
  <div class="body">{@render children()}</div>
  {#if footer}<footer>{@render footer()}</footer>{/if}
</div>

<style>
  .backdrop { position: fixed; inset: 0; background: rgba(0, 0, 0, .5); z-index: 300; animation: fade-in .2s; backdrop-filter: blur(2px); }
  .sheet { position: fixed; z-index: 301; left: 50%; top: 50%; translate: -50% -50%; width: min(var(--w), calc(100vw - 32px));
    max-height: min(86vh, 900px); display: flex; flex-direction: column; background: var(--panel); border: 1px solid var(--line);
    border-radius: 16px; box-shadow: var(--shadow); animation: pop-in .22s var(--ease); transition: transform .2s var(--ease); }
  .sheet.drawer { left: auto; right: 12px; top: 12px; bottom: 12px; translate: none; max-height: none; width: min(var(--w), calc(100vw - 24px));
    animation: slide-left .25s var(--ease); }
  .sheet.compact { left: 0; right: 0; bottom: 0; top: auto; translate: none; width: 100%; max-height: calc(92vh - var(--sat));
    border-radius: 20px 20px 0 0; border-bottom: 0; animation: slide-up .28s var(--ease); padding-bottom: var(--sab); }
  header { padding: 14px 16px 6px 20px; touch-action: none; flex: none; }
  .compact header { padding-top: 8px; }
  .grab { display: block; width: 40px; height: 5px; border-radius: 5px; background: var(--line-2); margin: 0 auto 8px; }
  .titlebar { display: flex; align-items: center; gap: 6px; min-height: 36px; }
  h2 { margin: 0; font-size: 17px; font-weight: 650; }
  .body { overflow: auto; padding: 4px 20px 16px; overscroll-behavior: contain; flex: 1; min-height: 0; }
  footer { flex: none; display: flex; justify-content: flex-end; gap: 8px; padding: 12px 20px 16px; border-top: 1px solid var(--line); }
  .compact footer { padding-bottom: 12px; }
  .compact footer :global(button) { flex: 1; height: 44px; }
  @keyframes slide-up { from { transform: translateY(100%); } to { transform: none; } }
  @keyframes slide-left { from { transform: translateX(40px); opacity: 0; } to { transform: none; opacity: 1; } }
</style>

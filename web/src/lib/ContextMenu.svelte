<script lang="ts" module>
  import type { Component } from 'svelte';
  export type MenuItem = { label: string; icon?: Component<any>; action: () => void; hint?: string } | 'sep';
</script>

<script lang="ts">
  // Right-click menu (desktop). Clamped to the window, closes on outside click, Esc, scroll or resize.
  let { x, y, items, onclose }: { x: number; y: number; items: MenuItem[]; onclose: () => void } = $props();

  let el = $state<HTMLDivElement>();
  let w = $state(220);
  let h = $state(200);
  const left = $derived(Math.min(x, window.innerWidth - w - 8));
  const top = $derived(y + h > window.innerHeight - 8 ? Math.max(8, y - h) : y);

  function outside(e: PointerEvent) {
    if (el && !el.contains(e.target as Node)) onclose();
  }
</script>

<svelte:window onpointerdown={outside} onkeydown={(e) => e.key === 'Escape' && onclose()} onresize={onclose} onwheel={onclose} onblur={onclose} />

<div class="menu" bind:this={el} bind:clientWidth={w} bind:clientHeight={h} style:left="{left}px" style:top="{top}px" role="menu">
  {#each items as it, i (i)}
    {#if it === 'sep'}
      <div class="sep"></div>
    {:else}
      {@const I = it.icon}
      <button role="menuitem" onclick={() => (onclose(), it.action())}>
        <span class="ic">{#if I}<I size={16} />{/if}</span>
        <span class="grow">{it.label}</span>
        {#if it.hint}<kbd>{it.hint}</kbd>{/if}
      </button>
    {/if}
  {/each}
</div>

<style>
  .menu { position: fixed; z-index: 400; min-width: 220px; width: max-content; max-width: 300px; padding: 6px; border-radius: 12px; background: var(--panel); border: 1px solid var(--line-2);
    box-shadow: var(--shadow); animation: pop-in .12s var(--ease); }
  button { width: 100%; justify-content: flex-start; gap: 10px; background: none; border: 0; border-radius: 7px; padding: 7px 10px; font-size: 13.5px; text-align: left; }
  button:hover { background: var(--panel-2); }
  .ic { width: 18px; display: grid; place-items: center; color: var(--muted); }
  .sep { height: 1px; background: var(--line); margin: 5px 4px; }
</style>

<script lang="ts">
  // Go to a date in the timeline: type a day, or pick a month from those that have something.
  import Sheet from './Sheet.svelte';
  import type { Section } from './gallery-layout';

  let { months, at, onjump, onclose }: { months: Section[]; /** Month on screen now. */ at?: string; onjump: (day: string) => void; onclose: () => void } = $props();

  const counts = $derived(new Map(months.map((m) => [m.key, m.count])));
  const years = $derived([...new Set(months.filter((m) => m.key !== 'unknown').map((m) => m.key.slice(0, 4)))]);
  let picked = $state<string>();
  const year = $derived(picked ?? years.find((y) => at?.startsWith(y)) ?? years[0]);
  let day = $state('');
  let input = $state<HTMLInputElement>();
  $effect(() => input?.focus());
  function submit(e: SubmitEvent) {
    e.preventDefault();
    if (day) onjump(day);
  }
</script>

<Sheet title="跳到日期" {onclose} width={440}>
  <form onsubmit={submit}>
    <input type="date" bind:this={input} bind:value={day} aria-label="日期" />
    <button class="primary" disabled={!day}>跳转</button>
  </form>
  <div class="years">
    {#each years as y (y)}<button class:on={y === year} onclick={() => (picked = y)}>{y}</button>{/each}
  </div>
  <div class="months">
    {#each Array.from({ length: 12 }, (_, i) => `${year}-${String(i + 1).padStart(2, '0')}`) as m, i (m)}
      <button disabled={!counts.has(m)} onclick={() => onjump(m)}>
        <b>{i + 1} 月</b><span class="tnum">{counts.get(m)?.toLocaleString() ?? '无'}{counts.has(m) ? ' 项' : ''}</span>
      </button>
    {/each}
  </div>
</Sheet>

<style>
  form { display: flex; gap: 8px; margin: 4px 0 14px; }
  form input { flex: 1; }
  .years { display: flex; flex-wrap: wrap; gap: 6px; max-height: 132px; overflow: auto; margin-bottom: 12px; }
  .years button { padding: 4px 12px; border-radius: 999px; font-size: 13px; }
  .years button.on { background: var(--accent); border-color: var(--accent); color: var(--accent-text); font-weight: 600; }
  .months { display: grid; grid-template-columns: repeat(4, 1fr); gap: 8px; }
  .months button { flex-direction: column; gap: 2px; height: 56px; }
  .months span { font-size: 11.5px; color: var(--muted); }
</style>

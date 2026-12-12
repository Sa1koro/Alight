<script lang="ts">
  // "发送给 AI": turn the current selection plus the user's own words into a story pack.
  import { goto } from '$app/navigation';
  import { onMount } from 'svelte';
  import { ai, thumb, type AiSettings, type Presets } from './api';
  import PrivacyLine from './PrivacyLine.svelte';

  let { ids, onclose }: { ids: number[]; onclose: (created?: number) => void } = $props();

  let presets = $state<Presets | null>(null);
  let settings = $state<AiSettings | null>(null);
  let title = $state('');
  let note = $state('');
  let purpose = $state('social');
  let platforms = $state<string[]>(['xiaohongshu', 'moments']);
  let busy = $state(false);
  let error = $state('');
  let noteEl: HTMLTextAreaElement | undefined = $state();

  onMount(() => {
    ai.presets().then((p) => (presets = p)).catch(() => {});
    ai.settings().then((s) => (settings = s)).catch(() => {});
    noteEl?.focus();
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && onclose();
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  const canGenerate = $derived(!!settings?.provider.kind && !!settings?.provider.model);

  function togglePlatform(k: string) {
    platforms = platforms.includes(k) ? platforms.filter((x) => x !== k) : [...platforms, k];
  }

  async function create(generate: boolean) {
    busy = true;
    error = '';
    try {
      const { id } = await ai.createStory({ title, note, purpose, platforms, asset_ids: ids });
      onclose(id);
      goto(`/ai/${id}${generate ? '?generate=1' : ''}`);
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }
</script>

<div class="backdrop" role="presentation" onclick={(e) => e.target === e.currentTarget && onclose()}>
  <div class="sheet" role="dialog" aria-modal="true" aria-label="发送给 AI">
    <div class="grip" aria-hidden="true"></div>
    <header>
      <h2>发送给 AI</h2>
      <span class="muted">{ids.length} 个素材</span>
    </header>

    <div class="strip">
      {#each ids.slice(0, 16) as id (id)}
        <img src={thumb(id)} alt="" loading="lazy" />
      {/each}
      {#if ids.length > 16}<span class="more">+{ids.length - 16}</span>{/if}
    </div>

    <label class="field">
      <span>说点什么（AI 会以你的话为准）</span>
      <textarea
        bind:this={noteEl}
        bind:value={note}
        rows="4"
        placeholder="例如：2023 年国庆和爸妈去了大理，第一次带他们旅行；想发小红书，语气轻松一点"
        onkeydown={(e) => (e.ctrlKey || e.metaKey) && e.key === 'Enter' && !busy && create(canGenerate)}
      ></textarea>
    </label>

    <div class="field">
      <span>想让 AI 做什么</span>
      <div class="chips">
        {#each presets?.purposes ?? [] as p (p.key)}
          <button class="chip" class:on={purpose === p.key} onclick={() => (purpose = p.key)}>{p.label}</button>
        {/each}
      </div>
    </div>

    {#if purpose === 'social'}
      <div class="field">
        <span>发布到</span>
        <div class="chips">
          {#each presets?.platforms ?? [] as p (p.key)}
            <button class="chip small" class:on={platforms.includes(p.key)} onclick={() => togglePlatform(p.key)} title={p.description}>
              {p.label}
            </button>
          {/each}
        </div>
      </div>
    {/if}

    <label class="field">
      <span>标题（可选）</span>
      <input type="text" bind:value={title} placeholder="留空按日期命名" />
    </label>

    {#if settings}<PrivacyLine privacy={settings.privacy} />{/if}
    {#if error}<p class="bad">{error}</p>{/if}

    <footer>
      <button onclick={() => onclose()}>取消</button>
      <span class="grow"></span>
      <button class:primary={!canGenerate} disabled={busy} onclick={() => create(false)}>保存素材包</button>
      {#if canGenerate}
        <button class="primary" disabled={busy} onclick={() => create(true)} title="Ctrl+Enter">保存并生成</button>
      {/if}
    </footer>
  </div>
</div>

<style>
  .backdrop { position: fixed; inset: 0; z-index: 60; background: rgba(0, 0, 0, 0.55); display: grid; place-items: center;
    backdrop-filter: blur(2px); }
  .sheet { width: min(620px, 94vw); max-height: 92vh; overflow: auto; background: var(--panel); border: 1px solid var(--line);
    border-radius: 14px; padding: 18px 20px 16px; box-shadow: 0 20px 60px rgba(0, 0, 0, 0.45); }
  .grip { display: none; }
  header { display: flex; align-items: baseline; gap: 10px; }
  h2 { margin: 0; font-size: 18px; font-weight: 600; }
  .strip { display: flex; gap: 6px; overflow-x: auto; margin: 12px 0 4px; padding-bottom: 4px; scrollbar-width: thin; }
  .strip img { width: 64px; height: 64px; object-fit: cover; border-radius: 8px; flex: none; background: var(--panel-2); }
  .more { flex: none; width: 64px; height: 64px; display: grid; place-items: center; border-radius: 8px; background: var(--panel-2);
    color: var(--muted); }
  .field { display: block; margin: 14px 0 0; }
  .field > span { display: block; font-size: 13px; color: var(--muted); margin-bottom: 6px; }
  textarea, input[type='text'] { width: 100%; font: inherit; color: var(--text); background: var(--bg); border: 1px solid var(--line);
    border-radius: 10px; padding: 10px 12px; resize: vertical; }
  textarea:focus, input:focus { outline: none; border-color: var(--accent); }
  .chips { display: flex; flex-wrap: wrap; gap: 8px; }
  .chip { border-radius: 999px; padding: 6px 14px; background: var(--panel-2); }
  .chip.small { padding: 4px 12px; font-size: 13px; }
  .chip.on { background: var(--accent); border-color: var(--accent); color: #fff; }
  footer { display: flex; gap: 8px; align-items: center; margin-top: 16px; }
  .grow { flex: 1; }
  .bad { color: var(--bad); }
  button { min-height: 36px; }

  /* Phones: bottom sheet with large touch targets. */
  @media (max-width: 640px) {
    .backdrop { place-items: end stretch; }
    .sheet { width: 100vw; max-height: 88vh; border-radius: 16px 16px 0 0; padding: 8px 16px 0; }
    .grip { display: block; width: 40px; height: 4px; border-radius: 2px; background: var(--line); margin: 4px auto 10px; }
    button { min-height: 44px; }
    .chip { padding: 8px 16px; }
    footer { position: sticky; bottom: 0; background: var(--panel); padding: 8px 0 calc(12px + env(safe-area-inset-bottom)); }
  }
</style>

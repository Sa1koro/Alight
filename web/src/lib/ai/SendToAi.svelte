<script lang="ts">
  // "发送给 AI": turn the current selection plus the user's own words into a story pack.
  import { goto } from '$app/navigation';
  import { onMount } from 'svelte';
  import { ai, thumb, type AiSettings, type Presets } from './api';
  import PrivacyLine from './PrivacyLine.svelte';
  import Sheet from '../Sheet.svelte';
  import Sparkles from '@lucide/svelte/icons/sparkles';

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

<Sheet title={`发送给 AI · ${ids.length} 个素材`} onclose={() => onclose()} width={620}>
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

  {#snippet footer()}
    <button onclick={() => onclose()}>取消</button>
    <span class="grow"></span>
    <button class:primary={!canGenerate} disabled={busy} onclick={() => create(false)}>保存素材包</button>
    {#if canGenerate}
      <button class="primary" disabled={busy} onclick={() => create(true)} title="Ctrl+Enter"><Sparkles size={16} />保存并生成</button>
    {/if}
  {/snippet}
</Sheet>

<style>
  .strip { display: flex; gap: 6px; overflow-x: auto; margin: 4px 0; padding-bottom: 4px; scrollbar-width: thin; }
  .strip img { width: 64px; height: 64px; object-fit: cover; border-radius: 8px; flex: none; background: var(--panel-2); }
  .more { flex: none; width: 64px; height: 64px; display: grid; place-items: center; border-radius: 8px; background: var(--panel-2);
    color: var(--muted); }
  .field { display: block; margin: 14px 0 0; }
  .field > span { display: block; font-size: 13px; color: var(--muted); margin-bottom: 6px; }
  textarea, input[type='text'] { width: 100%; resize: vertical; }
  .chips { display: flex; flex-wrap: wrap; gap: 8px; }
  .chip { border-radius: 999px; padding: 6px 14px; }
  .chip.small { padding: 4px 12px; font-size: 13px; }
  .chip.on { background: var(--accent); border-color: var(--accent); color: var(--accent-text, #fff); }
  .grow { flex: 1; }
  .bad { color: var(--bad); }
</style>

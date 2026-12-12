<script lang="ts">
  import { onMount } from 'svelte';
  import { ai, thumb, span, purposeLabel, type StorySummary, type AiSettings } from '$lib/ai/api';
  import AiTabs from '$lib/ai/AiTabs.svelte';
  import SendToAi from '$lib/ai/SendToAi.svelte';
  import { page } from '$app/state';

  // /ai?send=1,2,3 opens the "send to AI" dialog for those assets (handy for links from other pages).
  let sendIds = $state<number[]>(
    (page.url.searchParams.get('send') ?? '').split(',').map(Number).filter((n) => Number.isInteger(n) && n > 0)
  );

  let stories = $state<StorySummary[] | null>(null);
  let settings = $state<AiSettings | null>(null);
  let error = $state('');

  onMount(async () => {
    try {
      [stories, settings] = await Promise.all([ai.stories(), ai.settings()]);
    } catch (e) {
      error = String(e);
    }
  });
</script>

<svelte:head><title>AI 素材包 · 栖光</title></svelte:head>

{#if sendIds.length}
  <SendToAi ids={sendIds} onclose={() => (sendIds = [])} />
{/if}

<div class="wrap">
  <header>
    <h1>AI 素材包</h1>
    <AiTabs />
  </header>

  {#if settings && !settings.mcp_enabled && !settings.provider.kind}
    <div class="hint">
      <b>还没有连接 AI。</b> 两种方式任选：在 <a href="/ai/settings">连接与隐私</a> 里填一个模型（本地 Ollama / LM Studio，或云端接口）让栖光直接生成；
      或开启 MCP，让 Claude Desktop、Cursor 等 AI 应用直接读取素材包。也可以在素材包里“复制提示词”，粘贴到任何聊天应用。
    </div>
  {/if}

  {#if error}
    <p class="bad">{error}</p>
  {:else if stories && stories.length === 0}
    <div class="empty">
      <div class="big" aria-hidden="true">✦</div>
      <h2>还没有素材包</h2>
      <p class="muted">
        在时间轴、文件夹或地图里选中几张照片，点“发送给 AI”，写下当时的故事。<br />
        AI 会据此写多平台文案、回忆录片段，或者更了解你。
      </p>
    </div>
  {:else if stories}
    <div class="grid">
      {#each stories as s (s.id)}
        <a class="card" href={`/ai/${s.id}`}>
          <div class="cover">
            {#if s.cover}<img src={thumb(s.cover)} alt="" loading="lazy" />{/if}
            <span class="badge">{purposeLabel[s.purpose] ?? s.purpose}</span>
            <span class="count">{s.count}</span>
          </div>
          <div class="body">
            <div class="title">{s.title}</div>
            <div class="muted small">{span(s.first_taken, s.last_taken)}{s.outputs ? ` · ${s.outputs} 个结果` : ''}</div>
            {#if s.note}<p class="note">{s.note}</p>{/if}
          </div>
        </a>
      {/each}
    </div>
  {/if}
</div>

<style>
  .wrap { max-width: 1200px; margin: 0 auto; padding: 16px clamp(12px, 3vw, 28px) 64px; }
  header { display: flex; flex-wrap: wrap; gap: 12px 20px; align-items: center; margin-bottom: 20px; }
  h1 { font-size: 22px; font-weight: 600; margin: 0; }
  .hint { background: color-mix(in srgb, var(--accent) 12%, var(--panel)); border: 1px solid color-mix(in srgb, var(--accent) 35%, var(--line));
    border-radius: 12px; padding: 12px 16px; margin-bottom: 20px; line-height: 1.7; }
  .hint a { color: var(--accent); }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(240px, 1fr)); gap: 16px; }
  .card { display: block; background: var(--panel); border: 1px solid var(--line); border-radius: 14px; overflow: hidden;
    transition: transform 0.15s ease, border-color 0.15s ease; }
  .card:hover { border-color: var(--accent); transform: translateY(-2px); }
  .cover { position: relative; aspect-ratio: 4 / 3; background: var(--panel-2); }
  .cover img { width: 100%; height: 100%; object-fit: cover; display: block; }
  .badge, .count { position: absolute; top: 8px; font-size: 12px; padding: 2px 8px; border-radius: 999px;
    background: rgba(0, 0, 0, 0.55); color: #fff; backdrop-filter: blur(4px); }
  .badge { left: 8px; }
  .count { right: 8px; }
  .body { padding: 10px 12px 12px; }
  .title { font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .small { font-size: 12px; }
  .note { margin: 6px 0 0; font-size: 13px; color: var(--muted); display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2;
    -webkit-box-orient: vertical; overflow: hidden; }
  .empty { text-align: center; margin: 12vh auto; max-width: 460px; }
  .empty .big { font-size: 40px; color: var(--accent); }
  .bad { color: var(--bad); }
  @media (max-width: 640px) {
    .grid { grid-template-columns: repeat(2, 1fr); gap: 10px; }
    .note { display: none; }
  }
</style>

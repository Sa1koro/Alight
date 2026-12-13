<script lang="ts">
  import { onMount } from 'svelte';
  import { ai, copyText, type Memory } from '$lib/ai/api';
  import AiTabs from '$lib/ai/AiTabs.svelte';

  let memories = $state<Memory[]>([]);
  let overview = $state('');
  let from = $state('');
  let to = $state('');
  let loading = $state(false);
  let topic = $state('');
  let content = $state('');
  let msg = $state('');

  const grouped = $derived(
    memories.reduce<Record<string, Memory[]>>((g, m) => ((g[m.topic] ??= []).push(m), g), {})
  );

  async function loadMemories() {
    memories = await ai.memories();
  }
  async function loadOverview() {
    loading = true;
    const q = new URLSearchParams();
    if (from) q.set('from', from);
    if (to) q.set('to', to);
    overview = (await ai.overview(q.toString()).catch((e) => ({ markdown: String(e) }))).markdown;
    loading = false;
  }
  onMount(() => {
    loadMemories();
    loadOverview();
  });

  function flash(t: string) {
    msg = t;
    setTimeout(() => msg === t && (msg = ''), 2500);
  }

  async function add() {
    if (!content.trim()) return;
    await ai.addMemory({ topic, content });
    content = '';
    await loadMemories();
  }

  async function copyOutline() {
    const prompt =
      '下面是我本地照片库（栖光 Alight）的统计概览。请据此帮我梳理一份人生脉络：按阶段划分（每段给出时间范围、主要地点、在做什么、用的设备），' +
      '指出转折点，并列出你想进一步问我的问题。地点只有坐标，请谨慎推断地名，不确定就说明。\n\n' + overview;
    flash((await copyText(prompt)) ? '已复制，可粘贴到任意 AI 聊天' : '复制失败');
  }

  async function copyProfile() {
    const text = '以下是关于我的一些事实（来自我的照片库整理），请记住：\n' + memories.map((m) => `- [${m.topic}] ${m.content}`).join('\n');
    flash((await copyText(text)) ? '已复制，可粘贴给 ChatGPT、Claude 等作为长期记忆' : '复制失败');
  }
</script>

<svelte:head><title>画像与脉络 · 栖光</title></svelte:head>

<div class="wrap">
  <header>
    <h1>AI 素材包</h1>
    <AiTabs />
  </header>

  <div class="cols">
    <section>
      <div class="head">
        <h2>AI 记住的我</h2>
        {#if memories.length}<button onclick={copyProfile}>复制全部</button>{/if}
      </div>
      <p class="muted small">
        连接的 AI 从素材包里了解到的事实，或你自己写的。可以随时修改、删除；也可以复制给其他 AI 当作长期记忆，或随素材包导出到 Obsidian 的时间线笔记。
      </p>
      <div class="add">
        <input type="text" bind:value={topic} placeholder="主题（兴趣、地点、人物…）" class="topic" />
        <input type="text" bind:value={content} placeholder="例如：每年秋天会去一次云南" onkeydown={(e) => e.key === 'Enter' && add()} />
        <button class="primary" onclick={add}>添加</button>
      </div>
      {#each Object.entries(grouped) as [t, items] (t)}
        <h3>{t}</h3>
        <ul>
          {#each items as m (m.id)}
            <li>
              <span
                contenteditable="true"
                role="textbox"
                tabindex="0"
                onblur={(e) => e.currentTarget.textContent !== m.content && ai.updateMemory(m.id, { content: e.currentTarget.textContent ?? '' })}
              >{m.content}</span>
              <span class="src">{m.source === 'mcp' ? 'AI' : '我'}</span>
              <button class="x" aria-label="删除" onclick={() => ai.deleteMemory(m.id).then(loadMemories)}>✕</button>
            </li>
          {/each}
        </ul>
      {:else}
        <p class="muted small">还没有内容。开启 MCP 后让 AI 读取几个素材包，选“用户画像”任务，它会把了解到的事实记在这里。</p>
      {/each}
    </section>

    <section>
      <div class="head">
        <h2>影像脉络</h2>
        <button onclick={copyOutline} disabled={!overview}>复制给 AI 梳理人生脉络</button>
      </div>
      <div class="range">
        <input type="text" bind:value={from} placeholder="从 2015" />
        <input type="text" bind:value={to} placeholder="到 2024-06" />
        <button onclick={loadOverview} disabled={loading}>{loading ? '统计中…' : '统计'}</button>
      </div>
      <pre class="md">{overview}</pre>
    </section>
  </div>
</div>

{#if msg}<div class="toast" role="status">{msg}</div>{/if}

<style>
  .wrap { max-width: 1240px; margin: 0 auto; padding: 16px clamp(12px, 3vw, 28px) 80px; }
  header { display: flex; flex-wrap: wrap; gap: 12px 20px; align-items: center; margin-bottom: 20px; }
  h1 { font-size: 22px; font-weight: 600; margin: 0; }
  .cols { display: grid; grid-template-columns: 1fr 1fr; gap: 16px; align-items: start; }
  section { background: var(--panel); border: 1px solid var(--line); border-radius: 14px; padding: 16px 18px; min-width: 0; }
  .head { display: flex; justify-content: space-between; align-items: center; gap: 8px; }
  h2 { font-size: 17px; margin: 0; }
  h3 { font-size: 13px; color: var(--muted); margin: 14px 0 4px; }
  .small { font-size: 12px; line-height: 1.7; }
  .add, .range { display: flex; gap: 8px; margin: 10px 0; }
  .add .topic { flex: 0 0 34%; }
  input[type='text'] { flex: 1; min-width: 0; font: inherit; color: var(--text); background: var(--bg); border: 1px solid var(--line);
    border-radius: 8px; padding: 7px 10px; }
  ul { list-style: none; padding: 0; margin: 0; display: grid; gap: 4px; }
  li { display: flex; gap: 8px; align-items: baseline; padding: 6px 8px; border-radius: 8px; background: var(--bg); }
  li [contenteditable] { flex: 1; outline: none; line-height: 1.6; }
  li [contenteditable]:focus { box-shadow: 0 0 0 1px var(--accent); border-radius: 4px; }
  .src { font-size: 11px; color: var(--muted); }
  .x { background: none; border: 0; color: var(--muted); padding: 0 4px; }
  .x:hover { color: var(--bad); }
  .md { white-space: pre-wrap; font: 13px/1.7 inherit; font-family: inherit; margin: 0; max-height: 70vh; overflow: auto; }
  .toast { position: fixed; left: 50%; bottom: calc(24px + env(safe-area-inset-bottom)); transform: translateX(-50%); z-index: 70;
    background: var(--panel-2); border: 1px solid var(--line); border-radius: 999px; padding: 8px 18px; font-size: 13px; }
  @media (max-width: 900px) {
    .cols { grid-template-columns: 1fr; }
  }
  @media (max-width: 640px) {
    .add { flex-wrap: wrap; }
    .add .topic { flex: 1 0 100%; }
    button { min-height: 40px; }
  }
</style>

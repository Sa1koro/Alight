<script lang="ts">
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { onMount } from 'svelte';
  import {
    ai, thumb, aiImageUrl, copyText, span, purposeLabel,
    type Story, type Facts, type AiSettings, type Presets, type Output
  } from '$lib/ai/api';
  import PrivacyLine from '$lib/ai/PrivacyLine.svelte';

  const id = $derived(Number(page.params.id));
  let story = $state<Story | null>(null);
  let facts = $state<Facts[]>([]);
  let settings = $state<AiSettings | null>(null);
  let presets = $state<Presets | null>(null);
  let error = $state('');
  let toast = $state('');
  let extra = $state('');
  let generating = $state(false);
  let elapsed = $state(0);
  let pasteOpen = $state(false);
  let pasteText = $state('');
  let editing = $state<number | null>(null);
  let editText = $state('');

  const canGenerate = $derived(!!settings?.provider.kind && !!settings?.provider.model);
  const canShareFiles = typeof navigator !== 'undefined' && 'canShare' in navigator;

  async function load() {
    try {
      const r = await ai.story(id);
      story = r.story;
      facts = r.facts;
    } catch (e) {
      error = String(e);
    }
  }

  onMount(async () => {
    await load();
    settings = await ai.settings().catch(() => null);
    presets = await ai.presets().catch(() => null);
    if (page.url.searchParams.get('generate') && canGenerate) {
      history.replaceState(history.state, '', `/ai/${id}`);
      generate();
    }
  });

  function flash(t: string) {
    toast = t;
    setTimeout(() => toast === t && (toast = ''), 2500);
  }

  async function patch(p: Parameters<typeof ai.updateStory>[1]) {
    try {
      await ai.updateStory(id, p);
      await load();
    } catch (e) {
      flash(String(e));
    }
  }

  async function generate() {
    generating = true;
    elapsed = 0;
    const t0 = Date.now();
    const timer = setInterval(() => (elapsed = Math.round((Date.now() - t0) / 1000)), 1000);
    try {
      await ai.generate(id, extra);
      await load();
      flash('已生成');
    } catch (e) {
      flash(String(e));
    }
    clearInterval(timer);
    generating = false;
  }

  async function copyPrompt() {
    const { prompt } = await ai.prompt(id, extra);
    flash((await copyText(prompt)) ? '提示词已复制，可粘贴到任意 AI 聊天；图片可从下方直接拖进去' : '复制失败');
  }

  async function shareAll() {
    if (!story) return;
    try {
      const { prompt } = await ai.prompt(id, extra);
      const files: File[] = [];
      for (const a of story.assets.slice(0, 20)) {
        const r = await fetch(aiImageUrl(a.id));
        if (r.ok) files.push(new File([await r.blob()], `alight-${a.id}.jpg`, { type: 'image/jpeg' }));
      }
      if (navigator.canShare?.({ files, text: prompt })) {
        await navigator.share({ files, text: prompt, title: story.title });
      } else {
        await copyText(prompt);
        flash('此浏览器不能直接分享图片（局域网 http 访问时常见），已复制提示词');
      }
    } catch (e) {
      if ((e as Error).name !== 'AbortError') flash(String(e));
    }
  }

  async function shareText(o: Output) {
    if (navigator.share) {
      try {
        await navigator.share({ text: o.content });
        return;
      } catch (e) {
        if ((e as Error).name === 'AbortError') return;
      }
    }
    flash((await copyText(o.content)) ? '已复制' : '复制失败');
  }

  async function obsidian() {
    if (!settings?.obsidian_vault) {
      goto('/ai/settings#obsidian');
      return;
    }
    try {
      const r = await ai.obsidian(id);
      flash(`已写入 ${r.note}`);
      await load();
    } catch (e) {
      flash(String(e));
    }
  }

  async function savePaste() {
    if (!pasteText.trim() || !story) return;
    await ai.addOutput(id, { kind: story.purpose, title: '粘贴的结果', content: pasteText });
    pasteText = '';
    pasteOpen = false;
    await load();
  }

  async function saveEdit(o: Output) {
    await ai.updateOutput(o.id, { content: editText });
    editing = null;
    await load();
  }

  async function removeOutput(o: Output) {
    if (!confirm('删除这条结果？')) return;
    await ai.deleteOutput(o.id);
    await load();
  }

  async function removeStory() {
    if (!confirm('删除这个素材包？照片本身不受影响。')) return;
    await ai.deleteStory(id);
    goto('/ai');
  }

  function togglePlatform(k: string) {
    if (!story) return;
    const p = story.platforms.includes(k) ? story.platforms.filter((x) => x !== k) : [...story.platforms, k];
    patch({ platforms: p });
  }

  function caption(aid: number) {
    return story?.assets.find((a) => a.id === aid)?.caption ?? '';
  }

  function place(f: Facts) {
    return f.lat != null && f.lon != null ? `${f.lat}, ${f.lon}` : '';
  }

  function onDrag(e: DragEvent, aid: number) {
    // Dragging into a chat app uploads the AI-sized preview rather than the small thumbnail.
    const url = new URL(aiImageUrl(aid), location.href).href;
    e.dataTransfer?.setData('DownloadURL', `image/jpeg:alight-${aid}.jpg:${url}`);
    e.dataTransfer?.setData('text/uri-list', url);
  }
</script>

<svelte:head><title>{story?.title ?? '素材包'} · 栖光</title></svelte:head>

{#if error}
  <div class="wrap"><p class="bad">{error}</p><a href="/ai">返回</a></div>
{:else if story}
  <div class="wrap">
    <a class="back" href="/ai">← AI 素材包</a>
    <div class="layout">
      <section class="assets">
        <input class="title" value={story.title} onchange={(e) => patch({ title: e.currentTarget.value })} aria-label="标题" />
        <div class="muted meta">
          {span(facts.find((f) => f.taken)?.taken ?? null, facts.findLast((f) => f.taken)?.taken ?? null)} · {facts.length} 个素材
        </div>
        <div class="grid">
          {#each facts as f, i (f.id)}
            <figure>
              <a href={aiImageUrl(f.id)} target="_blank" rel="noopener" draggable="true" ondragstart={(e) => onDrag(e, f.id)}>
                <img src={thumb(f.id)} alt="" loading="lazy" />
                <span class="n">{i + 1}</span>
                {#if f.kind === 'video' || f.kind === 'live'}<span class="kind">{f.kind === 'live' ? 'LIVE' : '▶'}</span>{/if}
              </a>
              <figcaption>
                <div class="facts">
                  {f.taken ?? '时间未知'}{f.date_guessed ? '（推测）' : ''}
                  {#if f.camera}<br />{f.camera}{/if}
                  {#if place(f)}<br />📍 {place(f)}{/if}
                </div>
                <input
                  type="text"
                  value={caption(f.id)}
                  placeholder="这张照片的故事…"
                  onchange={(e) => patch({ captions: { [f.id]: e.currentTarget.value } })}
                />
                <button class="link" onclick={() => patch({ remove_assets: [f.id] })}>移出</button>
              </figcaption>
            </figure>
          {/each}
        </div>
      </section>

      <aside class="panel">
        <label class="field">
          <span>你的说明</span>
          <textarea rows="5" value={story.note} placeholder="当时发生了什么、和谁、心情如何……"
            onchange={(e) => patch({ note: e.currentTarget.value })}></textarea>
        </label>

        <div class="field">
          <span>任务</span>
          <div class="chips">
            {#each presets?.purposes ?? [] as p (p.key)}
              <button class="chip" class:on={story.purpose === p.key} onclick={() => patch({ purpose: p.key })}>{p.label}</button>
            {/each}
          </div>
        </div>
        {#if story.purpose === 'social'}
          <div class="field">
            <span>发布到</span>
            <div class="chips">
              {#each presets?.platforms ?? [] as p (p.key)}
                <button class="chip small" class:on={story.platforms.includes(p.key)} title={p.description} onclick={() => togglePlatform(p.key)}>
                  {p.label}
                </button>
              {/each}
            </div>
          </div>
        {/if}
        <label class="field">
          <span>补充要求（可选）</span>
          <input type="text" bind:value={extra} placeholder="例如：语气幽默一点；不要提到具体地名" />
        </label>

        <div class="actions">
          {#if canGenerate}
            <button class="primary wide" disabled={generating} onclick={generate}>
              {generating ? `生成中… ${elapsed}s` : `用 ${settings?.provider.model} 生成`}
            </button>
          {:else}
            <a class="setup" href="/ai/settings">配置 AI 模型后可一键生成 →</a>
          {/if}
          <div class="row">
            <button onclick={copyPrompt}>复制提示词</button>
            {#if canShareFiles}<button onclick={shareAll}>分享给 AI App</button>{/if}
            <button onclick={obsidian}>{story.obsidian_path ? '更新 Obsidian' : '导出到 Obsidian'}</button>
          </div>
          {#if settings}<PrivacyLine privacy={settings.privacy} />{/if}
          {#if settings?.mcp_enabled}
            <p class="muted tiny">已开启 MCP：在 Claude 等 AI 应用里说“读取栖光素材包 {story.id}”即可。</p>
          {/if}
        </div>

        <div class="outputs">
          <div class="outhead">
            <h3>结果</h3>
            <button class="link" onclick={() => (pasteOpen = !pasteOpen)}>{pasteOpen ? '取消' : '+ 粘贴 AI 的回复'}</button>
          </div>
          {#if pasteOpen}
            <textarea rows="6" bind:value={pasteText} placeholder="把在其他 AI 应用里得到的回复粘贴到这里保存"></textarea>
            <button class="primary" onclick={savePaste}>保存</button>
          {/if}
          {#if story.outputs.length === 0 && !pasteOpen}
            <p class="muted tiny">还没有结果。生成、或由 MCP 连接的 AI 保存的内容会出现在这里。</p>
          {/if}
          {#each story.outputs as o (o.id)}
            <article class="out">
              <header>
                <b>{o.title || purposeLabel[o.kind] || o.kind}</b>
                <span class="muted tiny">{o.model ?? o.source} · {o.created_at.slice(0, 16).replace('T', ' ')}</span>
              </header>
              {#if editing === o.id}
                <textarea rows="10" bind:value={editText}></textarea>
                <div class="row">
                  <button class="primary" onclick={() => saveEdit(o)}>保存</button>
                  <button onclick={() => (editing = null)}>取消</button>
                </div>
              {:else}
                <div class="content">{o.content}</div>
                <div class="row">
                  <button class="link" onclick={() => shareText(o)}>复制/分享</button>
                  <button class="link" onclick={() => ((editing = o.id), (editText = o.content))}>编辑</button>
                  <button class="link danger" onclick={() => removeOutput(o)}>删除</button>
                </div>
              {/if}
            </article>
          {/each}
        </div>

        <button class="link danger del" onclick={removeStory}>删除素材包</button>
      </aside>
    </div>
  </div>
{/if}

{#if toast}<div class="toast" role="status">{toast}</div>{/if}

<style>
  .wrap { max-width: 1320px; margin: 0 auto; padding: 12px clamp(12px, 3vw, 28px) 80px; }
  .back { color: var(--muted); font-size: 13px; }
  .layout { display: grid; grid-template-columns: minmax(0, 1fr) 380px; gap: 24px; margin-top: 8px; align-items: start; }
  .title { width: 100%; font: inherit; font-size: 22px; font-weight: 600; color: var(--text); background: transparent; border: 1px solid transparent;
    border-radius: 8px; padding: 4px 6px; margin-left: -6px; }
  .title:hover, .title:focus { border-color: var(--line); outline: none; }
  .meta { font-size: 13px; margin-bottom: 12px; }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(180px, 1fr)); gap: 14px; }
  figure { margin: 0; background: var(--panel); border: 1px solid var(--line); border-radius: 12px; overflow: hidden; }
  figure a { position: relative; display: block; aspect-ratio: 1; background: var(--panel-2); }
  figure img { width: 100%; height: 100%; object-fit: cover; display: block; }
  .n, .kind { position: absolute; top: 6px; font-size: 11px; padding: 1px 7px; border-radius: 999px; background: rgba(0, 0, 0, 0.6); color: #fff; }
  .n { left: 6px; }
  .kind { right: 6px; }
  figcaption { padding: 8px 10px 10px; font-size: 12px; }
  .facts { color: var(--muted); line-height: 1.5; margin-bottom: 6px; min-height: 36px; }
  figcaption input { width: 100%; font: inherit; font-size: 13px; color: var(--text); background: var(--bg); border: 1px solid var(--line);
    border-radius: 8px; padding: 6px 8px; }
  .panel { position: sticky; top: 12px; background: var(--panel); border: 1px solid var(--line); border-radius: 14px; padding: 16px;
    max-height: calc(100vh - 24px); overflow: auto; }
  .field { display: block; margin-bottom: 14px; }
  .field > span { display: block; font-size: 13px; color: var(--muted); margin-bottom: 6px; }
  textarea, .field input { width: 100%; font: inherit; color: var(--text); background: var(--bg); border: 1px solid var(--line);
    border-radius: 10px; padding: 8px 10px; resize: vertical; }
  textarea:focus, input:focus { outline: none; border-color: var(--accent); }
  .chips { display: flex; flex-wrap: wrap; gap: 6px; }
  .chip { border-radius: 999px; padding: 5px 12px; }
  .chip.small { font-size: 12px; padding: 3px 10px; }
  .chip.on { background: var(--accent); border-color: var(--accent); color: var(--accent-text, #fff); }
  .actions { display: grid; gap: 8px; padding-top: 4px; }
  .wide { width: 100%; padding: 10px; font-weight: 600; }
  .row { display: flex; flex-wrap: wrap; gap: 8px; }
  .row > button { flex: 1; }
  .setup { color: var(--accent); font-size: 13px; }
  .tiny { font-size: 12px; }
  .outputs { margin-top: 18px; border-top: 1px solid var(--line); padding-top: 12px; display: grid; gap: 10px; }
  .outhead { display: flex; justify-content: space-between; align-items: center; }
  h3 { margin: 0; font-size: 15px; }
  .out { background: var(--bg); border: 1px solid var(--line); border-radius: 10px; padding: 10px 12px; }
  .out header { display: flex; justify-content: space-between; gap: 8px; align-items: baseline; margin-bottom: 6px; }
  .content { white-space: pre-wrap; line-height: 1.7; font-size: 14px; max-height: 420px; overflow: auto; }
  .out .row { margin-top: 6px; }
  .out .row > button { flex: none; }
  button.link { background: none; border: 0; color: var(--accent); padding: 2px 4px; cursor: pointer; }
  button.link.danger { color: var(--bad); }
  .del { margin-top: 16px; }
  .bad { color: var(--bad); }
  .toast { position: fixed; left: 50%; bottom: calc(24px + env(safe-area-inset-bottom)); transform: translateX(-50%); z-index: 70;
    background: var(--panel-2); border: 1px solid var(--line); border-radius: 999px; padding: 8px 18px; max-width: 90vw;
    box-shadow: 0 8px 30px rgba(0, 0, 0, 0.4); font-size: 13px; }

  @media (max-width: 960px) {
    .layout { grid-template-columns: 1fr; }
    .panel { position: static; max-height: none; }
    .assets { order: 2; }
  }
  @media (max-width: 640px) {
    .grid { grid-template-columns: repeat(2, 1fr); gap: 8px; }
    .facts { display: none; }
    button { min-height: 40px; }
    .chip { padding: 7px 14px; }
  }
</style>

<script lang="ts">
  import { onMount } from 'svelte';
  import { ai, copyText, type AiSettings } from '$lib/ai/api';
  import AiTabs from '$lib/ai/AiTabs.svelte';

  let s = $state<AiSettings | null>(null);
  let apiKey = $state('');
  let msg = $state('');
  let testing = $state(false);
  let testResult = $state('');

  // Model names change often; these are starting points the user can edit.
  const templates = [
    { label: 'Ollama（本机）', kind: 'openai', base_url: 'http://127.0.0.1:11434/v1', model: 'qwen2.5vl:7b', local: true },
    { label: 'LM Studio（本机）', kind: 'openai', base_url: 'http://127.0.0.1:1234/v1', model: '', local: true },
    { label: '通义千问', kind: 'openai', base_url: 'https://dashscope.aliyuncs.com/compatible-mode/v1', model: 'qwen-vl-max', local: false },
    { label: 'OpenAI', kind: 'openai', base_url: 'https://api.openai.com/v1', model: '', local: false },
    { label: 'OpenRouter', kind: 'openai', base_url: 'https://openrouter.ai/api/v1', model: '', local: false },
    { label: 'Claude', kind: 'anthropic', base_url: 'https://api.anthropic.com', model: 'claude-sonnet-5-5', local: false }
  ] as const;

  onMount(async () => {
    s = await ai.settings();
  });

  function flash(t: string) {
    msg = t;
    setTimeout(() => msg === t && (msg = ''), 2500);
  }

  async function save(patch: Parameters<typeof ai.saveSettings>[0], note = '已保存') {
    try {
      s = await ai.saveSettings(patch);
      flash(note);
    } catch (e) {
      flash(String(e));
    }
  }

  function saveProvider() {
    if (!s) return;
    const p: Record<string, string> = { kind: s.provider.kind, base_url: s.provider.base_url, model: s.provider.model };
    if (apiKey) p.api_key = apiKey;
    apiKey = '';
    save({ provider: p });
  }

  function useTemplate(t: (typeof templates)[number]) {
    if (!s) return;
    s.provider.kind = t.kind;
    s.provider.base_url = t.base_url;
    if (t.model) s.provider.model = t.model;
  }

  async function test() {
    testing = true;
    testResult = '';
    try {
      const r = await ai.testProvider();
      testResult = `✓ ${r.model} 回复：“${r.reply.trim().slice(0, 60)}”（${(r.ms / 1000).toFixed(1)} 秒）`;
    } catch (e) {
      testResult = `✗ ${e}`;
    }
    testing = false;
  }

  async function copy(t: string) {
    flash((await copyText(t)) ? '已复制' : '复制失败，请手动选择复制');
  }

  const isLocal = $derived(!!s && /^(https?:\/\/)?(127\.0\.0\.1|localhost|\[::1\]|192\.168\.|10\.)/.test(s.provider.base_url));
  const desktopJson = $derived(s ? JSON.stringify(s.connect.claude_desktop, null, 2) : '');
</script>

<svelte:head><title>连接与隐私 · 栖光</title></svelte:head>

<div class="wrap">
  <header>
    <h1>AI 素材包</h1>
    <AiTabs />
  </header>

  {#if s}
    <section>
      <h2>隐私：交给 AI 的内容</h2>
      <p class="muted">只影响发给 AI 的元数据和预览图；原文件永远不会离开这台电脑，栖光也不会改动原文件。</p>
      <div class="form">
        <label>位置
          <select bind:value={s.privacy.gps} onchange={() => save({ privacy: s!.privacy })}>
            <option value="approx">约 1 公里精度（推荐）</option>
            <option value="exact">精确坐标</option>
            <option value="off">不发送位置</option>
          </select>
        </label>
        <label>文件名和路径
          <select bind:value={s.privacy.paths} onchange={() => save({ privacy: s!.privacy })}>
            <option value="folder">最后两级文件夹 + 文件名（推荐）</option>
            <option value="full">完整路径</option>
            <option value="off">都不发送</option>
          </select>
        </label>
        <label>预览图尺寸
          <select bind:value={s.privacy.image_edge} onchange={() => save({ privacy: s!.privacy })}>
            <option value={768}>768 px（省流量）</option>
            <option value={1024}>1024 px（推荐）</option>
            <option value={1536}>1536 px（看清细节）</option>
          </select>
        </label>
        <label class="check"><input type="checkbox" bind:checked={s.privacy.images} onchange={() => save({ privacy: s!.privacy })} /> 附带预览图</label>
        <label class="check"><input type="checkbox" bind:checked={s.privacy.camera} onchange={() => save({ privacy: s!.privacy })} /> 附带相机、镜头和曝光参数</label>
      </div>
    </section>

    <section>
      <h2>让栖光直接调用 AI 模型</h2>
      <p class="muted">选一个模板再改。本机模型（Ollama、LM Studio）不出这台电脑；云端服务会收到上面允许的元数据和预览图。需要支持图片的视觉模型。</p>
      <div class="templates">
        {#each templates as t (t.label)}
          <button class="chip" onclick={() => useTemplate(t)}>{t.label}{t.local ? ' 🔒' : ''}</button>
        {/each}
      </div>
      <div class="form">
        <label>接口类型
          <select bind:value={s.provider.kind}>
            <option value="">未配置</option>
            <option value="openai">OpenAI 兼容（Ollama、LM Studio、通义、OpenRouter…）</option>
            <option value="anthropic">Anthropic Claude</option>
          </select>
        </label>
        <label>接口地址<input type="text" bind:value={s.provider.base_url} placeholder="http://127.0.0.1:11434/v1" /></label>
        <label>模型<input type="text" bind:value={s.provider.model} placeholder="例如 qwen2.5vl:7b" /></label>
        <label>API Key
          <input type="password" bind:value={apiKey} placeholder={s.provider.api_key_set ? '已保存（留空不修改）' : isLocal ? '本机模型通常不需要' : 'sk-…'} autocomplete="off" />
        </label>
      </div>
      <div class="row">
        <button class="primary" onclick={saveProvider}>保存</button>
        <button disabled={testing || !s.provider.kind} onclick={test}>{testing ? '测试中…' : '测试连接'}</button>
        {#if s.provider.api_key_set}<button class="link danger" onclick={() => save({ provider: { api_key: '' } }, 'API Key 已清除')}>清除 API Key</button>{/if}
      </div>
      {#if testResult}<p class:bad={testResult.startsWith('✗')} class="result">{testResult}</p>{/if}
      {#if s.provider.kind && !isLocal}<p class="warn">⚠ 这是云端服务：点“生成”时，素材包的说明、元数据和预览图会发送给它。</p>{/if}
    </section>

    <section>
      <h2>开放给 AI 应用（MCP）</h2>
      <p class="muted">
        开启后，Claude Desktop、Claude Code、Cursor、Cherry Studio 等支持 MCP 的 AI 应用可以读取你的素材包、检索照片、了解你的影像脉络，
        并把写好的文案和对你的了解存回栖光。只有持有下面令牌的应用能连接。
      </p>
      <label class="check big"><input type="checkbox" bind:checked={s.mcp_enabled} onchange={() => save({ mcp_enabled: s!.mcp_enabled })} /> 开启 MCP 接口</label>
      <label class="check"><input type="checkbox" bind:checked={s.mcp_write} onchange={() => save({ mcp_write: s!.mcp_write })} /> 允许 AI 保存结果、记住画像、打标签、导出到 Obsidian（不会改动原文件）</label>

      {#if s.mcp_enabled}
        <h3>Claude Desktop</h3>
        <p class="muted small">设置 → 开发者 → 编辑配置，把下面内容合并进 <code>claude_desktop_config.json</code>，重启 Claude。栖光需要保持运行。</p>
        <div class="code"><pre>{desktopJson}</pre><button onclick={() => copy(desktopJson)}>复制</button></div>

        <h3>Claude Code</h3>
        <div class="code"><pre>{s.connect.claude_code}</pre><button onclick={() => copy(s!.connect.claude_code)}>复制</button></div>

        <h3>其他支持 HTTP 的应用</h3>
        <div class="code"><pre>地址：{s.connect.mcp_url}
请求头：{s.connect.http_header}</pre><button onclick={() => copy(`${s!.connect.mcp_url}\n${s!.connect.http_header}`)}>复制</button></div>

        <div class="row">
          <button onclick={() => confirm('换新令牌后，已连接的应用需要更新配置。继续？') && ai.newToken().then((x) => ((s = x), flash('已更换令牌')))}>更换令牌</button>
        </div>
        <p class="muted small">连接后可以试着对 AI 说：“看看栖光里最新的素材包，帮我写小红书和朋友圈文案并存回去”，或“根据我 2019 年的照片写一份人生脉络”。</p>
      {/if}
    </section>

    <section id="obsidian">
      <h2>Obsidian</h2>
      <p class="muted">素材包会写成笔记（含属性、预览图和 AI 结果），并维护一份“栖光 时间线”。重新导出只替换栖光生成的部分，你在笔记里写的其他内容会保留。</p>
      <div class="form">
        <label>Obsidian 库文件夹<input type="text" bind:value={s.obsidian_vault} placeholder="例如 D:\Notes\MyVault" /></label>
        <label>写入子文件夹<input type="text" bind:value={s.obsidian_folder} placeholder="栖光" /></label>
        <label>笔记里“在栖光中打开”的地址<input type="text" bind:value={s.public_url} placeholder="留空用 http://127.0.0.1:7878" /></label>
      </div>
      <div class="row">
        <button class="primary" onclick={() => save({ obsidian_vault: s!.obsidian_vault, obsidian_folder: s!.obsidian_folder, public_url: s!.public_url })}>保存</button>
      </div>
    </section>
  {/if}
</div>

{#if msg}<div class="toast" role="status">{msg}</div>{/if}

<style>
  .wrap { max-width: 860px; margin: 0 auto; padding: 16px clamp(12px, 3vw, 28px) 80px; }
  header { display: flex; flex-wrap: wrap; gap: 12px 20px; align-items: center; margin-bottom: 20px; }
  h1 { font-size: 22px; font-weight: 600; margin: 0; }
  section { background: var(--panel); border: 1px solid var(--line); border-radius: 14px; padding: 18px 20px; margin-bottom: 16px; }
  h2 { font-size: 17px; margin: 0 0 6px; }
  h3 { font-size: 14px; margin: 18px 0 6px; }
  p { line-height: 1.7; margin: 0 0 12px; }
  .small { font-size: 12px; }
  .form { display: grid; grid-template-columns: repeat(auto-fit, minmax(240px, 1fr)); gap: 12px 16px; margin-bottom: 12px; }
  .form label:not(.check) { display: grid; gap: 4px; font-size: 13px; color: var(--muted); }
  input[type='text'], input[type='password'], select { font: inherit; color: var(--text); background: var(--bg); border: 1px solid var(--line);
    border-radius: 8px; padding: 7px 10px; width: 100%; }
  .check { display: flex; gap: 8px; align-items: center; font-size: 14px; margin: 6px 0; }
  .check.big { font-weight: 600; }
  .templates { display: flex; flex-wrap: wrap; gap: 6px; margin-bottom: 12px; }
  .chip { border-radius: 999px; padding: 4px 12px; font-size: 13px; }
  .row { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
  .result { margin: 10px 0 0; font-size: 13px; }
  .warn { color: var(--warn); font-size: 13px; margin: 10px 0 0; }
  .bad { color: var(--bad); }
  .code { position: relative; background: var(--bg); border: 1px solid var(--line); border-radius: 10px; margin-bottom: 8px; }
  .code pre { margin: 0; padding: 10px 12px; padding-right: 70px; overflow-x: auto; font-family: Consolas, 'Cascadia Mono', monospace; font-size: 12px;
    white-space: pre-wrap; word-break: break-all; }
  .code button { position: absolute; top: 6px; right: 6px; padding: 3px 10px; font-size: 12px; }
  code { font-family: Consolas, monospace; font-size: 12px; }
  button.link { background: none; border: 0; color: var(--accent); }
  button.link.danger { color: var(--bad); }
  .toast { position: fixed; left: 50%; bottom: calc(24px + env(safe-area-inset-bottom)); transform: translateX(-50%); z-index: 70;
    background: var(--panel-2); border: 1px solid var(--line); border-radius: 999px; padding: 8px 18px; font-size: 13px; }
  @media (max-width: 640px) {
    section { padding: 14px; border-radius: 12px; }
    button { min-height: 40px; }
  }
</style>

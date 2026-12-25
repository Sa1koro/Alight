<script lang="ts">
  // Local AI: switch features on, choose the model, follow the downloads and the work.
  import { onMount } from 'svelte';
  import { smart, fmtBytes, type SmartStatus, type SmartTask, type SmartSettings, type SmartFailure } from './api';
  import { toast } from './ui.svelte';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import Pause from '@lucide/svelte/icons/pause';
  import Play from '@lucide/svelte/icons/play';
  import RefreshCw from '@lucide/svelte/icons/refresh-cw';

  const HUB = 'https://huggingface.co';
  const MIRROR = 'https://hf-mirror.com';

  let s = $state<SmartStatus | null>(null);
  let error = $state('');
  let busy = $state(false);
  let failures = $state<SmartFailure[] | null>(null);
  let hub = $state('');

  let asked = 0;
  async function load() {
    const my = ++asked;
    try {
      const r = await smart.status();
      if (my === asked) s = r;
      error = '';
    } catch (e) {
      error = String(e);
    }
  }
  onMount(() => {
    load().then(() => (hub = s?.settings.hub ?? ''));
    // Counting everything takes a moment in a large library: often only while something moves.
    let t: ReturnType<typeof setTimeout>;
    const tick = async () => {
      if (!busy && document.visibilityState === 'visible') await load();
      t = setTimeout(tick, s && ['download', 'work', 'waiting', 'group'].includes(s.phase.name) ? 1500 : 5000);
    };
    t = setTimeout(tick, 1500);
    return () => clearTimeout(t);
  });

  async function save(patch: Partial<SmartSettings>) {
    busy = true;
    asked++;
    try {
      s = await smart.save(patch);
      hub = s.settings.hub;
    } catch (e) {
      toast(String(e), 'error');
    }
    busy = false;
  }

  const features: { key: SmartTask; name: string; about: string }[] = [
    { key: 'clip', name: '智能搜索', about: '用一句话找照片，例如“海边的狗”“雪山日落”，还能找相似的照片。' },
    { key: 'faces', name: '人物', about: '找出照片里的人脸，把同一个人归到一起。' },
    { key: 'text', name: '图中文字', about: '认出截图、路牌、文档里的文字，搜索框里就能搜到。' }
  ];
  function toggle(key: SmartTask) {
    if (!s) return;
    const on = !s.settings[key];
    if (on && !s.tasks[key].installed) {
      const mb = key === 'clip' ? s.models.find((m) => m.id === s!.settings.clip_model)!.mb : key === 'faces' ? 190 : 30;
      const size = mb >= 1000 ? `${(mb / 1000).toFixed(1)} GB` : `${mb} MB`;
      const terms = key === 'faces' ? '\n\n人脸模型（InsightFace buffalo_l）只允许个人非商业使用。' : '';
      if (!confirm(`第一次开启要下载约 ${size} 的模型，放在库目录里。\n\n识别全部在这台电脑上进行，照片不会上传。${terms}`)) return;
    }
    save({ [key]: on });
  }
  function chooseModel(id: string) {
    const m = s?.models.find((m) => m.id === id);
    if (!m || !s) return;
    if (s.settings.clip && !confirm(`换成“${m.name}”模型？\n\n如果还没下载过，需要下载约 ${(m.mb / 1000).toFixed(1)} GB，然后所有照片要重新识别一遍。`)) return;
    save({ clip_model: id });
  }
  async function clear(key: SmartTask, name: string) {
    const extra = key === 'faces' ? '包括你给人物起的名字和手动的修改，' : '';
    if (!confirm(`清除「${name}」已经识别出来的结果？\n\n${extra}清除后不能恢复，照片本身不受影响。`)) return;
    try {
      await smart.clear(key);
      toast('已清除');
      load();
    } catch (e) {
      toast(String(e), 'error');
    }
  }
  async function retry() {
    const r = await smart.retry().catch((e) => (toast(String(e), 'error'), null));
    if (r) {
      toast(`重新识别 ${r.retried} 个结果`);
      failures = null;
      load();
    }
  }
  async function cleanup() {
    const r = await smart.cleanup().catch((e) => (toast(String(e), 'error'), null));
    if (r) toast(`释放了 ${fmtBytes(r.freed)}`);
    load();
  }

  const any = $derived(!!s && features.some((f) => s!.settings[f.key]));
  const failed = $derived(s ? features.reduce((n, f) => n + (s!.tasks[f.key].counts?.failed ?? 0), 0) : 0);
  /** Time left, from the slowest feature and the measured speed. */
  const left = $derived.by(() => {
    if (!s || s.phase.name !== 'work' || !s.speed) return '';
    const open = Math.max(...features.map((f) => (s!.tasks[f.key].counts ? s!.tasks[f.key].counts!.total - s!.tasks[f.key].counts!.done : 0)));
    const m = open / s.speed;
    return m < 2 ? '' : m < 90 ? `，大约还要 ${Math.round(m)} 分钟` : `，大约还要 ${Math.round(m / 60)} 小时`;
  });
</script>

{#if error}<p class="bad small">{error}</p>{/if}
{#if !s}
  {#if !error}<p class="muted small"><LoaderCircle size={14} class="spin" /> 正在读取…</p>{/if}
{:else}
  <p class="muted small lead">全部在这台电脑上完成，照片不会上传。只读取照片，结果存在栖光的数据库里。</p>
  {#each features as f (f.key)}
    {@const t = s.tasks[f.key]}
    <div class="feature">
      <label class="main">
        <input type="checkbox" checked={s.settings[f.key]} disabled={busy} onclick={(e) => (e.preventDefault(), toggle(f.key))} />
        <span><b>{f.name}</b><br /><span class="muted small">{f.about}</span></span>
      </label>
      {#if t.counts}
        <div class="count">
          <div class="muted small tnum">{t.counts.done.toLocaleString()} / {t.counts.total.toLocaleString()}</div>
          <div class="bar"><span style:width="{t.counts.total ? (t.counts.done / t.counts.total) * 100 : 0}%"></span></div>
        </div>
      {:else}
        <button class="link small" onclick={() => clear(f.key, f.name)}>清除旧结果</button>
      {/if}
    </div>
  {/each}

  {#if any}
    <div class="phase">
      {#if s.phase.name === 'error'}
        <p class="bad">{s.phase.detail}</p>
        <button onclick={() => save({ paused: false })} disabled={busy}><RefreshCw size={14} />重试</button>
      {:else if s.phase.name === 'paused' || s.settings.paused}
        <span class="muted">已暂停</span>
        <button onclick={() => save({ paused: false })} disabled={busy}><Play size={14} />继续</button>
      {:else if s.phase.name === 'done'}
        <span class="good">全部识别完了</span><span class="muted small">新照片扫描进来以后会自动识别</span>
      {:else}
        <div class="now">
          <div><LoaderCircle size={14} class="spin" />
            {#if s.phase.name === 'download'}正在下载{s.phase.detail}
              <span class="muted tnum">{s.download.total ? `${fmtBytes(s.download.done)} / ${fmtBytes(s.download.total)}` : ''}</span>
            {:else if s.phase.name === 'waiting'}等扫描和缩略图做完再开始
            {:else if s.phase.name === 'group'}正在把同一个人的脸归到一起
            {:else if s.phase.name === 'work'}正在识别，{s.gpu ? '使用显卡' : '使用处理器'}<span class="muted tnum">{s.speed ? `，每分钟 ${s.speed.toLocaleString()} 张` : ''}{left}</span>
            {:else}正在准备{/if}
          </div>
          {#if s.phase.name === 'download' && s.download.total}<div class="bar"><span style:width="{(s.download.done / s.download.total) * 100}%"></span></div>{/if}
        </div>
        <button onclick={() => save({ paused: true })} disabled={busy}><Pause size={14} />暂停</button>
      {/if}
    </div>
    {#if failed}
      <div class="failed small">
        <span class="warn">{failed.toLocaleString()} 个结果没有识别成功</span>
        <button class="link small" onclick={async () => (failures = failures ? null : await smart.failures().catch(() => []))}>{failures ? '收起' : '查看原因'}</button>
        <button class="link small" onclick={retry}>重新识别</button>
      </div>
      {#if failures}
        <ul class="small">{#each failures as x}<li><b>{x.name ?? x.asset}</b>（{features.find((f) => f.key === x.task)?.name}）：{x.error}</li>{/each}</ul>
      {/if}
    {/if}
  {/if}

  <details>
    <summary class="muted small">模型和下载</summary>
    <h3>智能搜索用的模型</h3>
    {#each s.models as m (m.id)}
      <label class="model">
        <input type="radio" name="clip-model" checked={s.settings.clip_model === m.id} disabled={busy} onclick={(e) => (e.preventDefault(), chooseModel(m.id))} />
        <span><b>{m.name}</b> <span class="muted small tnum">约 {(m.mb / 1000).toFixed(1)} GB</span><br /><span class="muted small">{m.note}</span></span>
      </label>
    {/each}
    <h3>下载地址</h3>
    <p class="muted small">搜索和人物的模型来自 Hugging Face。连不上时可以换成国内镜像，下载走和地图一样的代理设置。</p>
    <div class="hub">
      <button class="chip" class:on={s.settings.hub === HUB} onclick={() => save({ hub: HUB })} disabled={busy}>Hugging Face</button>
      <button class="chip" class:on={s.settings.hub === MIRROR} onclick={() => save({ hub: MIRROR })} disabled={busy}>国内镜像 hf-mirror.com</button>
      <input type="text" bind:value={hub} placeholder={HUB} aria-label="下载地址" onkeydown={(e) => e.key === 'Enter' && save({ hub })} />
      <button onclick={() => save({ hub })} disabled={busy || hub.trim() === s.settings.hub}>保存</button>
    </div>
    <label class="model"><input type="checkbox" checked={s.settings.gpu} disabled={busy} onchange={(e) => save({ gpu: e.currentTarget.checked })} />
      <span>用显卡识别<br /><span class="muted small">快很多。玩游戏或剪视频时嫌卡，可以先暂停，或者关掉它改用处理器。</span></span></label>
    <p class="muted small">正在用的模型占 {fmtBytes(s.bytes)}。{#if s.unused_bytes}没在用的占 {fmtBytes(s.unused_bytes)}。 <button class="link small" onclick={cleanup}>删除没在用的模型</button>{/if}</p>
  </details>
{/if}

<style>
  .lead { margin: 0 0 6px; line-height: 1.65; }
  .feature { display: flex; align-items: center; gap: 16px; padding: 12px 2px; border-top: 1px solid var(--line); }
  .main, .model { display: flex; gap: 12px; align-items: flex-start; cursor: pointer; flex: 1; min-width: 0; line-height: 1.55; }
  .main input, .model input { margin-top: 3px; flex: none; }
  .count { width: 150px; flex: none; text-align: right; }
  .bar { height: 5px; border-radius: 5px; background: var(--panel-3); margin-top: 5px; overflow: hidden; }
  .bar span { display: block; height: 100%; background: var(--accent); transition: width .4s; }
  .phase { display: flex; align-items: center; gap: 12px; flex-wrap: wrap; border-top: 1px solid var(--line); padding: 12px 2px 4px; }
  .phase p { margin: 0; flex: 1; min-width: 200px; }
  .phase button { margin-left: auto; }
  .now { flex: 1; min-width: 0; }
  .now :global(svg) { vertical-align: -2px; margin-right: 4px; }
  .failed { display: flex; align-items: baseline; gap: 12px; }
  ul { margin: 6px 0; padding-left: 18px; max-height: 220px; overflow: auto; color: var(--muted); }
  details { margin-top: 12px; } summary { cursor: pointer; }
  h3 { font-size: 13px; margin: 16px 0 6px; }
  .model { padding: 6px 2px; }
  .hub { display: flex; gap: 8px; flex-wrap: wrap; align-items: center; margin: 8px 0 12px; }
  .hub input { flex: 1; min-width: 180px; }
  @media (max-width: 760px) { .count { width: 96px; } .feature { gap: 10px; } }
</style>

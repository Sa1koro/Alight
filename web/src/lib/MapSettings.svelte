<script lang="ts">
  // Map source, proxy, offline packs and tile cache. Used in the settings page and as a sheet on the map.
  import { onMount } from 'svelte';
  import { ApiError, mapApi, fmtBytes, type MapConfig, type MapOffline, type MapPatch, type MapTest } from './api';
  import { toast } from './ui.svelte';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import CircleCheck from '@lucide/svelte/icons/circle-check';
  import CircleAlert from '@lucide/svelte/icons/circle-alert';
  import X from '@lucide/svelte/icons/x';
  import Plus from '@lucide/svelte/icons/plus';
  import Package from '@lucide/svelte/icons/package';

  let { onchanged }: { onchanged?: () => void } = $props();

  let cfg = $state<MapConfig | null>(null);
  let missing = $state(false);
  let loadError = $state('');
  // What is being edited; saved with one button so a half-typed address never breaks the map.
  let source = $state('');
  let template = $state('');
  let key = $state('');
  let customCoord = $state<'wgs84' | 'gcj02'>('wgs84');
  let proxyMode = $state<'system' | 'direct' | 'custom'>('system');
  let proxyUrl = $state('');
  let busy = $state<'test' | 'save' | 'cache' | 'offline' | null>(null);
  let test = $state<MapTest | null>(null);
  let offlinePath = $state('');

  const proxy = $derived(proxyMode === 'system' ? '' : proxyMode === 'direct' ? 'direct' : proxyUrl.trim());
  const draft = $derived<MapPatch>({ source, url_template: template.trim(), key: key.trim(), proxy, custom_coord: customCoord });
  const preset = $derived(cfg?.presets.find((p) => p.id === source));
  const isOffline = $derived(source.startsWith('offline:'));
  const dirty = $derived(
    !!cfg &&
      (source !== cfg.source ||
        template.trim() !== (cfg.url_template ?? '') ||
        key.trim() !== (cfg.key ?? '') ||
        proxy !== (cfg.proxy ?? '') ||
        (source === 'custom' && customCoord !== (cfg.custom_coord === 'gcj02' ? 'gcj02' : 'wgs84')))
  );
  const invalid = $derived(
    source === 'custom' && !(template.includes('{z}') && template.includes('{x}') && /\{-?y\}/.test(template))
      ? '自定义地址里要包含 {z}、{x}、{y}'
      : preset?.needs_key && !key.trim()
        ? '这个地图源需要填写密钥'
        : proxyMode === 'custom' && !isOffline && !/^(https?|socks5h?):\/\/.+/.test(proxyUrl.trim())
          ? '代理地址要以 http:// 或 socks5:// 开头'
          : ''
  );

  function adopt(c: MapConfig) {
    cfg = c;
    source = c.source;
    template = c.url_template ?? '';
    key = c.key ?? '';
    customCoord = c.custom_coord === 'gcj02' ? 'gcj02' : 'wgs84';
    proxyMode = !c.proxy ? 'system' : c.proxy === 'direct' ? 'direct' : 'custom';
    if (proxyMode === 'custom') proxyUrl = c.proxy;
  }
  const zooms = (o: MapOffline) => (o.min_zoom !== null && o.max_zoom !== null ? `${o.min_zoom}–${o.max_zoom} 级 · ` : '');
  async function load() {
    try {
      const c = await mapApi.config();
      // An older server has no such endpoint (and may answer with something else entirely).
      if (!Array.isArray(c?.presets)) throw new ApiError('', 404);
      adopt(c);
      loadError = '';
    } catch (e) {
      if (e instanceof ApiError && (e.status === 404 || e.status === 405)) missing = true;
      else loadError = String(e);
    }
  }
  onMount(load);

  async function runTest() {
    busy = 'test';
    test = null;
    try {
      test = await mapApi.test(draft);
    } catch (e) {
      test = { ok: false, ms: 0, bytes: 0, error: String(e) };
    }
    busy = null;
  }
  async function save() {
    busy = 'save';
    try {
      adopt(await mapApi.save(draft));
      test = null;
      toast('地图设置已保存');
      onchanged?.();
    } catch (e) {
      toast(String(e), 'error');
    }
    busy = null;
  }
  async function clearCache() {
    busy = 'cache';
    try {
      await mapApi.clearCache();
      adopt(await mapApi.config());
      toast('地图缓存已清空');
      onchanged?.();
    } catch (e) {
      toast(String(e), 'error');
    }
    busy = null;
  }
  async function addOffline() {
    busy = 'offline';
    try {
      await mapApi.addOffline(offlinePath.trim());
      offlinePath = '';
      // Keep what is being edited above; only the pack list changes.
      cfg = await mapApi.config();
      toast('离线地图包已添加，在上面的地图来源里选它即可使用');
    } catch (e) {
      toast(String(e), 'error');
    }
    busy = null;
  }
  async function removeOffline(name: string) {
    busy = 'offline';
    try {
      await mapApi.removeOffline(name);
      const wasActive = cfg?.source === `offline:${name}`;
      const editing = source;
      adopt(await mapApi.config());
      if (editing !== `offline:${name}`) source = editing;
      toast('已从列表移除（硬盘上的文件没有删除）');
      if (wasActive) onchanged?.();
    } catch (e) {
      toast(String(e), 'error');
    }
    busy = null;
  }
</script>

{#if missing}
  <p class="muted small">当前运行的后台版本还不支持地图设置，更新栖光后这里会出现地图源、代理和离线地图的选项。</p>
{:else if loadError && !cfg}
  <p class="bad small">{loadError} <button class="link" onclick={load}>重试</button></p>
{:else if !cfg}
  <p class="muted small"><LoaderCircle size={14} class="spin" /> 正在读取…</p>
{:else}
  <div class="ms">
    <p class="muted small lead">
      地图图片由栖光后台统一下载并缓存，手机通过局域网访问时不需要自己联网；看过的区域断网后仍能显示。加载不出来时，换一个地图源或者给后台指定代理。
    </p>

    {#if cfg.problem}
      <p class="bad small res"><CircleAlert size={15} />当前保存的地图来源用不了：{cfg.problem}</p>
    {/if}

    <h3>地图来源</h3>
    <div class="list" role="radiogroup" aria-label="地图来源">
      {#each cfg.presets as p (p.id)}
        <label class="opt" class:on={source === p.id}>
          <input type="radio" name="map-source" value={p.id} bind:group={source} />
          <span class="nm">{p.name}</span>
          {#if p.needs_key}<span class="tag">需要密钥</span>{/if}
          {#if p.coord === 'gcj02'}<span class="tag" title="使用国内的偏移坐标，栖光会自动换算照片位置">国内坐标</span>{/if}
          <span class="at">{p.attribution}</span>
        </label>
      {/each}
      {#each cfg.offline as o (o.name)}
        <label class="opt" class:on={source === `offline:${o.name}`} class:off={!o.usable}>
          <input type="radio" name="map-source" value={`offline:${o.name}`} bind:group={source} disabled={!o.usable} />
          <span class="nm"><Package size={14} />离线包 · {o.name}</span>
          {#if o.coord === 'gcj02'}<span class="tag">国内坐标</span>{/if}
          <span class="at">{o.usable ? `${zooms(o)}${fmtBytes(o.bytes)}` : '不能使用'}</span>
        </label>
      {/each}
      <label class="opt" class:on={source === 'custom'}>
        <input type="radio" name="map-source" value="custom" bind:group={source} />
        <span class="nm">自定义地址</span>
        <span class="at">任何提供 XYZ 瓦片的服务</span>
      </label>
    </div>
    {#if source === 'custom'}
      <input class="wide" type="text" bind:value={template} placeholder={'https://example.com/tiles/{z}/{x}/{y}.png'} spellcheck="false" aria-label="自定义地图地址" />
      <label class="row small">
        <span class="muted">这个地图用的坐标</span>
        <select bind:value={customCoord}>
          <option value="wgs84">国际标准（WGS-84，绝大多数地图）</option>
          <option value="gcj02">国内偏移坐标（GCJ-02，高德、腾讯等）</option>
        </select>
      </label>
    {/if}
    {#if preset?.needs_key || (source === 'custom' && template.includes('{key}'))}
      <input class="wide" type="text" bind:value={key} placeholder="地图服务的密钥（key / token）" spellcheck="false" autocomplete="off" />
    {/if}

    {#if !isOffline}
      <h3>网络代理</h3>
      <div class="seg" role="radiogroup" aria-label="网络代理">
        <button class:on={proxyMode === 'system'} onclick={() => (proxyMode = 'system')}>跟随系统代理</button>
        <button class:on={proxyMode === 'direct'} onclick={() => (proxyMode = 'direct')}>不使用代理</button>
        <button class:on={proxyMode === 'custom'} onclick={() => (proxyMode = 'custom')}>指定代理</button>
      </div>
      {#if proxyMode === 'custom'}
        <input class="wide" type="text" bind:value={proxyUrl} placeholder="socks5://127.0.0.1:10808 或 http://127.0.0.1:7890" spellcheck="false" />
        <p class="muted small">填代理软件里显示的本地监听地址和端口。下载地图的是栖光后台，不是浏览器，所以只开浏览器代理不会生效。</p>
      {:else if proxyMode === 'system'}
        <p class="muted small">
          {#if cfg.system_proxy}
            现在检测到的系统代理是 <span class="mono">{cfg.system_proxy}</span>。
          {:else if cfg.system_proxy_note}
            <span class="warn">{cfg.system_proxy_note}。</span>
          {:else}
            现在没有检测到系统代理，等同于直接连接。
          {/if}
          代理软件如果没有接管 Windows 的系统代理（例如只开了浏览器插件或分应用代理），请改用“指定代理”，填它的本地端口。
        </p>
      {/if}
    {/if}

    <div class="acts">
      <button onclick={runTest} disabled={busy !== null || !!invalid}>
        {#if busy === 'test'}<LoaderCircle size={15} class="spin" />正在测试…{:else}测试连接{/if}
      </button>
      <button class="primary" onclick={save} disabled={busy !== null || !dirty || !!invalid}>保存</button>
      {#if invalid}
        <span class="warn small">{invalid}</span>
      {:else if test}
        {#if test.ok}
          <span class="good small res"><CircleCheck size={15} />能加载地图，用时 {test.ms} 毫秒</span>
        {:else}
          <span class="bad small res"><CircleAlert size={15} />加载失败：{test.error ?? '未知原因'}</span>
        {/if}
      {:else if dirty}
        <span class="muted small">有未保存的修改</span>
      {/if}
    </div>

    <h3>离线地图包</h3>
    <p class="muted small">
      没有网络也能看地图。支持栅格 MBTiles 文件（.mbtiles，里面是 png / jpg / webp 图片），可以用 MOBAC、QGIS 等工具制作，或下载现成的。添加只是登记文件位置，不会复制或修改它。
      联网失败时，仅使用标明相同图源和坐标系的离线包补图。其他离线包可在上方单独选用。
    </p>
    {#each cfg.offline as o (o.name)}
      <div class="pack">
        <Package size={16} />
        <div class="pm">
          <div>{o.name} <span class="muted small">{zooms(o)}{fmtBytes(o.bytes)}{o.format ? ` · ${o.format}` : ''}
            {#if o.scheme} · {o.scheme.toUpperCase()} · {o.coord === 'gcj02' ? 'GCJ-02' : 'WGS-84'}{/if}</span></div>
          <div class="mono path">{o.path}</div>
          {#if !o.usable}<div class="warn small">{o.problem ?? '文件打不开或格式不支持'}</div>{/if}
        </div>
        {#if o.external}
          <button class="icon" onclick={() => removeOffline(o.name)} disabled={busy !== null} title="从列表移除（不删除文件）" aria-label="移除 {o.name}"><X size={16} /></button>
        {:else}
          <span class="muted small nowrap" title="放在地图文件夹里的离线包会自动出现在这里；不想用了，把文件从那个文件夹移走即可">在地图文件夹里</span>
        {/if}
      </div>
    {/each}
    <div class="add">
      <input type="text" bind:value={offlinePath} placeholder={'离线包文件的完整路径，例如 D:\\Maps\\china.mbtiles'} spellcheck="false" onkeydown={(e) => e.key === 'Enter' && offlinePath.trim() && addOffline()} />
      <button onclick={addOffline} disabled={busy !== null || !offlinePath.trim()}><Plus size={15} />添加</button>
    </div>
    <p class="muted small">也可以把 .mbtiles 文件直接放进地图文件夹：<span class="mono">{cfg.offline_dir}</span></p>

    <h3>缓存</h3>
    <div class="cache">
      <span class="tnum">已缓存 {cfg.cache.tiles.toLocaleString()} 张地图图片，占用 {fmtBytes(cfg.cache.bytes)}</span>
      <button onclick={clearCache} disabled={busy !== null || !cfg.cache.tiles}>清空缓存</button>
    </div>
  </div>
{/if}

<style>
  .ms { display: flex; flex-direction: column; gap: 8px; }
  .lead { line-height: 1.7; margin: 0; }
  h3 { font-size: 13px; font-weight: 600; margin: 12px 0 2px; color: var(--text); }
  p { margin: 0; line-height: 1.6; }
  .list { display: flex; flex-direction: column; border: 1px solid var(--line); border-radius: 12px; overflow: hidden; }
  .opt { display: flex; align-items: center; gap: 8px; padding: 10px 12px; cursor: pointer; border-top: 1px solid var(--line); min-width: 0; }
  .opt:first-child { border-top: 0; }
  .opt:hover { background: var(--panel-2); }
  .opt.on { background: var(--accent-soft); }
  .opt.off { opacity: .55; cursor: default; }
  .nm { display: inline-flex; align-items: center; gap: 6px; font-size: 14px; white-space: nowrap; }
  .at { flex: 1; min-width: 0; text-align: right; font-size: 12px; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .tag { font-size: 11px; padding: 1px 7px; border-radius: 999px; background: var(--panel-3); color: var(--muted); white-space: nowrap; }
  .wide { width: 100%; font-family: 'Cascadia Mono', Consolas, ui-monospace, monospace; font-size: 12.5px; }
  .seg { display: inline-flex; align-self: flex-start; background: var(--bg-2); border: 1px solid var(--line); border-radius: 10px; padding: 3px; gap: 2px; flex-wrap: wrap; }
  .seg button { border: 0; background: transparent; padding: 6px 14px; border-radius: 7px; font-size: 13px; color: var(--muted); }
  .seg button.on { background: var(--panel-3); color: var(--text); }
  .acts { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; margin-top: 8px; }
  .res { display: inline-flex; align-items: center; gap: 5px; }
  .pack { display: flex; align-items: center; gap: 10px; padding: 8px 4px; border-top: 1px solid var(--line); }
  .pm { flex: 1; min-width: 0; }
  .path { color: var(--muted); word-break: break-all; }
  .add { display: flex; gap: 8px; }
  .add input { flex: 1; min-width: 0; }
  .row { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .row select { flex: 1; min-width: 200px; }
  .nowrap { white-space: nowrap; }
  .cache { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; font-size: 13px; }
</style>

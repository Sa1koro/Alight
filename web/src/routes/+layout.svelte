<script lang="ts">
  import '../app.css';
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { onMount } from 'svelte';
  import Viewer from '$lib/Viewer.svelte';
  import { viewer } from '$lib/viewer-state.svelte';
  import Slideshow from '$lib/Slideshow.svelte';
  import { slideshow } from '$lib/slideshow-state.svelte';
  import { server, watchStatus, stageName } from '$lib/server.svelte';
  import { nav, isActive } from '$lib/nav';
  import { ui, initUi, setTheme, toasts, save } from '$lib/ui.svelte';
  import { chrome, typing } from '$lib/chrome.svelte';
  import { filter, activeCount } from '$lib/filter.svelte';
  import Sheet from '$lib/Sheet.svelte';
  import FilterPanel from '$lib/FilterPanel.svelte';
  import Search from '@lucide/svelte/icons/search';
  import SlidersHorizontal from '@lucide/svelte/icons/sliders-horizontal';
  import Ellipsis from '@lucide/svelte/icons/ellipsis';
  import ArrowLeft from '@lucide/svelte/icons/arrow-left';
  import X from '@lucide/svelte/icons/x';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import PanelLeft from '@lucide/svelte/icons/panel-left';
  import Keyboard from '@lucide/svelte/icons/keyboard';
  import Sun from '@lucide/svelte/icons/sun';
  import Moon from '@lucide/svelte/icons/moon';
  import Monitor from '@lucide/svelte/icons/monitor';

  let { children } = $props();
  const status = $derived(server.status);

  onMount(() => {
    initUi();
    return watchStatus();
  });

  // Back gesture / button closes the viewer (it pushed a history entry when it opened).
  $effect(() => {
    if (!page.state.viewer && viewer.id !== null) viewer.id = null;
  });

  $effect(() => {
    if (!page.state.slideshow && slideshow.show) slideshow.show = null;
  });

  const path = $derived(page.url.pathname);
  const filterable = $derived(path === '/' || path === '/map' || path === '/folders' || path === '/search');
  /** Here the box describes the picture instead of filtering by words. */
  const describing = $derived(path === '/search');
  const current = $derived(nav.find((n) => isActive(n.href, path)));
  const running = $derived(!!status?.progress.running);
  const pct = $derived(status && status.progress.total ? Math.min(100, (status.progress.done / status.progress.total) * 100) : null);

  // Search box: shared filter text, applied after a short pause.
  let q = $state('');
  let qTimer: ReturnType<typeof setTimeout>;
  $effect(() => {
    // Keep the box in sync when the chip is cleared elsewhere.
    const fq = describing ? (page.url.searchParams.get('text') ?? '') : (filter.f.q ?? '');
    if (fq !== q.trim() && document.activeElement !== searchEl) q = fq;
  });
  function onSearch() {
    clearTimeout(qTimer);
    if (describing) return;
    qTimer = setTimeout(() => (filter.f = { ...filter.f, q: q.trim() || undefined }), 300);
  }
  /** Enter: look for pictures that match the description. The words stop being a filter then. */
  function describe(e?: KeyboardEvent) {
    if (e && (e.key !== 'Enter' || e.isComposing)) return;
    const text = q.trim();
    if (!text) {
      if (describing) goto('/search', { keepFocus: true });
      return;
    }
    clearTimeout(qTimer);
    if (filter.f.q) filter.f = { ...filter.f, q: undefined };
    if (ui.compact) searchEl?.blur();
    goto(`/search?text=${encodeURIComponent(text)}`, { keepFocus: !ui.compact });
  }
  function clearSearch() {
    q = '';
    if (describing) goto('/search', { keepFocus: true });
    else onSearch();
  }
  const placeholder = $derived(describing ? '描述画面，例如：海边的狗' : '搜索地点、人物、标签、备注、图中文字或文件名');
  let searchEl = $state<HTMLInputElement>();
  let searchOpen = $state(false); // phone: the top bar turns into a search field
  $effect(() => {
    if (chrome.searchFocus) {
      if (ui.compact) searchOpen = true;
      setTimeout(() => searchEl?.focus(), 0);
    }
  });
  function closeSearch() {
    searchOpen = false;
    if (q && !describing) {
      q = '';
      filter.f = { ...filter.f, q: undefined };
    }
  }

  let moreOpen = $state(false);

  function onkey(e: KeyboardEvent) {
    if (viewer.id !== null) return;
    if ((e.key === 'k' && (e.ctrlKey || e.metaKey)) || (e.key === '/' && !typing(e))) {
      if (!filterable) return;
      e.preventDefault();
      chrome.searchFocus++;
    } else if (e.key === '?' && !typing(e)) {
      chrome.helpOpen = !chrome.helpOpen;
    } else if (e.key === 'f' && !typing(e) && !e.ctrlKey && !e.metaKey && filterable) {
      chrome.filterOpen = !chrome.filterOpen;
    } else if (e.key === 'Escape' && typing(e) && e.target === searchEl) {
      searchEl?.blur();
    } else if (!typing(e) && e.altKey && /^[1-9]$/.test(e.key)) {
      const n = nav[Number(e.key) - 1];
      if (n) goto(n.href);
    }
  }

  function toggleSidebar() {
    ui.sidebarCollapsed = !ui.sidebarCollapsed;
    save('sidebar', ui.sidebarCollapsed);
  }
  const themes = [
    { v: 'system', label: '跟随系统', icon: Monitor },
    { v: 'dark', label: '深色', icon: Moon },
    { v: 'light', label: '浅色', icon: Sun }
  ] as const;
  const stageShort = $derived(status ? stageName(status.progress) : '');
</script>

<svelte:window onkeydown={onkey} />

<div class="app" class:compact={ui.compact} class:collapsed={ui.sidebarCollapsed && !ui.compact}>
  {#if !ui.compact}
    <aside class="side">
      <div class="brand">
        <img src="/icon.svg" alt="" />
        {#if !ui.sidebarCollapsed}<span class="name">栖光</span><span class="en">Alight</span>{/if}
      </div>
      <nav>
        {#each ['library', 'tools'] as g, gi}
          {#if gi}<div class="sep"></div>{/if}
          {#each nav.filter((n) => n.group === g) as n (n.href)}
            {@const Icon = n.icon}
            <a href={n.href} class:active={isActive(n.href, path)} title={ui.sidebarCollapsed ? n.label : undefined}>
              <Icon size={19} strokeWidth={1.8} />
              {#if !ui.sidebarCollapsed}<span>{n.label}</span>{/if}
            </a>
          {/each}
        {/each}
      </nav>
      <div class="grow"></div>
      {#if status && !ui.sidebarCollapsed}
        <a class="status card" href="/settings">
          {#if running}
            <div class="st"><LoaderCircle size={14} class="spin" /> <span>{stageShort}</span></div>
            {#if pct !== null}
              <div class="bar"><span style:width="{pct}%"></span></div>
              <div class="muted small tnum">{status.progress.done.toLocaleString()} / {status.progress.total.toLocaleString()}</div>
            {/if}
          {:else}
            <div class="tnum"><b>{status.counts.assets.toLocaleString()}</b> <span class="muted">项素材</span></div>
            <div class="muted small tnum">{status.counts.files.toLocaleString()} 个文件{#if status.counts.with_gps} · {status.counts.with_gps.toLocaleString()} 有位置{/if}</div>
          {/if}
        </a>
      {/if}
      <div class="sidefoot">
        <button class="icon" onclick={toggleSidebar} title="收起侧栏"><PanelLeft size={18} /></button>
        {#if !ui.sidebarCollapsed}
          <span class="grow"></span>
          {#each themes as t}
            {@const I = t.icon}
            <button class="icon" class:on={ui.theme === t.v} onclick={() => setTheme(t.v)} title={t.label}><I size={16} /></button>
          {/each}
          <button class="icon" onclick={() => (chrome.helpOpen = true)} title="快捷键 (?)"><Keyboard size={17} /></button>
        {/if}
      </div>
    </aside>
  {/if}

  <div class="main">
    {#if ui.compact}
      <header class="top">
        {#if searchOpen}
          <button class="icon" onclick={closeSearch} aria-label="返回"><ArrowLeft size={20} /></button>
          <input class="msearch" type="search" {placeholder} bind:this={searchEl} bind:value={q} oninput={onSearch} onkeydown={describe} enterkeyhint="search" />
          {#if q.trim() && !describing}<button class="desc" onclick={() => describe()}>找画面</button>{/if}
        {:else}
          <h1 class="title">{path === '/' ? '栖光' : (current?.label ?? '栖光')}</h1>
          {#if running}
            <a class="mini-status" href="/settings"><LoaderCircle size={14} class="spin" />{#if pct !== null}{Math.floor(pct)}%{/if}</a>
          {/if}
          <span class="grow"></span>
          {#if filterable}
            <button class="icon" onclick={() => chrome.searchFocus++} aria-label="搜索"><Search size={20} /></button>
            <button class="icon" class:on={activeCount() > 0} onclick={() => (chrome.filterOpen = true)} aria-label="筛选">
              <SlidersHorizontal size={20} />
              {#if activeCount()}<span class="dot">{activeCount()}</span>{/if}
            </button>
          {/if}
        {/if}
      </header>
    {:else if filterable}
      <header class="top">
        <label class="search">
          <Search size={17} />
          <input type="search" {placeholder} bind:this={searchEl} bind:value={q} oninput={onSearch} onkeydown={describe} />
          {#if q}
            {#if !describing}<button class="desc" onclick={() => describe()} title="按画面内容搜索（智能搜索）">找画面 <kbd>↵</kbd></button>{/if}
            <button class="icon clear" onclick={clearSearch} aria-label="清除"><X size={15} /></button>{:else}<kbd>/</kbd>{/if}
        </label>
        <button class="fbtn" class:on={activeCount() > 0 || chrome.filterOpen} onclick={() => (chrome.filterOpen = !chrome.filterOpen)}>
          <SlidersHorizontal size={16} /> 筛选{#if activeCount()}<span class="count">{activeCount()}</span>{/if}
        </button>
        <span class="grow"></span>
        {#if running}
          <a class="pill" href="/settings" title="查看扫描进度">
            <LoaderCircle size={14} class="spin" />
            <span>{stageShort}</span>
            {#if pct !== null}<span class="tnum muted">{Math.floor(pct)}%</span>{/if}
          </a>
        {/if}
      </header>
    {/if}
    {#if running && pct !== null}<div class="scanline"><span style:width="{pct}%"></span></div>{/if}
    <main>
      {@render children()}
    </main>
  </div>

  {#if ui.compact && !ui.chromeHidden}
    <nav class="tabs glass">
      {#each nav.filter((n) => n.tab) as n (n.href)}
        {@const Icon = n.icon}
        <a href={n.href} class:active={isActive(n.href, path)}>
          <span class="ic"><Icon size={22} strokeWidth={isActive(n.href, path) ? 2.2 : 1.8} /></span>
          <span>{n.label}</span>
        </a>
      {/each}
      <button class:active={!!current && !current.tab} onclick={() => (moreOpen = true)}>
        <span class="ic"><Ellipsis size={22} /></span>
        <span>更多</span>
      </button>
    </nav>
  {/if}
</div>

{#if chrome.filterOpen && filterable}
  <Sheet title="筛选" variant="drawer" width={400} onclose={() => (chrome.filterOpen = false)}>
    <FilterPanel scope={chrome.filterScope} />
    {#snippet footer()}
      {#if activeCount()}<button onclick={() => (filter.f = filter.f.dir ? { dir: filter.f.dir } : {})}>清除全部</button>{/if}
      <button class="primary" onclick={() => (chrome.filterOpen = false)}>完成</button>
    {/snippet}
  </Sheet>
{/if}

{#if moreOpen}
  <Sheet title="更多" onclose={() => (moreOpen = false)}>
    <div class="more">
      {#each nav.filter((n) => !n.tab) as n (n.href)}
        {@const Icon = n.icon}
        <a href={n.href} onclick={() => (moreOpen = false)} class:active={isActive(n.href, path)}><Icon size={20} /> {n.label}</a>
      {/each}
      <div class="theme">
        <span class="muted">外观</span>
        <div class="seg">
          {#each themes as t}
            <button class:on={ui.theme === t.v} onclick={() => setTheme(t.v)}>{t.label}</button>
          {/each}
        </div>
      </div>
      {#if status}
        <p class="muted small">
          {#if running}{stageShort} {status.progress.done.toLocaleString()} / {status.progress.total.toLocaleString()}{:else}{status.counts.assets.toLocaleString()} 项素材 · {status.counts.files.toLocaleString()} 个文件{/if}
        </p>
      {/if}
    </div>
  </Sheet>
{/if}

{#if chrome.helpOpen}
  <Sheet title="快捷键与手势" onclose={() => (chrome.helpOpen = false)} width={620}>
    <div class="help">
      <section>
        <h3>键盘与鼠标</h3>
        <dl>
          <dt><kbd>/</kbd> <kbd>Ctrl</kbd>+<kbd>K</kbd></dt><dd>搜索；输入后按 <kbd>Enter</kbd> 按画面内容找照片</dd>
          <dt><kbd>F</kbd></dt><dd>打开 / 关闭筛选</dd>
          <dt><kbd>Alt</kbd>+<kbd>1</kbd>…<kbd>9</kbd></dt><dd>切换页面</dd>
          <dt><kbd>Ctrl</kbd>+滚轮 · <kbd>+</kbd> <kbd>-</kbd></dt><dd>放大 / 缩小缩略图</dd>
          <dt><kbd>D</kbd> · <kbd>M</kbd> · <kbd>Y</kbd></dt><dd>时间轴：跳到前一天 · 前一个月 · 前一年，加 <kbd>Shift</kbd> 往回跳</dd>
          <dt><kbd>G</kbd></dt><dd>时间轴：跳到指定日期</dd>
          <dt><kbd>P</kbd></dt><dd>播放幻灯片（时间轴和查看器）</dd>
          <dt>拖动空白处</dt><dd>框选</dd>
          <dt><kbd>Ctrl</kbd>/<kbd>Shift</kbd>+点击</dt><dd>多选 / 连续选择</dd>
          <dt><kbd>Ctrl</kbd>+<kbd>A</kbd> · <kbd>Esc</kbd></dt><dd>全选已加载 / 取消选择</dd>
          <dt><kbd>Del</kbd></dt><dd>删除选中的照片（先列清单，确认后移进隔离区）</dd>
          <dt>右键</dt><dd>更多操作</dd>
          <dt><kbd>←</kbd> <kbd>→</kbd> · <kbd>Esc</kbd></dt><dd>查看器里切换 / 关闭</dd>
          <dt><kbd>I</kbd> · <kbd>S</kbd> · <kbd>0</kbd>-<kbd>5</kbd></dt><dd>查看器：信息面板 · 收藏 · 评分</dd>
          <dt><kbd>T</kbd> · <kbd>H</kbd> · <kbd>Del</kbd></dt><dd>查看器：标签 · 隐藏 · 删除</dd>
          <dt><kbd>E</kbd> · <kbd>R</kbd> <kbd>Shift</kbd>+<kbd>R</kbd></dt><dd>查看器：旋转和裁剪 · 向右 / 向左转 90°</dd>
          <dt>滚轮 · 双击</dt><dd>查看器：以指针为中心缩放 · 在完整显示和 100% 之间切换</dd>
          <dt><kbd>Z</kbd> · <kbd>X</kbd> · <kbd>+</kbd> <kbd>-</kbd></dt><dd>查看器：适应 ↔ 100% · 填满 · 放大 / 缩小</dd>
          <dt>按住拖动 · <kbd>空格</kbd> <kbd>↑</kbd> <kbd>↓</kbd></dt><dd>查看器：放大后移动画面 · 上下翻看长图</dd>
        </dl>
      </section>
      <section>
        <h3>触屏</h3>
        <dl>
          <dt>长按</dt><dd>开始多选，按住不放继续滑动可连续选择</dd>
          <dt>双指捏合</dt><dd>调整缩略图大小；查看器里缩放照片</dd>
          <dt>拖右侧把手</dt><dd>快速按月份跳转</dd>
          <dt>左右滑</dt><dd>查看器里切换上一张 / 下一张</dd>
          <dt>下滑 · 上滑</dt><dd>关闭查看器 · 显示照片信息</dd>
          <dt>双击</dt><dd>查看器里放大 / 还原</dd>
        </dl>
      </section>
    </div>
  </Sheet>
{/if}

<div class="toasts" class:compact={ui.compact}>
  {#each toasts as t (t.id)}
    <div class="toast" class:error={t.kind === 'error'}>{t.text}</div>
  {/each}
</div>

{#if slideshow.show}<Slideshow show={slideshow.show} />{/if}
{#if viewer.id !== null}
  <Viewer />
{/if}

<style>
  .app { display: flex; height: 100vh; height: 100dvh; --side-w: 232px; --top-h: 60px; --bottom-safe: 24px; }
  .app.collapsed { --side-w: 68px; }
  .app.compact { --side-w: 0px; --top-h: calc(52px + var(--sat)); --bottom-safe: calc(64px + var(--sab)); }

  .side { width: var(--side-w); flex: none; display: flex; flex-direction: column; padding: 14px 12px 10px; gap: 4px;
    background: var(--bg); border-right: 1px solid var(--line); transition: width .2s var(--ease); overflow: hidden; }
  .brand { display: flex; align-items: baseline; gap: 8px; padding: 4px 8px 18px; white-space: nowrap; }
  .brand img { width: 26px; height: 26px; align-self: center; border-radius: 7px; }
  .brand .name { font-weight: 700; font-size: 18px; letter-spacing: .04em; }
  .brand .en { color: var(--muted); font-size: 13px; }
  nav { display: flex; flex-direction: column; gap: 2px; }
  .side nav a { display: flex; align-items: center; gap: 12px; height: 40px; padding: 0 12px; border-radius: 10px; color: var(--muted);
    white-space: nowrap; transition: background .15s, color .15s; font-weight: 500; }
  .desc { flex: none; height: 26px; padding: 0 8px 0 10px; font-size: 12.5px; border-radius: 8px; color: var(--accent); background: var(--accent-soft); border: 0; }
  .side nav a:hover { background: var(--panel); color: var(--text); }
  .side nav a.active { background: var(--accent-soft); color: var(--accent); }
  .sep { height: 1px; background: var(--line); margin: 10px 8px; }
  .collapsed .side nav a { justify-content: center; padding: 0; }
  .collapsed .brand { justify-content: center; padding-left: 0; padding-right: 0; }
  .status { display: block; padding: 12px; font-size: 13px; margin: 8px 0; transition: border-color .15s; }
  .status:hover { border-color: var(--line-2); }
  .st { display: flex; align-items: center; gap: 6px; font-weight: 500; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .bar { height: 4px; border-radius: 4px; background: var(--panel-3); margin: 8px 0 4px; overflow: hidden; }
  .bar span { display: block; height: 100%; background: var(--accent); border-radius: 4px; transition: width .4s; }
  .sidefoot { display: flex; align-items: center; gap: 0; }
  .sidefoot .icon { width: 32px; height: 32px; color: var(--muted); }
  .collapsed .sidefoot { justify-content: center; }

  .main { flex: 1; min-width: 0; display: flex; flex-direction: column; position: relative; }
  main { flex: 1; min-height: 0; position: relative; overflow: auto; overscroll-behavior: contain; }
  .top { height: var(--top-h); flex: none; display: flex; align-items: center; gap: 10px; padding: 0 20px; border-bottom: 1px solid var(--line);
    background: var(--bg); position: relative; z-index: 20; }
  .search { display: flex; align-items: center; gap: 8px; height: 40px; width: min(520px, 50vw); padding: 0 8px 0 14px; border-radius: 12px;
    background: var(--panel); border: 1px solid var(--line); color: var(--muted); transition: border-color .15s, background .15s; }
  .search:focus-within { border-color: var(--accent); background: var(--bg-2); }
  .search input { flex: 1; border: 0; background: transparent; padding: 0; height: 100%; }
  .search input::-webkit-search-cancel-button { display: none; }
  .search .clear { width: 26px; height: 26px; }
  .fbtn { height: 40px; border-radius: 12px; background: var(--panel); }
  .fbtn.on { color: var(--accent); border-color: transparent; background: var(--accent-soft); }
  .count { background: var(--accent); color: var(--accent-text); border-radius: 999px; font-size: 11px; min-width: 18px; height: 18px;
    display: inline-grid; place-items: center; padding: 0 5px; font-weight: 700; }
  .pill { display: flex; align-items: center; gap: 8px; height: 34px; padding: 0 14px; border-radius: 999px; background: var(--panel);
    border: 1px solid var(--line); font-size: 13px; max-width: 360px; white-space: nowrap; overflow: hidden; }
  .scanline { position: absolute; left: 0; right: 0; top: var(--top-h); height: 2px; z-index: 21; }
  .scanline span { display: block; height: 100%; background: linear-gradient(90deg, transparent, var(--accent)); transition: width .5s; }

  .compact .top { padding: var(--sat) 6px 0 16px; gap: 2px; border-bottom-color: transparent; }
  .title { font-size: 20px; font-weight: 700; margin: 0; letter-spacing: .02em; }
  .mini-status { display: flex; align-items: center; gap: 4px; font-size: 12px; color: var(--muted); margin-left: 10px; }
  .msearch { flex: 1; height: 40px; border-radius: 12px; margin-right: 8px; }
  .top .icon { position: relative; width: 42px; height: 42px; }
  .dot { position: absolute; top: 4px; right: 3px; background: var(--accent); color: var(--accent-text); font-size: 10px; font-weight: 700;
    min-width: 16px; height: 16px; border-radius: 8px; display: grid; place-items: center; padding: 0 4px; }

  .tabs { position: fixed; left: 0; right: 0; bottom: 0; z-index: 40; display: flex; flex-direction: row; gap: 0; padding: 6px 6px calc(6px + var(--sab));
    border-width: 1px 0 0; }
  .tabs a, .tabs button { flex: 1; min-width: 0; display: flex; flex-direction: column; align-items: center; gap: 2px; font-size: 11px; color: var(--muted);
    background: none; border: 0; padding: 2px 0; border-radius: 0; font-weight: 500; }
  .tabs .ic { width: 56px; height: 30px; border-radius: 15px; display: grid; place-items: center; transition: background .2s; }
  .tabs .active { color: var(--text); }
  .tabs .active .ic { background: var(--accent-soft); color: var(--accent); }

  .more { display: flex; flex-direction: column; gap: 2px; }
  .more a { display: flex; align-items: center; gap: 14px; height: 50px; padding: 0 10px; border-radius: 12px; font-size: 15px; }
  .more a.active { background: var(--accent-soft); color: var(--accent); }
  .theme { display: flex; align-items: center; justify-content: space-between; padding: 14px 10px; border-top: 1px solid var(--line); margin-top: 8px; }
  .seg { display: inline-flex; background: var(--bg-2); border: 1px solid var(--line); border-radius: 10px; padding: 3px; gap: 2px; }
  .seg button { border: 0; background: transparent; padding: 6px 12px; border-radius: 7px; font-size: 13px; color: var(--muted); }
  .seg button.on { background: var(--panel-3); color: var(--text); }
  .more p { padding: 0 10px; }

  .help { display: grid; grid-template-columns: 1fr 1fr; gap: 24px; }
  .help h3 { font-size: 13px; color: var(--muted); margin: 0 0 10px; }
  .help dl { display: grid; grid-template-columns: auto 1fr; gap: 10px 14px; margin: 0; font-size: 13px; align-items: center; }
  .help dt { white-space: nowrap; color: var(--muted); }
  .help dd { margin: 0; }
  @media (max-width: 760px) { .help { grid-template-columns: 1fr; } }

  .toasts { position: fixed; left: 50%; bottom: 28px; translate: -50% 0; z-index: 500; display: flex; flex-direction: column; gap: 8px;
    align-items: center; pointer-events: none; }
  .toasts.compact { bottom: calc(80px + var(--sab)); }
  .toast { background: var(--panel-3); color: var(--text); padding: 10px 18px; border-radius: 12px; box-shadow: var(--shadow);
    font-size: 13.5px; animation: pop-in .2s var(--ease); border: 1px solid var(--line-2); }
  .toast.error { background: #3a1716; color: #ffd6d3; border-color: #6b2a27; }

  :global(.spin) { animation: spin 1s linear infinite; flex: none; }
  @keyframes spin { to { transform: rotate(360deg); } }
</style>

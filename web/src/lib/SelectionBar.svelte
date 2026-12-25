<script lang="ts">
  // Actions for the current multi-selection. Desktop: replaces the top bar. Phone: count on top,
  // big action buttons at the bottom (where the tab bar normally is).
  import { org, ops, smart, type OpView } from './api';
  import type { Selection } from './selection.svelte';
  import { ui, toast } from './ui.svelte';
  import { live } from './live.svelte';
  import { typing } from './chrome.svelte';
  import { viewer } from './viewer-state.svelte';
  import MoveDialog from './MoveDialog.svelte';
  import OpDialog from './OpDialog.svelte';
  import TagSheet from './TagSheet.svelte';
  import AlbumSheet from './AlbumSheet.svelte';
  import EditSheet from './EditSheet.svelte';
  import Sheet from './Sheet.svelte';
  import X from '@lucide/svelte/icons/x';
  import Heart from '@lucide/svelte/icons/heart';
  import Tag from '@lucide/svelte/icons/tag';
  import BookImage from '@lucide/svelte/icons/book-image';
  import FolderInput from '@lucide/svelte/icons/folder-input';
  import ListChecks from '@lucide/svelte/icons/list-checks';
  import Ellipsis from '@lucide/svelte/icons/ellipsis';
  import HeartOff from '@lucide/svelte/icons/heart-off';
  import Sparkles from '@lucide/svelte/icons/sparkles';
  import RotateCcw from '@lucide/svelte/icons/rotate-ccw-square';
  import RotateCw from '@lucide/svelte/icons/rotate-cw-square';
  import Presentation from '@lucide/svelte/icons/presentation';
  import { playList } from './slideshow-state.svelte';
  import { refreshStatus } from './server.svelte';
  import { loadPeople } from './people.svelte';
  import UserX from '@lucide/svelte/icons/user-x';
  import SendToAi from './ai/SendToAi.svelte';

  import Trash from '@lucide/svelte/icons/trash-2';
  import CalendarClock from '@lucide/svelte/icons/calendar-clock';
  import Eye from '@lucide/svelte/icons/eye';
  import EyeOff from '@lucide/svelte/icons/eye-off';
  import { filter } from './filter.svelte';

  let {
    selection,
    all = [],
    onchanged,
    sheet = $bindable(null)
  }: {
    selection: Selection;
    /** Every selectable id currently loaded, for "select all". */
    all?: number[];
    /** Data changed (favourite, tags, files moved): reload what is on screen. */
    onchanged?: (kind: 'meta' | 'files') => void;
    /** Open action sheet; bindable so a context menu can open one. */
    sheet?: 'tags' | 'album' | 'move' | 'more' | 'ai' | 'edit' | null;
  } = $props();

  let plan = $state<OpView | null>(null);

  function changed(kind: 'meta' | 'files') {
    live.tick++;
    onchanged?.(kind);
  }

  $effect(() => {
    ui.chromeHidden = selection.active && ui.compact;
    return () => (ui.chromeHidden = false);
  });

  export async function favorite(on: boolean) {
    if (selection.loadingRange) return;
    const ids = selection.list();
    try {
      await org.update(ids, { favorite: on });
      toast(on ? `已收藏 ${ids.length} 项` : `已取消收藏 ${ids.length} 项`);
      changed('meta');
    } catch (e) {
      toast(String(e), 'error');
    }
    sheet = null;
  }

  export async function hide(on: boolean) {
    if (selection.loadingRange) return;
    const ids = selection.list();
    sheet = null;
    try {
      await org.update(ids, { hidden: on });
      toast(on ? `已隐藏 ${ids.length} 项，可以在「相册 → 已隐藏」里找到` : `已恢复显示 ${ids.length} 项`);
      selection.clear();
      changed('meta');
    } catch (e) {
      toast(String(e), 'error');
    }
  }
  /** A quarter turn, clockwise for 1 and back for 3. Only how the photos are shown. */
  export async function turn(by: 1 | 3) {
    if (selection.loadingRange) return;
    sheet = null;
    try {
      const { changed: n } = await org.editPictures(selection.list(), { turn: by });
      const rest = selection.size - n;
      toast(`已旋转 ${n} 张照片` + (rest ? `，另外 ${rest} 项不是普通照片，没有改动` : ''));
      await refreshStatus();
      changed('meta');
    } catch (e) {
      toast(String(e), 'error');
    }
  }
  /** Looking at one person's photos: these are of somebody else. */
  const person = $derived(filter.f.person?.length === 1 ? Number(filter.f.person[0]) : null);
  async function notThem() {
    if (person === null || selection.loadingRange) return;
    sheet = null;
    try {
      const { removed } = await smart.notInPhotos(person, selection.list());
      toast(`已从这个人物里移出 ${removed} 张脸，以后不会再自动归进来`);
      selection.clear();
      loadPeople(true);
      changed('meta');
    } catch (e) {
      toast(String(e), 'error');
    }
  }
  export function play() {
    if (selection.loadingRange) return;
    sheet = null;
    playList(selection.list());
  }
  /** Nothing happens on the disk before the plan is confirmed in the dialog. */
  export async function remove() {
    if (selection.loadingRange || planning) return;
    planning = true;
    sheet = null;
    try {
      plan = await ops.planDelete(selection.list());
    } catch (e) {
      toast(String(e), 'error');
    }
    planning = false;
  }
  let planning = $state(false);

  function onkey(e: KeyboardEvent) {
    if (typing(e) || viewer.id !== null || sheet || plan) return;
    if (e.key === 'Escape' && selection.active) {
      e.preventDefault();
      selection.clear();
    } else if (e.key === 'Delete' && selection.active) {
      e.preventDefault();
      remove();
    } else if (e.key === 'a' && (e.ctrlKey || e.metaKey) && all.length) {
      e.preventDefault();
      selection.set(all, true);
    }
  }
</script>

<svelte:window onkeydown={onkey} />

{#if selection.active}
  <div class="selbar" class:compact={ui.compact}>
    <button class="icon" onclick={() => selection.clear()} aria-label="取消选择 (Esc)" title="取消选择 (Esc)"><X size={20} /></button>
    {#if selection.loadingRange}
      <span class="n" role="status">正在加载连续选择的素材…</span>
    {:else}
      <span class="n">已选 <b class="tnum">{selection.size.toLocaleString()}</b> 项</span>
    {/if}
    {#if !selection.loadingRange && all.length && !selection.allOf(all)}
      <button class="ghost sm" onclick={() => selection.set(all, true)}><ListChecks size={16} />全选{#if !ui.compact}已加载的 {all.length.toLocaleString()} 项{/if}</button>
    {/if}
    <span class="grow"></span>
    {#if !ui.compact && !selection.loadingRange}
      <button class="ghost" onclick={() => favorite(true)} title="收藏"><Heart size={17} />收藏</button>
      <button class="ghost" onclick={() => (sheet = 'tags')}><Tag size={17} />标签</button>
      <button class="ghost" onclick={() => (sheet = 'album')}><BookImage size={17} />加入相册</button>
      <button class="ghost" onclick={() => (sheet = 'ai')} title="写文案、回忆录，或让 AI 更了解你"><Sparkles size={17} />发送给 AI</button>
      <button class="ghost" onclick={remove} disabled={planning} title="移进隔离区，可以撤销 (Del)"><Trash size={17} />删除</button>
      <button class="primary" onclick={() => (sheet = 'move')}><FolderInput size={17} />移动到文件夹…</button>
      <button class="icon" onclick={() => (sheet = 'more')} title="更多"><Ellipsis size={18} /></button>
    {/if}
  </div>
  {#if ui.compact && !selection.loadingRange}
    <div class="actions glass">
      <button onclick={() => favorite(true)}><Heart size={22} /><span>收藏</span></button>
      <button onclick={() => (sheet = 'tags')}><Tag size={22} /><span>标签</span></button>
      <button onclick={() => (sheet = 'album')}><BookImage size={22} /><span>相册</span></button>
      <button onclick={() => (sheet = 'ai')}><Sparkles size={22} /><span>AI</span></button>
      <button onclick={remove} disabled={planning}><Trash size={22} /><span>删除</span></button>
      <button onclick={() => (sheet = 'more')}><Ellipsis size={22} /><span>更多</span></button>
    </div>
  {/if}
{/if}

{#if sheet === 'tags'}
  <TagSheet ids={selection.list()} onclose={(saved) => ((sheet = null), saved && changed('meta'))} />
{:else if sheet === 'album'}
  <AlbumSheet ids={selection.list()} onclose={(saved) => ((sheet = null), saved && changed('meta'))} />
{:else if sheet === 'edit'}
  <EditSheet ids={selection.list()} onclose={(saved) => ((sheet = null), saved && changed('meta'))} />
{:else if sheet === 'move'}
  <MoveDialog ids={selection.list()} onclose={() => (sheet = null)} onplan={(p) => ((sheet = null), (plan = p))} />
{:else if sheet === 'ai'}
  <SendToAi ids={selection.list()} onclose={(created) => ((sheet = null), created && selection.clear())} />
{:else if sheet === 'more'}
  <Sheet title="更多操作" onclose={() => (sheet = null)} width={420}>
    <div class="menu">
      {#if ui.compact}<button onclick={() => (sheet = 'move')}><FolderInput size={18} />移动到文件夹…</button>{/if}
      <button onclick={() => (sheet = 'edit')}><CalendarClock size={18} />修改时间和位置…</button>
      <button onclick={() => turn(3)}><RotateCcw size={18} />向左转 90°</button>
      <button onclick={() => turn(1)}><RotateCw size={18} />向右转 90°</button>
      {#if person !== null}<button onclick={notThem}><UserX size={18} />这些照片里不是这个人</button>{/if}
      <button onclick={play}><Presentation size={18} />播放幻灯片</button>
      <button onclick={() => favorite(false)}><HeartOff size={18} />取消收藏</button>
      {#if filter.f.hidden}
        <button onclick={() => hide(false)}><Eye size={18} />恢复显示</button>
      {:else}
        <button onclick={() => hide(true)}><EyeOff size={18} />隐藏（不再出现在时间轴、地图和搜索里）</button>
      {/if}
    </div>
  </Sheet>
{/if}

{#if plan}
  <OpDialog
    {plan}
    onclose={(saved) => {
      plan = null;
      if (saved) {
        selection.clear();
        changed('files');
      }
    }}
  />
{/if}

<style>
  .selbar { position: fixed; z-index: 45; top: 0; left: var(--side-w); right: 0; height: var(--top-h); display: flex; align-items: center;
    gap: 8px; padding: 0 16px 0 12px; background: var(--panel); border-bottom: 1px solid var(--line); animation: fade-in .15s;
    box-shadow: 0 4px 20px rgba(0,0,0,.25); }
  .selbar.compact { padding: var(--sat) 8px 0 4px; }
  .n { font-size: 15px; margin-right: 6px; white-space: nowrap; }
  .n b { color: var(--accent); }
  .sm { font-size: 13px; padding: 6px 10px; }
  .actions { position: fixed; left: 0; right: 0; bottom: 0; z-index: 45; display: flex; padding: 6px 4px calc(6px + var(--sab));
    border-width: 1px 0 0; animation: pop-in .2s var(--ease); }
  .actions button { flex: 1; flex-direction: column; gap: 3px; background: none; border: 0; font-size: 11px; padding: 6px 0; color: var(--text); }
  .menu { display: flex; flex-direction: column; }
  .menu button { justify-content: flex-start; gap: 12px; height: 48px; background: none; border: 0; font-size: 15px; }
</style>

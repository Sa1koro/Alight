<script lang="ts">
  // Right-click menu for a photo. Like a file manager: right-clicking an unselected photo selects
  // just that one, and the actions apply to the selection.
  import { goto } from '$app/navigation';
  import { api } from './api';
  import type { Selection } from './selection.svelte';
  import { copyText, toast } from './ui.svelte';
  import ContextMenu, { type MenuItem } from './ContextMenu.svelte';
  import Maximize from '@lucide/svelte/icons/maximize';
  import Heart from '@lucide/svelte/icons/heart';
  import Tag from '@lucide/svelte/icons/tag';
  import BookImage from '@lucide/svelte/icons/book-image';
  import FolderInput from '@lucide/svelte/icons/folder-input';
  import RotateCcw from '@lucide/svelte/icons/rotate-ccw-square';
  import RotateCw from '@lucide/svelte/icons/rotate-cw-square';
  import Presentation from '@lucide/svelte/icons/presentation';
  import Copy from '@lucide/svelte/icons/copy';
  import FolderOpen from '@lucide/svelte/icons/folder-open';
  import MapPin from '@lucide/svelte/icons/map-pin';
  import Download from '@lucide/svelte/icons/download';

  import Trash from '@lucide/svelte/icons/trash-2';
  import CalendarClock from '@lucide/svelte/icons/calendar-clock';
  import Eye from '@lucide/svelte/icons/eye';
  import EyeOff from '@lucide/svelte/icons/eye-off';
  import { filter } from './filter.svelte';

  let {
    menu,
    selection,
    onopen,
    onsheet,
    onfavorite,
    onhide,
    ondelete,
    onturn,
    onplay,
    onclose
  }: {
    menu: { id: number; x: number; y: number };
    selection: Selection;
    onopen: (id: number) => void;
    onsheet: (s: 'tags' | 'album' | 'move' | 'edit') => void;
    onfavorite: (on: boolean) => void;
    onhide: (on: boolean) => void;
    ondelete: () => void;
    onturn: (by: 1 | 3) => void;
    onplay: () => void;
    onclose: () => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  if (!selection.has(menu.id)) selection.replace([menu.id]);
  const n = $derived(selection.size);

  async function detail() {
    try {
      return await api.asset(menu.id);
    } catch (e) {
      toast(String(e), 'error');
      return null;
    }
  }
  async function copyPath() {
    const d = await detail();
    const f = d?.files.find((x) => x.role === 'primary') ?? d?.files[0];
    if (f) copyText(f.path, '文件路径');
  }
  async function showFolder() {
    const d = await detail();
    const f = d?.files.find((x) => x.role === 'primary') ?? d?.files[0];
    if (!f || f.volume_id === undefined || f.rel_path === undefined) return toast('无法定位文件夹', 'error');
    const dir = f.rel_path.includes('/') ? f.rel_path.slice(0, f.rel_path.lastIndexOf('/')) : '';
    goto(`/folders?vol=${f.volume_id}&dir=${encodeURIComponent(dir)}&focus=${menu.id}`);
  }
  async function showMap() {
    const d = await detail();
    if (!d || d.asset.latitude === null || d.asset.latitude === undefined) return toast('这张照片没有位置信息');
    goto(`/map?lat=${d.asset.latitude}&lon=${d.asset.longitude}&focus=${menu.id}`);
  }
  async function download() {
    const d = await detail();
    const f = d?.files.find((x) => x.role === 'primary') ?? d?.files[0];
    if (!f) return;
    const a = document.createElement('a');
    a.href = `/api/files/${f.id}/content`;
    a.download = f.name;
    a.click();
  }

  const items = $derived<MenuItem[]>([
    { label: '打开', icon: Maximize, action: () => onopen(menu.id), hint: 'Enter' },
    'sep',
    { label: n > 1 ? `收藏 ${n} 项` : '收藏', icon: Heart, action: () => onfavorite(true) },
    { label: '标签…', icon: Tag, action: () => onsheet('tags') },
    { label: '加入相册…', icon: BookImage, action: () => onsheet('album') },
    { label: n > 1 ? `修改 ${n} 项的时间和位置…` : '修改时间和位置…', icon: CalendarClock, action: () => onsheet('edit') },
    { label: n > 1 ? `移动 ${n} 项到文件夹…` : '移动到文件夹…', icon: FolderInput, action: () => onsheet('move') },
    { label: '向左转 90°', icon: RotateCcw, action: () => onturn(3) },
    { label: '向右转 90°', icon: RotateCw, action: () => onturn(1) },
    ...(n > 1 ? [{ label: `播放 ${n} 项的幻灯片`, icon: Presentation, action: onplay }] : []),
    'sep',
    { label: '复制文件路径', icon: Copy, action: copyPath },
    { label: '在文件夹中显示', icon: FolderOpen, action: showFolder },
    { label: '在地图上查看', icon: MapPin, action: showMap },
    { label: '下载原文件', icon: Download, action: download },
    'sep',
    filter.f.hidden
      ? { label: n > 1 ? `恢复显示 ${n} 项` : '恢复显示', icon: Eye, action: () => onhide(false) }
      : { label: n > 1 ? `隐藏 ${n} 项` : '隐藏', icon: EyeOff, action: () => onhide(true) },
    { label: n > 1 ? `删除 ${n} 项…` : '删除…', icon: Trash, action: ondelete, hint: 'Del' }
  ]);
</script>

<ContextMenu x={menu.x} y={menu.y} {items} {onclose} />

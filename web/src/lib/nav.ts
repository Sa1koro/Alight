// Navigation entries, shared by the desktop sidebar and the phone tab bar / "more" sheet.
import type { Component } from 'svelte';
import Images from '@lucide/svelte/icons/images';
import MapIcon from '@lucide/svelte/icons/map';
import FolderTree from '@lucide/svelte/icons/folder-tree';
import CopyIcon from '@lucide/svelte/icons/copy';
import History from '@lucide/svelte/icons/history';
import HardDrive from '@lucide/svelte/icons/hard-drive';
import MapPinned from '@lucide/svelte/icons/map-pinned';
import Album from '@lucide/svelte/icons/book-image';
import ClockPlus from '@lucide/svelte/icons/clock-plus';
import ScanSearch from '@lucide/svelte/icons/scan-search';
import Users from '@lucide/svelte/icons/users-round';
import Compass from '@lucide/svelte/icons/compass';
import Sparkles from '@lucide/svelte/icons/sparkles';
import Trash from '@lucide/svelte/icons/trash-2';

export type NavItem = {
  href: string;
  label: string;
  icon: Component<any>;
  /** Shown as a tab on phones; the rest go under "更多". */
  tab?: boolean;
  /** Sidebar group: library views first, then tools. */
  group: 'library' | 'tools';
};

export const nav: NavItem[] = [
  { href: '/', label: '时间轴', icon: Images, tab: true, group: 'library' },
  { href: '/map', label: '地图', icon: MapIcon, tab: true, group: 'library' },
  { href: '/explore', label: '探索', icon: Compass, group: 'library' },
  { href: '/places', label: '地点', icon: MapPinned, group: 'library' },
  { href: '/people', label: '人物', icon: Users, group: 'library' },
  { href: '/search', label: '智能搜索', icon: ScanSearch, group: 'library' },
  { href: '/folders', label: '文件夹', icon: FolderTree, tab: true, group: 'library' },
  { href: '/albums', label: '相册', icon: Album, tab: true, group: 'library' },
  { href: '/recent', label: '最近添加', icon: ClockPlus, group: 'library' },
  { href: '/ai', label: 'AI 素材包', icon: Sparkles, group: 'library' },
  { href: '/duplicates', label: '重复文件', icon: CopyIcon, group: 'tools' },
  { href: '/operations', label: '操作记录', icon: History, group: 'tools' },
  { href: '/quarantine', label: '隔离区', icon: Trash, group: 'tools' },
  { href: '/settings', label: '素材与设置', icon: HardDrive, group: 'tools' }
];

export function isActive(href: string, path: string) {
  return href === '/' ? path === '/' : path === href || path.startsWith(href + '/');
}

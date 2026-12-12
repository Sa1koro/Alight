// App-chrome state that pages and the layout share.
export const chrome = $state({
  /** Filter drawer / sheet open. */
  filterOpen: false,
  /** Extra query fields for facet counts (e.g. the folder being viewed). */
  filterScope: {} as Record<string, string | undefined>,
  /** Search box focus request (keyboard shortcut). */
  searchFocus: 0,
  helpOpen: false,
  /** Album name for the active album filter chip. */
  albumName: undefined as string | undefined
});

/** True when typing in a field, so single-key shortcuts must not fire. */
export function typing(e: KeyboardEvent) {
  const t = e.target as HTMLElement | null;
  return !!t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT' || t.isContentEditable);
}

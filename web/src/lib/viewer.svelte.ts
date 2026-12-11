// Shared viewer state: which asset is open, and the list it was opened from.
export const viewer = $state<{ id: number | null; list: number[] }>({ id: null, list: [] });

export function openViewer(id: number, list: number[]) {
  viewer.list = list;
  viewer.id = id;
}
export function closeViewer() {
  viewer.id = null;
}
export function step(delta: number) {
  if (viewer.id === null) return;
  const i = viewer.list.indexOf(viewer.id);
  const j = i + delta;
  if (i >= 0 && j >= 0 && j < viewer.list.length) viewer.id = viewer.list[j];
}

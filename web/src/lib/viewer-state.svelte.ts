// Shared viewer state: which asset is open, and the list it was opened from.
// Opening pushes a history entry, so the phone's back gesture / button closes the viewer.
import { pushState } from '$app/navigation';
import { page } from '$app/state';

export const viewer = $state<{ id: number | null; index: number; count: number; dirty: boolean }>({
  id: null,
  index: 0,
  count: 0,
  dirty: false
});
// Kept outside $state: it can hold hundreds of thousands of ids.
let list: number[] = [];

export function openViewer(id: number, ids: number[]) {
  list = ids;
  viewer.index = Math.max(0, ids.indexOf(id));
  viewer.count = ids.length;
  viewer.id = id;
  viewer.dirty = false;
  if (!page.state.viewer) pushState('', { viewer: true });
}
export function closeViewer() {
  if (page.state.viewer) history.back();
  else viewer.id = null;
}
export function neighbour(delta: number): number | null {
  const j = viewer.index + delta;
  return j >= 0 && j < list.length ? list[j] : null;
}
export function step(delta: number) {
  const id = neighbour(delta);
  if (id === null) return false;
  viewer.index += delta;
  viewer.id = id;
  return true;
}

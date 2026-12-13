// Shared viewer state: which asset is open, and the list it was opened from.
// Opening pushes a history entry, so the phone's back gesture / button closes the viewer.
import { goto, pushState } from '$app/navigation';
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
/**
 * Close the viewer by going somewhere else (that day in the timeline, the map, a filtered view...).
 * The viewer's own history entry is replaced, so Back returns to the page it was opened from.
 */
export async function leaveViewer(target: string) {
  if (location.pathname + location.search === target) return closeViewer();
  await goto(target, { replaceState: true });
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

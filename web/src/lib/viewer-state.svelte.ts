// Shared viewer state: which asset is open, and the list it was opened from.
// Opening pushes a history entry, so the phone's back gesture / button closes the viewer.
import { goto, pushState } from '$app/navigation';
import { page } from '$app/state';

export const viewer = $state<{ id: number | null; index: number; count: number; dirty: boolean; sameTarget: number }>({
  id: null,
  index: 0,
  count: 0,
  dirty: false,
  // Counts requests to go to the address the page already has (leaveViewer), e.g. the same place on the map.
  sameTarget: 0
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
 * The viewer's own history entry is dropped first, so Back returns to the page it was opened from.
 * Replacing that entry instead does not work: SvelteKit gives it the same navigation index as the page
 * below it, takes Back for a change of state only, and leaves the wrong page on screen.
 */
export async function leaveViewer(target: string) {
  if (location.pathname + location.search === target) {
    viewer.sameTarget++;
    return closeViewer();
  }
  if (page.state.viewer) {
    await new Promise<void>((done) => {
      // The router handles the event first; go on once it has.
      window.addEventListener('popstate', () => setTimeout(done), { once: true });
      history.back();
    });
  }
  await goto(target);
}
/** The open photo left the view (deleted, hidden): go on to the next one, or close after the last. */
export function dropCurrent() {
  list = list.filter((id) => id !== viewer.id);
  viewer.count = list.length;
  if (!list.length) return closeViewer();
  viewer.index = Math.min(viewer.index, list.length - 1);
  viewer.id = list[viewer.index];
}
/** Ids the viewer goes through. */
export const viewerList = () => list;
export function neighbour(delta: number): number | null {
  const j = viewer.index + delta;
  return j >= 0 && j < list.length ? list[j] : null;
}
/** Go to another photo of the same list. */
export function show(id: number) {
  const i = list.indexOf(id);
  if (viewer.id === null || i < 0) return;
  viewer.index = i;
  viewer.id = id;
}
export function step(delta: number) {
  const id = neighbour(delta);
  if (id === null) return false;
  viewer.index += delta;
  viewer.id = id;
  return true;
}

// The running slideshow: a fixed list (selection, the viewer's list) or everything a filter lets through,
// fetched page by page. It has its own history entry, so Back stops it.
import { pushState } from '$app/navigation';
import { page } from '$app/state';
import { api } from './api';
import { filterQuery } from './filter.svelte';

export type Show = {
  /** Ids in their normal order, or null: everything in `query`. */
  ids: number[] | null;
  query: string;
  start?: number;
  /** Told which photo was on screen when it stopped. */
  onend?: (id: number) => void;
};
export const slideshow = $state<{ show: Show | null }>({ show: null });

function begin(show: Show) {
  slideshow.show = show;
  pushState('', { ...page.state, slideshow: true });
}
export const playList = (ids: number[], start?: number, onend?: Show['onend']) => ids.length && begin({ ids, query: '', start, onend });
/** Everything in the current filter. */
export const playFilter = () => begin({ ids: null, query: filterQuery() });
export function stopSlideshow() {
  if (page.state.slideshow) history.back();
  else slideshow.show = null;
}

const PAGE = 200;
/** Hands out the ids one after the other, for ever: from the start again, or shuffled anew. */
export async function* order(show: Show, shuffle: boolean, from?: number): AsyncGenerator<number> {
  if (show.ids) {
    let list = show.ids;
    if (!shuffle) {
      const at = from === undefined ? 0 : Math.max(0, list.indexOf(from));
      list = [...list.slice(at), ...list.slice(0, at)];
    }
    for (;;) {
      if (shuffle) {
        list = [...show.ids];
        for (let i = list.length - 1; i > 0; i--) {
          const j = Math.floor(Math.random() * (i + 1));
          [list[i], list[j]] = [list[j], list[i]];
        }
      }
      yield* list;
    }
  }
  for (let offset = 0; ; ) {
    const res = await api.list(`${show.query}&limit=${PAGE}&offset=${shuffle ? 0 : offset}&order=${shuffle ? 'random' : 'taken'}`);
    if (!res.items.length) {
      if (!offset) return;
      offset = 0;
      continue;
    }
    yield* res.items.map((a) => a.id);
    offset += res.items.length;
  }
}

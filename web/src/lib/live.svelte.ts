import { stored } from './ui.svelte';

const epoch = stored<unknown>('thumbEpoch', 0);

export const live = $state({
  // Bumped when the library changes (assets appear, dates or GPS arrive) so open pages can refresh
  // in place while a scan is still running.
  tick: 0,
  // The server's `thumb_epoch`: it goes up whenever thumbnails or previews are thrown away in bulk
  // (cache cleared, everything made again, another FFmpeg). Every picture address carries it (see
  // `thumbUrl`), so the browser asks again instead of showing the copies it kept. The last value
  // heard is remembered between visits, which makes the addresses right from the first paint;
  // `server.svelte.ts` keeps it current.
  epoch: typeof epoch === 'number' ? epoch : 0
});

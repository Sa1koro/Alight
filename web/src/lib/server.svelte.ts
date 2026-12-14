// What the server says it is doing (`/api/status`): asked for in one place, shared by everything
// that shows it (sidebar, settings, buttons that have to wait for a running task).
import { api, type Progress, type Status } from './api';
import { live } from './live.svelte';
import { save } from './ui.svelte';

export const server = $state<{ status: Status | null }>({ status: null });

/**
 * What a running task is doing, in the server's words. Between taking its turn and naming its
 * first stage a task reports "idle" (a few seconds on a big library, while it lists what there is
 * to do): that is shown as getting ready.
 */
export const stageName = (p: Progress) => (p.stage && p.stage !== 'idle' ? p.stage : '准备开始');

let watching = false;
let timer: ReturnType<typeof setTimeout> | undefined;
let asked = 0;
let answered = 0;
let lastSig = '';
let lastBump = 0;

function take(s: Status) {
  server.status = s;
  const epoch = s.thumb_epoch ?? 0;
  if (epoch !== live.epoch) {
    live.epoch = epoch;
    save('thumbEpoch', epoch);
  }
  // Refresh open pages at most every 8 s while indexing, and once when it finishes.
  const c = s.counts;
  const sig = `${c.assets}:${c.with_gps}:${c.files}:${s.progress.running}`;
  if (lastSig && sig !== lastSig && (!s.progress.running || Date.now() - lastBump > 8000)) {
    live.tick++;
    lastBump = Date.now();
    lastSig = sig;
  } else if (!lastSig) lastSig = sig;
}

async function ask() {
  const n = ++asked;
  try {
    const s = await api.status();
    // Two questions can be on the way at once (a poll and `refreshStatus`): the later one counts.
    if (n > answered) {
      answered = n;
      take(s);
    }
  } catch {
    // Not reachable right now: what is on screen stays, the next poll tries again.
  }
  clearTimeout(timer);
  if (watching) timer = setTimeout(ask, server.status?.progress.running ? 1000 : 5000);
}

/** Keep the status current for as long as the app is open. Returns the function that stops it. */
export function watchStatus() {
  watching = true;
  ask();
  return () => {
    watching = false;
    clearTimeout(timer);
  };
}

/**
 * Ask now instead of at the next poll. Call it after a request that starts or stops a background
 * task, or that may have thrown thumbnails away, so progress and new picture addresses show at once.
 */
export function refreshStatus() {
  clearTimeout(timer);
  return ask();
}

// People found in the photos, shared by the filters and the dialogs that name them.
import { smart, type Person } from './api';

export const people = $state<{ list: Person[]; loaded: boolean }>({ list: [], loaded: false });
let running: Promise<void> | null = null;

/** Without `fresh`, what is already here is good enough. */
export function loadPeople(fresh = false): Promise<void> {
  if (people.loaded && !fresh) return Promise.resolve();
  return (running ??= smart
    .people()
    .then((r) => {
      people.list = r.people;
      people.loaded = true;
    })
    .catch(() => {})
    .finally(() => (running = null)));
}

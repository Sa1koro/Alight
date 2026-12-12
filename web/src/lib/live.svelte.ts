// Bumped by the layout when the library changes (assets appear, dates or GPS arrive) so open pages
// can refresh in place while a scan is still running.
export const live = $state({ tick: 0 });

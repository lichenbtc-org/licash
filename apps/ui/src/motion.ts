// How one screen gives way to another (MainActivity.kt `moving`): a fade and a
// short slide the way it goes, deeper from the right, back from the left. Here
// a light one: the new screen only comes in (the old is gone at once), within
// 200 ms, by transform and opacity alone so nothing moves on the page, and
// none where the person asks for no motion (style.css has the same switch).

import type { Route } from "./router";

/** How long a move lasts, ms: its style (`page-in`) and the attribute it is kept on the stage for agree. */
export const MOVE_MS = 180;

/** How deep in the app `route` is: Home, a page of it, what a page opens (MainActivity.kt `depth`). */
export function depthOf(route: Route): number {
  if (route.page === "home") return 0;
  if (route.page === "details" || route.page === "stats") return 2;
  return 1;
}

/** Deeper or the same: 1, from the right; back: -1, from the left. */
export const wayOf = (from: Route, to: Route): 1 | -1 => (depthOf(to) >= depthOf(from) ? 1 : -1);

/** Whether the person asked for no motion. */
export const stillWanted = (): boolean => typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;

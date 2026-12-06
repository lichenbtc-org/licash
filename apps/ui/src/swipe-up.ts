// A swipe up on Home opens Activity, wherever it starts (Home.kt: what the
// middle, which scrolls, leaves of a drag, and one over the rest). On a touch
// screen only: touch events are all there is of it. It must not take what
// belongs to the page: a drag that scrolled it is not a swipe (only what is
// left once the page is at its end counts, as Android counts the leftover),
// and one that pulled down first is the pull to look (pull.tsx).

import { useRef } from "preact/hooks";

/** How far, in pixels, a swipe must go up to count (Android's 64 dp). */
export const SWIPE_AT = 64;
/** How far down a drag may go first, in pixels, before it is a pull and not a swipe. */
export const PULL_FIRST = 24;

/** What a touch has done since it began: where it began, the most down it went, and where the page was. */
export interface Drag {
  x: number;
  y: number;
  lowest: number;
  scrolled: number;
}

/** Whether a drag that has ended at (`x`, `y`) was a swipe up: far enough, more up than sideways, never a pull, and the page not moved by it. */
export function isSwipeUp(drag: Drag, x: number, y: number, scrolled: number): boolean {
  const up = drag.y - y;
  return up >= SWIPE_AT && up > Math.abs(x - drag.x) && drag.lowest - drag.y < PULL_FIRST && scrolled === drag.scrolled;
}

const scrolledNow = (): number => document.scrollingElement?.scrollTop ?? 0;

/** Whether `target` is in a sheet or a dialog laid over the page, whose touches are its own. */
const overDialog = (target: EventTarget | null): boolean => target instanceof Element && target.closest("[role=dialog], dialog") !== null;

/** The touch handlers to put on Home's page: `up` is called on a swipe up. */
export function useSwipeUp(up: () => void) {
  const drag = useRef<Drag | null>(null);
  return {
    onTouchStart: (e: TouchEvent) => {
      const t = e.touches[0];
      drag.current = e.touches.length === 1 && t && !overDialog(e.target) ? { x: t.clientX, y: t.clientY, lowest: t.clientY, scrolled: scrolledNow() } : null;
    },
    onTouchMove: (e: TouchEvent) => {
      const t = e.touches[0];
      if (!drag.current) return;
      if (e.touches.length !== 1 || !t) drag.current = null;
      else drag.current.lowest = Math.max(drag.current.lowest, t.clientY);
    },
    onTouchEnd: (e: TouchEvent) => {
      const start = drag.current;
      drag.current = null;
      const t = e.changedTouches[0];
      if (start && t && isSwipeUp(start, t.clientX, t.clientY, scrolledNow())) up();
    },
    onTouchCancel: () => {
      drag.current = null;
    },
  };
}

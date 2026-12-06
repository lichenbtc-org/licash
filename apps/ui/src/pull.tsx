// Pulled down from the top of the page, look for payments now rather than at
// the next round (Pull.kt `PullToLook`): on a touch screen only, where the
// gesture is. A spinner shows while it looks.

import type { ComponentChildren } from "preact";
import { useRef, useState } from "preact/hooks";
import { useCore } from "./app";

/** How far, in pixels, a pull must go to count, and the most it shows. */
export const PULL_AT = 72;
const PULL_MOST = 120;

const atTop = (): boolean => (document.scrollingElement?.scrollTop ?? 0) <= 0;

export function PullToLook(props: { children: ComponentChildren }) {
  const core = useCore();
  const from = useRef<number | null>(null);
  const [pulled, setPulled] = useState(0);
  const [looking, setLooking] = useState(false);

  const end = () => {
    const far = pulled >= PULL_AT;
    from.current = null;
    setPulled(0);
    if (!far || looking) return;
    setLooking(true);
    // At least a moment: a look answered at once would not be seen to have been made.
    const least = new Promise((done) => setTimeout(done, 700));
    void Promise.allSettled([core.call("refresh"), least]).then(() => setLooking(false));
  };

  return (
    <div
      class="pull"
      onTouchStart={(e) => {
        from.current = atTop() && e.touches.length === 1 ? e.touches[0]!.clientY : null;
      }}
      onTouchMove={(e) => {
        if (from.current === null) return;
        const dy = e.touches[0]!.clientY - from.current;
        // Halved: it gives, but not as far as the finger goes.
        setPulled(dy > 0 && atTop() ? Math.min(dy / 2, PULL_MOST) : 0);
      }}
      onTouchEnd={end}
      onTouchCancel={() => {
        from.current = null;
        setPulled(0);
      }}
    >
      {pulled > 0 || looking ? (
        <div class={`pull-mark${pulled >= PULL_AT ? " ready" : ""}`} style={{ transform: `translate(-50%, ${looking ? 24 : pulled - 24}px)` }} role="status" aria-label="Looking" data-testid="pull-mark">
          <span class={looking || pulled >= PULL_AT ? "spinner" : "spinner still"} aria-hidden="true" />
        </div>
      ) : null}
      {props.children}
    </div>
  );
}

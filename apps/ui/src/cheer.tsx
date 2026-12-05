// What progress looks like, after Android's Cheer.kt and the banner of money
// in: a check drawn in a ring once, with a few sparks, small beside a line
// that says what it was, and the line on Receive of money that came in
// (`ArrivedLine`, fed by arrivals-view.tsx). The system's setting for
// reduced motion shows the finished check at once.

import { useEffect, useRef, useState } from "preact/hooks";
import { keyOf } from "./everyday";
import { useRouter } from "./router";
import type { Activity } from "./types";

const SPARKS = Array.from({ length: 8 }, (_, i) => {
  const angle = ((i * 45 + 22.5) * Math.PI) / 180;
  return { x: Math.cos(angle), y: Math.sin(angle) };
});

/** A check in a ring, drawn once shown, `size` px; `play` false shows it done and still. */
export function Cheer(props: { size?: number; play?: boolean; sparks?: boolean }) {
  const size = props.size ?? 72;
  const sparks = props.sparks ?? true;
  return (
    <svg
      class={props.play === false ? "cheer still" : "cheer"}
      width={size}
      height={size}
      viewBox="0 0 100 100"
      fill="none"
      stroke="currentColor"
      stroke-width="6"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
      data-testid="cheer"
    >
      <circle class="cheer-ring" cx="50" cy="50" r="34" pathLength="1" transform="rotate(-90 50 50)" />
      <path class="cheer-check" d="M36 51 L46 62 L65 39" pathLength="1" />
      {sparks
        ? SPARKS.map((s, i) => (
            <line key={i} class="cheer-spark" x1={50 + s.x * 42} y1={50 + s.y * 42} x2={50 + s.x * 48} y2={50 + s.y * 48} stroke-width="4" />
          ))
        : null}
    </svg>
  );
}

// ---- Arrivals: the latest money in, for Receive's line ----

interface Arrived {
  /** How many arrivals so far in this page's life: a screen shows those after it opened. */
  seq: number;
  text: string;
  line: Activity;
}

let latest: Arrived | null = null;
const listeners = new Set<(a: Arrived) => void>();

export function announce(text: string, line: Activity): void {
  latest = { seq: (latest?.seq ?? 0) + 1, text, line };
  for (const listener of listeners) listener(latest);
}

/** The money that arrived while this screen was open, the latest, or null. */
function useArrivedSinceOpen(): Arrived | null {
  const opened = useRef(latest?.seq ?? 0);
  const [arrived, setArrived] = useState<Arrived | null>(null);
  useEffect(() => {
    const listener = (a: Arrived) => a.seq > opened.current && setArrived(a);
    listeners.add(listener);
    return () => void listeners.delete(listener);
  }, []);
  return arrived;
}

/** Money that came in while Receive is open: the cheer and what arrived, a tap opening its line. */
export function ArrivedLine() {
  const router = useRouter();
  const arrived = useArrivedSinceOpen();
  if (!arrived) return null;
  const open = () => router.push({ page: "details", sub: keyOf(arrived.line) });
  return (
    <button class="arrived-line" onClick={open} aria-label={`${arrived.text}, open`} data-testid="arrived">
      <Cheer size={72} />
      <span class="arrived-text" data-testid="received">
        {arrived.text}
      </span>
    </button>
  );
}

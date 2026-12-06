// Watches the history for money in and tells it: a banner over the screen
// (not on Receive, which says it in place by `ArrivedLine`), a buzz where
// the device has one, and a system notification while the window is out of
// sight. Mount `<Arrivals />` once in the open wallet, inside the router.

import { useEffect, useRef, useState } from "preact/hooks";
import { useAnswer, useHostState } from "./app";
import { arrivalsSince, arrivedText, comingText } from "./arrivals";
import { Cheer, announce } from "./cheer";
import { keyOf } from "./everyday";
import { notifyPayment } from "./notify";
import { useRouter } from "./router";
import type { Activity } from "./types";

/** How long the banner stays over the screen, in ms. */
const BANNER_MS = 4000;

/**
 * Watches the history for money in and tells it. Mount once inside the
 * router, while a wallet is open: `<Arrivals />`. Renders the banner.
 */
export function Arrivals() {
  const router = useRouter();
  const state = useHostState();
  const history = useAnswer<Activity[]>("history");
  const seen = useRef<Set<string> | null>(null);
  const [banner, setBanner] = useState<{ text: string; line: Activity | null; cheer: boolean } | null>(null);
  const incoming = state?.incoming;
  const onReceive = router.route.page === "receive";

  useEffect(() => {
    if (!history) return;
    const found = arrivalsSince(seen.current, history, incoming ?? []);
    seen.current = found.seen;
    if (found.arrived.length) {
      const text = arrivedText(found.arrived);
      const line = found.arrived[found.arrived.length - 1]!;
      announce(text, line);
      setBanner({ text, line: found.arrived.length === 1 ? line : null, cheer: true });
      navigator.vibrate?.(30);
      void notifyPayment(text);
    } else if (found.coming.length) {
      setBanner({ text: comingText(found.coming), line: found.coming.length === 1 ? found.coming[0]! : null, cheer: false });
    }
  }, [history, incoming]);

  useEffect(() => {
    if (!banner) return;
    const timer = setTimeout(() => setBanner(null), BANNER_MS);
    return () => clearTimeout(timer);
  }, [banner]);

  if (!banner || onReceive) return null;
  const line = banner.line;
  const body = (
    <>
      {banner.cheer ? <Cheer size={28} sparks={false} /> : null}
      <span class="banner-text">{banner.text}</span>
    </>
  );
  return (
    <div class="banner" role="status" data-testid="banner">
      {line ? (
        <button
          class="banner-body"
          onClick={() => {
            setBanner(null);
            router.push({ page: "details", sub: keyOf(line) });
          }}
        >
          {body}
        </button>
      ) : (
        <div class="banner-body">{body}</div>
      )}
    </div>
  );
}

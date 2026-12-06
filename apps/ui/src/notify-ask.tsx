// Asking, once, to tell of payments out of sight (MainActivity.kt: Android
// asks POST_NOTIFICATIONS once there is a wallet, before its first catching
// up). A browser lets a page ask only from a click, and Chrome quiets what is
// asked without one, so here it is a small sheet whose "Allow" asks in its own
// click. Shown once the wallet is open and Home is on screen, never again
// once asked or put off; not where the browser has decided already, nor where
// it has no notifications (iOS Safari outside an installed web app). The
// desktop app needs no permission: its plugin is always granted, and Settings'
// switch is its on-off. Settings keeps its switch beside this.

import { useState } from "preact/hooks";
import { useCore } from "./app";
import { canNotify, setNotify } from "./notify";
import { Button, Say, Sheet } from "./parts";
import { pageStore, readNotifyAsked, writeNotifyAsked } from "./prefs";
import { useRouter } from "./router";

/** What the page knows of notifications, so a test gives its own. */
export interface AskEnv {
  /** The browser's Notification API says: none where it has none. */
  permission: "default" | "granted" | "denied" | null;
}

export function browserAsk(): AskEnv {
  return { permission: typeof Notification === "undefined" ? null : (Notification.permission as AskEnv["permission"]) };
}

/** Whether to ask now: a page of a browser that has the API and has not decided, never asked before. */
export function shouldAsk(env: AskEnv, asked: boolean, web: boolean): boolean {
  return web && !asked && env.permission === "default";
}

export const NOTIFY_ASK_TITLE = "Tell you of payments?";
export const NOTIFY_ASK_SAYS = "Licash can show a notification with the amount when money arrives or a payment finishes while this window is out of sight. Nothing else is shown: no names, no notes.";

export function NotifyAsk() {
  const core = useCore();
  const router = useRouter();
  const [asked, setAsked] = useState(() => readNotifyAsked(pageStore()));
  const [busy, setBusy] = useState(false);
  if (!shouldAsk(browserAsk(), asked, core.kind === "web" && canNotify()) || router.route.page !== "home") return null;
  const done = () => {
    writeNotifyAsked(pageStore());
    setAsked(true);
  };
  return (
    <Sheet title={NOTIFY_ASK_TITLE} close={done} busy={busy}>
      <Say text={NOTIFY_ASK_SAYS} />
      <div class="stack">
        <Button
          label="Allow"
          disabled={busy}
          onClick={async () => {
            setBusy(true);
            // In this click: a browser asks only for one.
            await setNotify(true).catch(() => false);
            setBusy(false);
            done();
          }}
          testid="notify-allow"
        />
        <Button label="Not now" kind="quiet" onClick={done} testid="notify-not-now" />
      </div>
    </Sheet>
  );
}

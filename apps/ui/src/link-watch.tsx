// A payment link that arrived opens Send with it, once the wallet is open
// (payment-link.ts): at start, or while it runs (the desktop app's second
// launch, handed to the one running).

import { useEffect } from "preact/hooks";
import { useCore } from "./app";
import { arrived, linkOf, onLink, takeLink } from "./payment-link";
import { useRouter } from "./router";
import { sendSub } from "./send-logic";

interface Tauri {
  core: { invoke(command: string, args?: Record<string, unknown>): Promise<unknown> };
  event: { listen(event: string, handler: () => void): Promise<() => void> };
}

export function LinkWatch() {
  const core = useCore();
  const router = useRouter();
  useEffect(() => {
    const open = () => {
      const link = takeLink();
      if (!link) return;
      const route = { page: "send", sub: sendSub({ link }) } as const;
      // Already on Send: the link replaces what it was reading, as another paste would.
      if (router.route.page === "send") router.replace(route);
      else router.push(route);
    };
    const stop = onLink(open);
    open();
    // The desktop app hands over what it was opened with, and what a second launch asks it to open.
    const app = (globalThis as { __TAURI__?: Tauri }).__TAURI__;
    let live = true;
    let off: (() => void) | null = null;
    const ask = () => void app?.core.invoke("take_link").then((link) => typeof link === "string" && arrived(linkOf(link))).catch(() => {});
    if (app) {
      ask();
      void app.event.listen("link", ask).then((un) => (live ? (off = un) : un()));
    }
    return () => {
      live = false;
      off?.();
      stop();
    };
  }, [core, router]);
  return null;
}

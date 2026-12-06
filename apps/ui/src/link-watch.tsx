// A payment link that arrived opens Send with it, once the wallet is open
// (payment-link.ts): at start, or while it runs (the desktop app's second
// launch, handed to the one running).

import { useEffect } from "preact/hooks";
import { useCore } from "./app";
import { arrived, linkOf, noticed, onLink, takeLink, takeNotice } from "./payment-link";
import { fileArrived, MOST_READ } from "./handed";
import { tell } from "./toast";
import { useRouter } from "./router";
import { sendSub } from "./send-logic";

/** What is said of a file the app was opened with that could not be read. */
const FILE_UNREADABLE = "That file could not be read.";

interface Tauri {
  core: { invoke(command: string, args?: Record<string, unknown>): Promise<unknown> };
  event: { listen(event: string, handler: () => void): Promise<() => void> };
}

export function LinkWatch() {
  const core = useCore();
  const router = useRouter();
  useEffect(() => {
    const open = () => {
      const said = takeNotice();
      if (said) tell(said.text, said.failed);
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
    // A file it was opened with, read by the host as bytes (up to what a payment is, and a byte more): what it holds is read as the browser's is.
    const askFile = () =>
      void app?.core
        .invoke("take_file")
        .then((file) => {
          if (!Array.isArray(file)) return;
          const bytes = Uint8Array.from(file as number[]);
          fileArrived(bytes.subarray(0, MOST_READ), bytes.length > MOST_READ);
        })
        .catch(() => noticed(FILE_UNREADABLE, true));
    let offFile: (() => void) | null = null;
    if (app) {
      ask();
      askFile();
      void app.event.listen("link", ask).then((un) => (live ? (off = un) : un()));
      void app.event.listen("file", askFile).then((un) => (live ? (offFile = un) : un()));
    }
    return () => {
      live = false;
      off?.();
      offFile?.();
      stop();
    };
  }, [core, router]);
  return null;
}

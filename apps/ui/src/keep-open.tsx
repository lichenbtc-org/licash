// An app that cannot watch while closed says so (docs/desktop.md): a banner
// while a forced close needs it open, a guard against closing it then (the
// browser's own prompt on the web; on the desktop, the app holds the close
// back and asks the view, `main.rs`), and a notification, out of sight, of
// what needs her. The banner is only where `caps.watchesClosed` is false. Where
// it is true (Android; the desktop app with its tray, which hides its window
// instead of quitting) what needs her is still notified, in Android's words,
// and a quit from the tray is asked about only while a forced close needs it.

import { useEffect, useState } from "preact/hooks";
import { useAnswer, useCore, useHostState } from "./app";
import { closeAsks, closingNotices, keepOpen, keepOpenSays, unseen, type KeepOpen } from "./keep-open-logic";
import { pageStore, readExitsTold, writeExitsTold } from "./prefs";
import { notifyDeadline } from "./notify";
import { Icon } from "./icons";
import { Button, Say, Sheet } from "./parts";
import type { Contract, Recovery } from "./types";
import { isOpening } from "./vault-logic";
import { blockSeconds } from "./vault-logic";

interface Tauri {
  core: { invoke(command: string, args?: Record<string, unknown>): Promise<unknown> };
  event: { listen(event: string, handler: () => void): Promise<() => void> };
}

const tauri = (): Tauri | null => (globalThis as { __TAURI__?: Tauri }).__TAURI__ ?? null;

/** Whether this app must be open for vaults to be seen to: it cannot watch closed, and opens vaults. */
function useNeedsOpen(): boolean {
  const caps = useCore().caps;
  return caps.vaults && !caps.watchesClosed;
}

/** Whether there are vaults to tell of, and hold a quit for: wherever they are opened, watching closed or not. */
function useHasVaults(): boolean {
  return useCore().caps.vaults;
}

function useKeepOpen(): KeepOpen | null {
  const recoveries = useAnswer<Recovery[]>("recoveries");
  return recoveries ? keepOpen(recoveries) : null;
}

/** "Keep Licash open until block X (about ...)", while a forced close needs it. */
export function KeepOpenBanner() {
  return useNeedsOpen() ? <Banner /> : null;
}

function Banner() {
  const k = useKeepOpen();
  const state = useHostState();
  if (!k) return null;
  const says = keepOpenSays(k, state?.scan?.height ?? 0, blockSeconds(state?.network ?? null));
  return (
    <p class="notice warn keep-open" role="status" data-testid="keep-open">
      <Icon name="warning" size={18} />
      <span>{says}</span>
    </p>
  );
}

/** What was told of what needs her, out of sight (Watch.kt `exitNotices`), kept across launches as Android keeps it (`exitsTold`): read on first use. */
let told: Set<string> | null = null;

/**
 * Mounted while a wallet is open: tells of what needs her, and while a forced
 * close needs the app open, holds back closing it: asks the browser to, and
 * the desktop app, which asks back with a sheet. Nothing drawn otherwise.
 */
export function CloseGuard() {
  return useHasVaults() ? <Guard /> : null;
}

function Guard() {
  const core = useCore();
  const watching = core.caps.watchesClosed;
  const state = useHostState();
  const recoveries = useAnswer<Recovery[]>("recoveries");
  const contracts = useAnswer<Contract[]>("contracts");
  // What closing would interrupt: a forced close first, else a vault being opened.
  const forced = recoveries ? keepOpen(recoveries) : null;
  const asks = closeAsks(forced, isOpening(contracts ?? []));
  const on = asks !== null;
  const [asked, setAsked] = useState(false);

  useEffect(() => {
    told ??= readExitsTold(pageStore());
    const fresh = unseen(closingNotices(state?.exits ?? [], recoveries ?? [], watching), told);
    if (!fresh.length) return;
    // Kept before it is said, so a launch cut short does not say it again.
    writeExitsTold(pageStore(), told);
    for (const notice of fresh) void notifyDeadline(notice.text);
  }, [state?.exits, recoveries, watching]);

  // The browser asks, with its own words, before the tab goes.
  useEffect(() => {
    if (!on || core.kind !== "web" || watching) return;
    const hold = (e: BeforeUnloadEvent) => {
      e.preventDefault();
      e.returnValue = "";
    };
    addEventListener("beforeunload", hold);
    return () => removeEventListener("beforeunload", hold);
  }, [on, core.kind, watching]);

  // The desktop app is told when to hold the window's close, and asks when it did.
  useEffect(() => {
    const app = tauri();
    if (!app) return;
    void app.core.invoke("keep_open", { on }).catch(() => {});
    return () => void app.core.invoke("keep_open", { on: false }).catch(() => {});
  }, [on]);
  useEffect(() => {
    const app = tauri();
    if (!app) return;
    let live = true;
    let off: (() => void) | null = null;
    void app.event.listen("close-asked", () => setAsked(true)).then((stop) => (live ? (off = stop) : stop()));
    return () => {
      live = false;
      off?.();
    };
  }, []);

  if (!asked || asks === null) return null;
  return (
    <Sheet title="Close Licash?" close={() => setAsked(false)}>
      <Say text={asks ?? ""} />
      <div class="stack">
        <Button label="Keep Licash open" onClick={() => setAsked(false)} testid="close-keep" />
        <Button label="Close anyway" kind="danger" onClick={() => void tauri()?.core.invoke("quit")} testid="close-anyway" />
      </div>
    </Sheet>
  );
}

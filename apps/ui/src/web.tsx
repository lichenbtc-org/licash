import { render } from "preact";
import { App } from "./app";
import { failureOf, Watchers, type Core } from "./core";
import { Button, Outcome } from "./parts";
import { browserRisk } from "./storage-risk";
import type { Failure, FolderBackup, HostState } from "./types";
import { FolderBackups, dirOf, idbKv, pickDirectory, supportsFolder, type Prepared } from "./web-folder";
import type { Reply, Request, Stage } from "./worker";

// The browser's worker constructor accepts TrustedScriptURL at runtime.
type TrustedWindow = Window & {
  trustedTypes?: {
    createPolicy(name: string, rules: { createScriptURL(url: string): string }): {
      createScriptURL(url: string): string;
    };
  };
};

const root = document.getElementById("app")!;
const reload = () => location.reload();

const STAGE_TEXT: Record<Stage, string> = {
  engine: "Loading the wallet…",
  storage: "Opening your wallet's storage…",
  settings: "Almost ready…",
};
/** How long, in milliseconds, before the opening page says it is taking longer than usual. */
const SLOW_AFTER = 6000;
// What the page before the first state says (the same markup as index.html's, so the first paint and this are one page).
let opening: string = "Opening Licash…";
let slow = false;
let slowTimer: ReturnType<typeof setTimeout> | undefined;

function drawOpening() {
  render(
    <main class="page loading">
      <span role="status">{opening}</span>
      {slow ? <p class="loading-slow">This is taking longer than usual. The first visit loads the wallet engine.</p> : null}
    </main>,
    root,
  );
}

function endOpening() {
  clearTimeout(slowTimer);
}

function stopped(title: string, message: string | undefined, button: string) {
  endOpening();
  render(
    <main class="page">
      <Outcome mark="failed" title={title} line={message}>
        <Button label={button} onClick={reload} />
      </Outcome>
    </main>,
    root,
  );
}

function start() {
  const url = new URL("worker.js", import.meta.url);
  if (url.origin !== location.origin) throw new Error("The wallet worker must be on this site");
  const workerURL = url.href;
  const policy = (window as TrustedWindow).trustedTypes?.createPolicy("licash", {
    createScriptURL(candidate) {
      if (candidate !== workerURL) throw new TypeError("Unexpected wallet worker URL");
      return workerURL;
    },
  });
  const worker = new Worker(policy ? policy.createScriptURL(workerURL) : workerURL, { type: "module" });
  const watchers = new Watchers();
  // The wallet's state as last told, and what is said of the folder backup beside it.
  let lastState: HostState | null = null;
  let folderBackup: FolderBackup | null = null;
  let folder: FolderBackups | null = null;
  const withBackup = (state: HostState): HostState => (folder ? { ...state, backup: folderBackup } : state);
  const pending = new Map<number, { resolve(value: unknown): void; reject(error: Failure): void; progress?: (label: string) => void }>();
  let next = 0;
  let failure: Failure | undefined;
  let started = false;

  const fail = (message: string) => {
    if (failure) return;
    failure = { kind: "failed", message };
    worker.terminate();
    for (const { reject } of pending.values()) reject(failure);
    pending.clear();
    stopped("The wallet stopped", message, "Reload");
  };
  /** A call of the worker, answered or rejected. */
  const send = <T,>(method: string, args: Record<string, unknown> = {}, progress?: (label: string) => void): Promise<T> => {
    const id = ++next;
    return new Promise<T>((resolve, reject) => {
      pending.set(id, { resolve: (value) => resolve(value as T), reject, progress });
      try {
        worker.postMessage({ id, method, args, observe: !!progress } satisfies Request);
      } catch (e) {
        pending.delete(id);
        reject(failureOf(e));
      }
    });
  };
  /** The folder backup's calls, as the desktop host's: what the view asks for the folder (`choose_folder` is the picker, a click's work). */
  const folderCalls: Record<string, (f: FolderBackups) => Promise<unknown>> = {
    choose_folder: async (f) => (await f.start(), f.say()?.folder ?? null),
    start_backups: async () => lastState,
    backup_again: async (f) => (await f.again(), lastState),
    stop_backups: async (f) => (await f.stop(), lastState),
  };
  worker.onerror = (event) => fail(event.message || "Couldn't run the wallet worker");
  worker.onmessageerror = () => fail("Couldn't read a wallet reply");
  worker.onmessage = ({ data }: MessageEvent<Reply>) => {
    if ("fatal" in data) {
      fail(data.fatal);
    } else if ("stage" in data) {
      opening = STAGE_TEXT[data.stage];
      if (!failure && !started) drawOpening();
    } else if ("state" in data) {
      lastState = data.state;
      void folder?.seen(data.state.revision);
      watchers.tell(withBackup(data.state));
      if ("storage" in data) {
        started = true;
        endOpening();
        const persistent = data.storage === "opfs";
        if (persistent) void navigator.storage.persist?.().catch(() => {});
        // Automatic backups to a folder, where the browser can write to one and the wallet is kept (web-folder.ts).
        if (persistent && supportsFolder() && !folder) {
          folder = new FolderBackups({
            kv: idbKv(),
            pick: pickDirectory,
            restore: (raw) => dirOf(raw as Parameters<typeof dirOf>[0]),
            prepare: () => send<Prepared>("prepare_backup", { present: [], force: true, others: [] }),
            published: (generation) => send("backup_published", { generation }),
            now: Date.now,
            told: (backup) => {
              folderBackup = backup;
              if (lastState) watchers.tell(withBackup(lastState));
            },
          });
          void folder.load().catch(() => {});
          setInterval(() => void folder?.tick().catch(() => {}), 5000);
        }
        const core: Core = {
          kind: "web",
          caps: { tor: false, onchain: true, persistent, lock: persistent, vaults: true, bridges: true, cold: true, backupFiles: true, stateBundle: true, recoveryDevice: true, advanced: true, details: true, stats: true, contacts: true, holdings: true, receiveWays: true, receipts: true, watchesClosed: false, backupFolder: folder !== null, restartPreparing: true },
          async call<T>(method: string, args = {}, progress?: (label: string) => void) {
            if (failure) throw failure;
            // Backups to a folder are the page's (the picker and the handle are not the worker's); each answers the state.
            if (folder && method in folderCalls) return (await folderCalls[method]!(folder)) as T;
            // A vault is kept in storage that is to stay: asked for by the page, as a worker cannot in Chromium.
            if (method === "open_contract" || method === "open_chosen_contract" || method === "open_paid_contract") await navigator.storage.persist?.().catch(() => false);
            return send<T>(method, args, progress);
          },
          watch: (listener) => watchers.watch(listener),
          storageRisk: browserRisk,
        };
        render(<App core={core} />, root);
      }
    } else {
      const request = pending.get(data.id);
      if (!request) return;
      if ("progress" in data) return request.progress?.(data.progress);
      pending.delete(data.id);
      if ("error" in data) request.reject(data.error);
      else request.resolve(data.ok);
    }
  };
}

async function open() {
  slowTimer = setTimeout(() => {
    slow = true;
    drawOpening();
  }, SLOW_AFTER);
  if (!navigator.locks) return start();
  await navigator.locks.request("licash-wallet", { ifAvailable: true }, (lock) => {
    if (!lock) return stopped("Licash is open in another tab", undefined, "Try again");
    start();
    // The browser releases the lock when this page goes away.
    return new Promise<void>(() => {});
  });
}

void open().catch((e) => stopped("The wallet stopped", failureOf(e).message, "Reload"));

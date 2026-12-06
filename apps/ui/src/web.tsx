import { render } from "preact";
import { App } from "./app";
import { failureOf, Watchers, type Core } from "./core";
import { Button, Outcome } from "./parts";
import { browserRisk } from "./storage-risk";
import type { Failure } from "./types";
import type { Reply, Request } from "./worker";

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

function stopped(title: string, message: string | undefined, button: string) {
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
  // The page's own query goes to its worker: a test's page says there ("?vaults=test") whether it may open vaults.
  url.search = location.search;
  const workerURL = url.href;
  const policy = (window as TrustedWindow).trustedTypes?.createPolicy("licash", {
    createScriptURL(candidate) {
      if (candidate !== workerURL) throw new TypeError("Unexpected wallet worker URL");
      return workerURL;
    },
  });
  const worker = new Worker(policy ? policy.createScriptURL(workerURL) : workerURL, { type: "module" });
  const watchers = new Watchers();
  const pending = new Map<number, { resolve(value: unknown): void; reject(error: Failure): void }>();
  let next = 0;
  let failure: Failure | undefined;

  const fail = (message: string) => {
    if (failure) return;
    failure = { kind: "failed", message };
    worker.terminate();
    for (const { reject } of pending.values()) reject(failure);
    pending.clear();
    stopped("The wallet stopped", message, "Reload");
  };
  worker.onerror = (event) => fail(event.message || "Couldn't run the wallet worker");
  worker.onmessageerror = () => fail("Couldn't read a wallet reply");
  worker.onmessage = ({ data }: MessageEvent<Reply>) => {
    if ("fatal" in data) {
      fail(data.fatal);
    } else if ("state" in data) {
      watchers.tell(data.state);
      if ("storage" in data) {
        const persistent = data.storage === "opfs";
        if (persistent) void navigator.storage.persist?.().catch(() => {});
        const core: Core = {
          kind: "web",
          caps: { tor: false, onchain: true, persistent, lock: persistent, providers: true, vaults: data.vaults === true, bridges: true, cold: true, backupFiles: true, stateBundle: true, recoveryDevice: true, advanced: true, details: true, stats: true, contacts: true, holdings: true, receiveWays: true, watchesClosed: false, backupFolder: false },
          async call<T>(method: string, args = {}) {
            if (failure) throw failure;
            // A vault is kept in storage that is to stay: asked for by the page, as a worker cannot in Chromium.
            if (method === "open_contract" || method === "open_chosen_contract") await navigator.storage.persist?.().catch(() => false);
            const id = ++next;
            return new Promise<T>((resolve, reject) => {
              pending.set(id, { resolve: (value) => resolve(value as T), reject });
              try {
                worker.postMessage({ id, method, args } satisfies Request);
              } catch (e) {
                pending.delete(id);
                reject(failureOf(e));
              }
            });
          },
          watch: (listener) => watchers.watch(listener),
          storageRisk: browserRisk,
        };
        render(<App core={core} />, root);
      }
    } else {
      const request = pending.get(data.id);
      if (!request) return;
      pending.delete(data.id);
      if ("error" in data) request.reject(data.error);
      else request.resolve(data.ok);
    }
  };
}

async function open() {
  render(<main class="page loading">Opening…</main>, root);
  if (!navigator.locks) return start();
  await navigator.locks.request("licash-wallet", { ifAvailable: true }, (lock) => {
    if (!lock) return stopped("Licash is open in another tab", undefined, "Try again");
    start();
    // The browser releases the lock when this page goes away.
    return new Promise<void>(() => {});
  });
}

void open().catch((e) => stopped("The wallet stopped", failureOf(e).message, "Reload"));

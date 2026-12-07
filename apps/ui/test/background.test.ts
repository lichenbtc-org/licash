// The desktop app watching with its window closed (background.tsx, keep-open-logic.ts).

import { afterEach, describe, expect, test } from "bun:test";
import { keepWatchingSub, onBackground, readBackground, type BackgroundStatus } from "../src/background";
import { closingNotices } from "../src/keep-open-logic";
import type { ContractExit, Recovery, RecoveryStage } from "../src/types";

const status = (over: Partial<BackgroundStatus> = {}): BackgroundStatus => ({ keep_watching: true, tray: true, watches_closed: true, autostart: false, ...over });

const g = globalThis as { __TAURI__?: unknown };
afterEach(() => void delete g.__TAURI__);

const exit = (step: ContractExit["step"], over: Partial<ContractExit> = {}): ContractExit => ({ id: "c1", hub: "https://hub.example.org", step, cash_at: 0, force_at: 0, uncovered: 42_000, error: null, owed: 0, ...over });
const recovery = (stage: RecoveryStage, over: Partial<Recovery> = {}): Recovery => ({ id: "c1", stage, fee_capped: false, ...over }) as Recovery;

describe("what the app says of watching closed", () => {
  test("nothing where there is no such app, or it answers nothing usable", async () => {
    expect(await readBackground()).toBeNull();
    g.__TAURI__ = { core: { invoke: async () => undefined }, event: { listen: async () => () => {} } };
    expect(await readBackground()).toBeNull();
    g.__TAURI__ = { core: { invoke: async () => Promise.reject(new Error("no")) }, event: { listen: async () => () => {} } };
    expect(await readBackground()).toBeNull();
  });
  test("its answer is read, and a change it tells is passed on until stopped", async () => {
    let heard: ((e: { payload: BackgroundStatus }) => void) | null = null;
    let stopped = false;
    g.__TAURI__ = {
      core: { invoke: async (command: string) => (command === "background" ? status({ autostart: null }) : undefined) },
      event: {
        listen: async (_: string, handler: (e: { payload: BackgroundStatus }) => void) => {
          heard = handler;
          return () => void (stopped = true);
        },
      },
    };
    expect((await readBackground())?.autostart).toBeNull();
    const told: BackgroundStatus[] = [];
    const stop = onBackground((s) => told.push(s));
    await Promise.resolve();
    heard!({ payload: status({ keep_watching: false, watches_closed: false }) });
    expect(told.map((s) => s.keep_watching)).toEqual([false]);
    stop();
    await Promise.resolve();
    expect(stopped).toBe(true);
  });
  test("Settings says what closing does, with the choice and the tray", () => {
    expect(keepWatchingSub(status())).toBe("Closing the window hides it to the tray icon");
    expect(keepWatchingSub(status({ keep_watching: false, watches_closed: false }))).toBe("Closing the window quits");
    // No tray: quits whatever is chosen, and says why.
    expect(keepWatchingSub(status({ tray: false, watches_closed: false }))).toContain("no tray icon");
  });
});

describe("what a watching app tells of, out of sight, in Android's words", () => {
  test("the same keys as the app that must be open, in words of being online", () => {
    const exits = [exit("needs_consent"), exit("force_closing")];
    const open = closingNotices(exits, [recovery("asserted")]);
    const watching = closingNotices(exits, [recovery("asserted")], true);
    expect(watching.map((n) => n.key)).toEqual(open.map((n) => n.key));
    expect(watching[0]!.text).toBe("The contract protecting 42,000 sat ends soon. Allow exits in Settings, Recovery safety, or pay those notes out yourself.");
    expect(watching[1]!.text).toBe("Not paid out in time: a contract forced closed. Keep Licash online until it is done.");
    expect(watching[2]!.text).toBe("A hub answered a forced close. Keep Licash online with a connection until it is done, so a false proof is challenged in time.");
    for (const n of watching) expect(n.text).not.toContain("Keep Licash open");
  });
  test("what a watching app does for her is told too, which an open one shows", () => {
    expect(closingNotices([exit("cashing_out")], [], true).map((n) => n.text)).toEqual(["Paying out 42,000 sat to your address as their contract ends"]);
    expect(closingNotices([exit("folding")], [], true)[0]!.text).toContain("a contract closed with its hub");
    expect(closingNotices([exit("cashing_out"), exit("folding")], [])).toEqual([]);
    expect(closingNotices([exit("cashing_out", { error: "x" })], [], true)).toEqual([]);
  });
  test("nothing for what waits, covers or pays; a hub is never named", () => {
    expect(closingNotices([exit("waiting"), exit("covered"), exit("paying")], [recovery("requested")], true)).toEqual([]);
    for (const n of closingNotices([exit("needs_consent"), exit("never_fitted")], [recovery("asserted")], true)) expect(n.text).not.toContain("hub.example.org");
  });
});

describe("the capability follows the app", () => {
  test("the desktop view's is the app's word, false until it says", async () => {
    const source = await Bun.file("src/desktop.tsx").text();
    expect(source).toContain("watchesClosed: false");
    expect(source).toContain("watches_closed");
  });
});

import { describe, expect, test } from "bun:test";
import { parentOf, Router, type HistoryHost } from "../src/router";

/** A window's history, as far as the router uses it: entries, a position, popstate on going back. */
function fakeWindow() {
  const entries: unknown[] = [null];
  let at = 0;
  const listeners = new Set<() => void>();
  const host: HistoryHost & { go(to: number): void; entries: unknown[] } = {
    entries,
    history: {
      get state() {
        return entries[at];
      },
      pushState(state) {
        entries.splice(at + 1, entries.length, state);
        at++;
      },
      replaceState(state) {
        entries[at] = state;
      },
      back() {
        host.go(at - 1);
      },
    },
    addEventListener: (_, listener) => void listeners.add(listener),
    removeEventListener: (_, listener) => void listeners.delete(listener),
    go(to) {
      if (to < 0 || to >= entries.length) return;
      at = to;
      for (const listener of listeners) listener();
    },
  };
  return host;
}

describe("the router", () => {
  test("starts on Home, one entry of the browser's history", () => {
    const host = fakeWindow();
    const router = new Router(host);
    expect(router.route).toEqual({ page: "home" });
    expect(router.canPop).toBe(false);
    expect(host.entries).toEqual([{ licash: 0 }]);
  });

  test("push opens a screen and an entry; pop returns to the one below", () => {
    const host = fakeWindow();
    const router = new Router(host);
    router.push({ page: "settings" });
    router.push({ page: "settings", sub: "hubs" });
    expect(router.route).toEqual({ page: "settings", sub: "hubs" });
    expect(host.entries).toHaveLength(3);
    router.pop();
    expect(router.route).toEqual({ page: "settings" });
    router.pop();
    expect(router.route).toEqual({ page: "home" });
  });

  test("the browser's back does what pop does, and forward comes back", () => {
    const host = fakeWindow();
    const router = new Router(host);
    router.push({ page: "send" });
    router.push({ page: "receive" });
    host.go(1);
    expect(router.route).toEqual({ page: "send" });
    host.go(0);
    expect(router.route).toEqual({ page: "home" });
    host.go(2);
    expect(router.route).toEqual({ page: "receive" });
  });

  test("a push after going back drops what was forward", () => {
    const host = fakeWindow();
    const router = new Router(host);
    router.push({ page: "send" });
    host.go(0);
    router.push({ page: "receive" });
    expect(router.route).toEqual({ page: "receive" });
    host.go(2);
    expect(router.route).toEqual({ page: "receive" });
  });

  test("replace swaps the current screen without a new entry", () => {
    const host = fakeWindow();
    const router = new Router(host);
    router.push({ page: "send" });
    router.replace({ page: "activity" });
    expect(router.route).toEqual({ page: "activity" });
    expect(host.entries).toHaveLength(2);
    router.pop();
    expect(router.route).toEqual({ page: "home" });
  });

  test("pushing the screen already shown does nothing", () => {
    const host = fakeWindow();
    const router = new Router(host);
    router.push({ page: "send" });
    router.push({ page: "send" });
    expect(host.entries).toHaveLength(2);
  });

  test("pop with nothing below goes up to the parent, none from Home", () => {
    const router = new Router(fakeWindow(), { page: "settings", sub: "hubs" });
    router.pop();
    expect(router.route).toEqual({ page: "settings" });
    router.pop();
    expect(router.route).toEqual({ page: "home" });
    router.pop();
    expect(router.route).toEqual({ page: "home" });
  });

  test("parentOf: a sub-page's page, then Home", () => {
    expect(parentOf({ page: "settings", sub: "network" })).toEqual({ page: "settings" });
    expect(parentOf({ page: "send" })).toEqual({ page: "home" });
    expect(parentOf({ page: "home" })).toBeNull();
  });

  test("switchTo puts a top-level page beside Home, not on another", () => {
    const host = fakeWindow();
    const router = new Router(host);
    router.switchTo({ page: "activity" });
    router.switchTo({ page: "send" });
    expect(router.route).toEqual({ page: "send" });
    expect(host.entries).toHaveLength(2);
    router.switchTo({ page: "home" });
    expect(router.route).toEqual({ page: "home" });
    expect(router.canPop).toBe(false);
  });

  test("an entry from before a reload has no screen and is ignored", () => {
    const host = fakeWindow();
    const router = new Router(host);
    router.push({ page: "send" });
    router.home();
    host.go(1);
    expect(router.route).toEqual({ page: "home" });
  });

  test("subscribers hear every change, until they stop", () => {
    const host = fakeWindow();
    const router = new Router(host);
    let heard = 0;
    const stop = router.subscribe(() => heard++);
    router.push({ page: "send" });
    host.go(0);
    stop();
    router.push({ page: "receive" });
    expect(heard).toBe(2);
  });
});

describe("U3 pages", () => {
  test("a payment's details and Stats go up to Activity, Money and Contacts to Home", () => {
    expect(parentOf({ page: "details", sub: "sent:abc" })).toEqual({ page: "activity" });
    expect(parentOf({ page: "stats" })).toEqual({ page: "activity" });
    expect(parentOf({ page: "money", sub: "onchain" })).toEqual({ page: "money" });
    expect(parentOf({ page: "money" })).toEqual({ page: "home" });
    expect(parentOf({ page: "contacts" })).toEqual({ page: "home" });
  });
});

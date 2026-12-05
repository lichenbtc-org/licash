import { describe, expect, test } from "bun:test";
import { healthOf } from "../src/health";
import type { Connection } from "../src/types";

const row = (kind: Connection["kind"], state: Connection["state"], name: string = kind): Connection => ({ kind, name, state, detail: "", ms: null, url: null });

describe("the dot", () => {
  test("is green when every connection is up, and when there are none", () => {
    expect(healthOf([])).toBe("ok");
    expect(healthOf([row("bitcoin", "ok"), row("hub", "ok"), row("relays", "ok")])).toBe("ok");
  });

  test("is amber while something connects", () => {
    expect(healthOf([row("bitcoin", "trying"), row("hub", "ok")])).toBe("trying");
    expect(healthOf([row("hub", "trying", "a")])).toBe("trying");
  });

  test("is amber, not red, when one of several hubs does not answer", () => {
    expect(healthOf([row("hub", "ok", "a"), row("hub", "down", "b")])).toBe("partial");
  });

  test("is red when every hub, Bitcoin, the relays or Tor is down", () => {
    expect(healthOf([row("hub", "down", "a")])).toBe("down");
    expect(healthOf([row("hub", "down", "a"), row("hub", "down", "b")])).toBe("down");
    expect(healthOf([row("hub", "ok"), row("bitcoin", "down")])).toBe("down");
    expect(healthOf([row("hub", "ok"), row("relays", "down")])).toBe("down");
    expect(healthOf([row("hub", "ok"), row("tor", "down")])).toBe("down");
  });

  test("red outranks amber", () => {
    expect(healthOf([row("hub", "down", "a"), row("hub", "ok", "b"), row("relays", "down")])).toBe("down");
    expect(healthOf([row("bitcoin", "trying"), row("relays", "down")])).toBe("down");
  });
});

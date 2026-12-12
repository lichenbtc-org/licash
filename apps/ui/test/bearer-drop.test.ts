import { describe, expect, test } from "bun:test";
import { BEARER_DROP_WARNING, attemptDrop, attemptFetch, dropExpiry, dropFetchWords, dropHosts } from "../src/bearer-logic";
import type { BearerDropCode, BearerScanned, Scanned } from "../src/types";

const code: BearerDropCode = {
  text: "LICASH-DROP-TEXT",
  qr: "LICASH-DROP-QR",
  relays: ["wss://relay.one.example", "wss://relay.two.example:8443/path", "wss://relay.one.example"],
  expires_at: Date.UTC(2031, 0, 15, 12) / 1000,
};

const bearer: BearerScanned = {
  type: "bearer",
  id: "b1",
  amount_msat: 1_000_000,
  hub: "https://hub.example",
  trusted: true,
  fee_msat: 0,
  made_here: false,
  state: null,
  text: "LICASH-BEARER-TEXT",
};

describe("the small code of a waiting note", () => {
  test("its relays are shown as hosts only, each once", () => {
    expect(dropHosts(code.relays)).toEqual(["relay.one.example", "relay.two.example:8443"]);
  });

  test("its expiry is a date, with the year once it is another", () => {
    expect(dropExpiry(code.expires_at)).toBe("Kept on relays until Jan 15, 2031");
  });

  test("the warning says who can take it and that the note needs no relay", () => {
    expect(BEARER_DROP_WARNING).toContain("Anyone with this code can take the money until it is taken");
    expect(BEARER_DROP_WARNING).toContain("still work without relays");
  });

  test("a code made is the host's answer, asked with the note's id", async () => {
    const asked: unknown[] = [];
    const made = await attemptDrop(async () => (asked.push("bearer_drop"), code));
    expect(made).toEqual({ type: "dropped", code });
    expect(asked).toEqual(["bearer_drop"]);
  });

  test("a failure is kept as a failure, for the note view to say softly", async () => {
    const made = await attemptDrop(async () => {
      throw { kind: "invalid", message: "its hub names no relay to leave it on" };
    });
    expect(made).toEqual({ type: "failed", failure: { kind: "invalid", message: "its hub names no relay to leave it on" } });
  });
});

describe("fetching a note left on relays", () => {
  test("the step names the relays and says fetching tells them this device's address", () => {
    const said = dropFetchWords(["wss://relay.one.example", "wss://relay.two.example"]);
    expect(said).toContain("relay.one.example, relay.two.example");
    expect(said).toContain("this device's address");
    expect(dropFetchWords(["wss://relay.one.example"])).toContain("that relay");
  });

  test("a bearer note fetched goes on to be taken", async () => {
    expect(await attemptFetch(async () => bearer)).toEqual({ type: "fetched", scanned: bearer });
  });

  test("a failure of the relays is said as it came", async () => {
    const failure = { kind: "invalid", message: "the relays hold no bearer note for this code: it may have expired, two weeks after it was left" };
    const found = await attemptFetch(async () => {
      throw failure;
    });
    expect(found).toEqual({ type: "failed", failure });
  });

  test("anything but a bearer note is not taken", async () => {
    const other: Scanned = { type: "payment" };
    const found = await attemptFetch(async () => other);
    expect(found.type).toBe("failed");
  });
});

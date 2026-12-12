import { describe, expect, test } from "bun:test";
import { titleOf } from "../src/activity";
import { bridgeLineTitle, doneeName, dustName, dustRole, dustRows, satsText, staleDust, unansweredDust } from "../src/dust-logic";
import { msatOf } from "../src/format";
import { paidOut, signOf } from "../src/everyday";
import { doing } from "../src/home-logic";
import { finishedWords } from "../src/settled";
import { statusOf } from "../src/details";
import type { Activity, Dust } from "../src/types";

const hub: Dust = { place: "hub", url: "https://hub.example.org:8080", name: "https://hub.example.org:8080", amount_msat: 500 };
const bridge: Dust = { place: "bridge", url: "https://bridge.example", name: "Alby", amount_msat: 12_345 };
const donation: Activity = { id: "d1", kind: "dust_donation", state: "done", amount_msat: 500, fee_msat: 0, detail: hub.url, at: 1, memo: null, from: null, code: null };

describe("what a dust donation is called and how it reads", () => {
  test("it is a line of money sent, with no fee", () => {
    expect(titleOf({ kind: "dust_donation" })).toBe("Dust donation");
    expect(paidOut("dust_donation")).toBe(true);
    expect(signOf("dust_donation", "done")).toBe("\u2212");
  });

  test("under way, done and failed are said as a donation", () => {
    expect(doing({ kind: "dust_donation", amount_msat: 500 }, false)).toBe("Donating 0.5 sat");
    expect(finishedWords(donation)).toBe("Donated 0.5 sat");
    expect(finishedWords({ ...donation, state: "failed" })).toBe("Donating 0.5 sat failed");
    expect(statusOf(donation, false, null)).toBe("Donated");
    expect(statusOf({ ...donation, state: "pending" }, false, null)).toBe("Under way");
    expect(statusOf({ ...donation, state: "failed" }, false, null)).toBe("Not donated");
  });

  test("a bridge account's line says it too", () => {
    expect(bridgeLineTitle({ incoming: false, dust_donation: true })).toBe("Dust donation");
    expect(bridgeLineTitle({ incoming: false, dust_donation: false })).toBe("Sent");
    expect(bridgeLineTitle({ incoming: true, dust_donation: false })).toBe("Received");
  });
});

describe("the confirmation of a donation", () => {
  test("names the hub by its host and the bridge by its name, and the role of each", () => {
    expect(dustName(hub)).toBe("hub.example.org:8080");
    expect(dustRole(hub)).toBe("hub");
    expect(dustName(bridge)).toBe("Alby");
    expect(dustRole(bridge)).toBe("bridge operator");
  });

  test("shows the amount to the msat, no fee and nothing left there", () => {
    expect(dustRows(hub)).toEqual([
      ["To", "hub.example.org:8080, hub", "dust-to"],
      ["Amount", "0.5 sat", "dust-amount"],
      ["Fee", "0 sat", "dust-fee"],
      ["Left there", "0 sat", "dust-left"],
    ]);
    expect(dustRows(bridge)[1]).toEqual(["Amount", "12.345 sat", "dust-amount"]);
    expect(dustRows(bridge)[0]![1]).toBe("Alby, bridge operator");
  });

  test("a stale refusal is told from other failures", () => {
    expect(staleDust("amount is not the dust held: 300")).toBe(true);
    expect(staleDust("hub unreachable")).toBe(false);
  });

  test("only a bridge that did not answer leaves a donation pending", () => {
    expect(unansweredDust(bridge, { kind: "unavailable" })).toBe(true);
    expect(unansweredDust(bridge, { kind: "invalid" })).toBe(false);
    expect(unansweredDust(hub, { kind: "unavailable" })).toBe(false);
  });
});

describe("whom a donation went to", () => {
  test("a bridge by its name, a hub or an unknown bridge by its host", () => {
    const bridges = [{ url: "https://bridge.example/", name: "Alby" }, { url: "https://nameless.example", name: null }];
    expect(doneeName("https://bridge.example", bridges)).toBe("Alby");
    expect(doneeName("https://nameless.example", bridges)).toBe("nameless.example");
    expect(doneeName("https://hub.example.org:8080", bridges)).toBe("hub.example.org:8080");
  });
});

describe("withdraw all", () => {
  test("the amount typed back is exactly the one offered, to the msat", () => {
    for (const amount of [1, 999, 1_000, 12_345, 1_234_567_890]) expect(msatOf(satsText(amount))).toBe(amount);
    expect(satsText(1_234_500)).toBe("1234.5");
  });
});

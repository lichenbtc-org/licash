// A coin sent onchain, whole, in the history (Details.kt, Watch.kt, Glance.kt, History.kt): its line, its details and what is told of it.

import { describe, expect, test } from "bun:test";
import { titleOf } from "../src/activity";
import { statusOf } from "../src/details";
import { isIncoming, paidOut, signOf } from "../src/everyday";
import { doing } from "../src/home-logic";
import { finishedWords, news, settled } from "../src/settled";
import type { Activity, Details } from "../src/types";
import { history } from "./fixtures";

const ADDRESS = "bcrt1qrp33g0q5c5txsp9arysrx4k6zdkfs4nce4xj0gdcccefvpysxf3qzf4jry";
const sent = (state: Activity["state"]): Activity => ({ ...history[0]!, id: "ab".repeat(32), kind: "sent_onchain", state, amount_msat: 120_000_000, fee_msat: 3_456_000, detail: ADDRESS, at: state === "done" ? 1_800_000_000 : null });
const details = (height: number | null): Details => ({ type: "sent_onchain", to: ADDRESS, tx: { txid: "ab".repeat(32), fee: 3_456, height, confirmations: height === null ? 0 : 3 } });

describe("a coin sent onchain is a line of the history", () => {
  test("called as a payout is, its amount at the end with the sign of money out", () => {
    expect(titleOf(sent("done"))).toBe("Sent onchain");
    expect(titleOf(sent("pending"))).toBe("Sent onchain");
    expect(titleOf({ kind: "payout" })).toBe("Sent onchain");
    expect(paidOut("sent_onchain")).toBe(true);
    expect(isIncoming("sent_onchain")).toBe(false);
    expect(signOf("sent_onchain")).toBe("−");
  });
  test("under way, it is said as sending, its amount with it", () => {
    expect(doing(sent("pending"), false)).toBe("Sending 120,000 sat");
  });
});

describe("what is told of it", () => {
  test("done, in a payout's words; under way, nothing yet", () => {
    expect(finishedWords(sent("done"))).toBe("Sent 120,000 sat onchain");
    expect(news(sent("done"))).toBe("Sent 120,000 sat onchain");
    expect(finishedWords(sent("pending"))).toBeNull();
    expect(settled(sent("pending"))).toBeNull();
  });
});

describe("its details", () => {
  test("say it arrived once in a block, else that it was sent and waits for one", () => {
    expect(statusOf(sent("done"), false, details(800_001))).toBe("Arrived");
    expect(statusOf(sent("pending"), false, details(null))).toBe("Sent. Confirming, about 10 min");
  });
});

describe("the coin that was sent, on its own line", () => {
  const coin = (more: Partial<Extract<Details, { type: "coin" }>>): Details => ({ type: "coin", tx: { txid: "cd".repeat(32), fee: null, height: 800_000, confirmations: 3 }, vout: 1, change: false, moving: null, ...more });
  const received: Activity = { ...history[0]!, id: `${"cd".repeat(32)}:1`, kind: "onchain", state: "done", amount_msat: 12_000_000 };
  test("says it was sent, not that it is yours or being added", () => {
    expect(statusOf(received, false, coin({ sent_by: "ab".repeat(32) }))).toBe("Sent onchain");
    // Whatever else it says is as before.
    expect(statusOf(received, false, coin({}))).toBe("Yours, onchain");
    expect(statusOf(received, false, coin({ moving: "x" }))).toBe("Being added to your balance");
    // The coin that paid for a contract is spent, not the wallet's.
    expect(statusOf(received, false, coin({ contract: true }))).toBe("Spent on a contract");
  });
  test("its line stays what was received: done, with its amount", () => {
    expect(titleOf(received)).toBe("Onchain");
    expect(signOf("onchain")).toBe("+");
  });
});

// ---- Android says the same ----

const ANDROID = "../mobile/android/app/src/main/kotlin/org/licash/wallet";
describe("Android's words for it are the view's", () => {
  test("its title, status and what is told of it", async () => {
    const kotlin = await Bun.file(`${ANDROID}/ui/Details.kt`).text();
    expect(kotlin).toContain('Kind.SENT_ONCHAIN -> "Sent onchain"');
    expect(kotlin).toContain('is Details.SentOnchain -> if (activity.state == State.DONE) "Arrived" else "Sent. $CONFIRMING"');
    expect(kotlin).toContain('FeeLine("Network fee"');
    // The coin that was sent says so, and links its sending.
    expect(kotlin).toContain('details.sentBy != null -> "Sent onchain"');
    expect(kotlin).toContain('Entry("Sent in"');
    expect(await Bun.file("src/details.tsx").text()).toContain('title="Sent in"');
    const watch = await Bun.file(`${ANDROID}/Watch.kt`).text();
    expect(watch).toContain('Kind.PAYOUT, Kind.SENT_ONCHAIN -> "Sent $amount onchain"');
    expect(watch).toContain('Kind.PAYOUT, Kind.SENT_ONCHAIN -> "Sending $amount onchain"');
    expect(await Bun.file(`${ANDROID}/ui/Glance.kt`).text()).toContain('Kind.SENT, Kind.LIGHTNING, Kind.PAYOUT, Kind.SENT_ONCHAIN -> "Sending');
  });
});

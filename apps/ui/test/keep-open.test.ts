import { describe, expect, test } from "bun:test";
import { closingNotices, keepOpen, keepOpenSays, openBefore, unwatchedSays } from "../src/keep-open-logic";
import type { ContractExit, ContractSafety, Recovery, RecoveryStage } from "../src/types";

const recovery = (stage: RecoveryStage, over: Partial<Recovery> = {}): Recovery => ({
  id: "c1",
  stage,
  irrevocable: false,
  claimed: 80_000,
  notes: 6,
  request: null,
  publication: null,
  timeout: null,
  sweep: null,
  next_at: null,
  error: null,
  response: null,
  deadline: null,
  proved: false,
  assertion: null,
  payout: null,
  corrected: null,
  received: null,
  fold: null,
  fee_capped: false,
  steps: [],
  ...over,
});

const exit = (step: ContractExit["step"], over: Partial<ContractExit> = {}): ContractExit => ({ id: "c1", hub: "https://hub.example.org", step, cash_at: 0, force_at: 0, uncovered: 42_000, error: null, owed: 0, ...over });

const plan = (over: Partial<ContractSafety> = {}): ContractSafety => ({ request_by: 1_000, assert_height: 1_100, response_window: 50, exit_margin: 100, timeout_slack: 10, challenge_window: 144, exit_blocks: 300, ...over });

describe("a forced close that needs the app open", () => {
  test("only while her request is on its way or the hub's answer and proof are to be checked", () => {
    for (const stage of ["requesting", "requested", "answered", "asserted", "challenging", "challenged"] as const) {
      expect(keepOpen([recovery(stage)])?.count).toBe(1);
    }
    for (const stage of ["folding", "claimed", "timing_out", "sweeping", "done", "lost", "paid"] as const) {
      expect(keepOpen([recovery(stage)])).toBeNull();
    }
    expect(keepOpen([])).toBeNull();
  });
  test("until the window running ends: the answer's deadline once the hub answered, the next step's block before", () => {
    expect(keepOpen([recovery("requested", { next_at: 1_300 })])?.until).toBe(1_300);
    expect(keepOpen([recovery("answered", { next_at: 9_999, deadline: 1_250 })])?.until).toBe(1_250);
    expect(keepOpen([recovery("requested", { next_at: 1_300 }), recovery("asserted", { next_at: 1_400 })])?.until).toBe(1_400);
  });
  test("no block said if one forced close does not say", () => {
    expect(keepOpen([recovery("requested", { next_at: 1_300 }), recovery("requesting")])?.until).toBeNull();
  });
  test("the banner says the block and about how long, or only that it is to be kept open", () => {
    const k = { until: 1_300, count: 1 };
    expect(keepOpenSays(k, 1_000, 600)).toBe("Keep Licash open until block 1,300 (about 2 days from now)");
    expect(keepOpenSays(k, 0, 600)).toBe("Keep Licash open until block 1,300");
    expect(keepOpenSays(k, 1_300, 600)).toBe("Keep Licash open until the forced close is done");
    expect(keepOpenSays({ until: null, count: 1 }, 1_000, 600)).toBe("Keep Licash open until the forced close is done");
  });
});

describe("the sheets' line on a vault nobody watches closed", () => {
  const now = Math.floor(new Date(2026, 11, 6, 12, 0).getTime() / 1000);
  test("says it is checked only while open, what happens, and when with its block", () => {
    const says = unwatchedSays(4_320, 100_000, 600, now);
    expect(says).toContain("Licash checks this contract only while it is open.");
    expect(says).toContain("before ");
    expect(says).toContain("(block 104,320)");
    expect(says).toContain("your notes stay at the hub, unprotected, and its reserve comes back to you");
  });
  test("without a height, the date alone; without a length, none", () => {
    expect(unwatchedSays(4_320, 0, 600, now)).not.toContain("block");
    const generic = unwatchedSays(0, 0, 600, now);
    expect(generic).toContain("isn't opened before the contract ends");
    expect(generic).not.toContain("(block");
  });
});

describe("the card's Open Licash before", () => {
  const now = Math.floor(new Date(2026, 11, 6, 12, 0).getTime() / 1000);
  test("once the request's block is within the exit margin and no consent to exit is given", () => {
    expect(openBefore(plan(), 950, 600, now, false)).toContain("Open Licash before ");
    expect(openBefore(plan(), 950, 600, now, false)).toContain("(block 1,000)");
  });
  test("not while far, consented, unknown or the chain is not known", () => {
    expect(openBefore(plan(), 500, 600, now, false)).toBeNull();
    expect(openBefore(plan(), 950, 600, now, true)).toBeNull();
    expect(openBefore(plan({ request_by: null }), 950, 600, now, false)).toBeNull();
    expect(openBefore(null, 950, 600, now, false)).toBeNull();
    expect(openBefore(plan(), 0, 600, now, false)).toBeNull();
  });
  test("past it, says to open now", () => {
    expect(openBefore(plan(), 1_050, 600, now, false)).toStartWith("Open Licash now");
  });
});

describe("what is told out of sight (Watch.kt exitNotices)", () => {
  test("a vault ending without her consent, with and without what is owed her", () => {
    expect(closingNotices([exit("needs_consent")], [])[0]!.text).toContain("The contract protecting 42,000 sat ends soon");
    expect(closingNotices([exit("needs_consent", { owed: 5_000 })], [])[0]!.text).toContain("5,000 sat of payments owed to you");
  });
  test("a vault forced closed for her, or failing to be", () => {
    expect(closingNotices([exit("force_closing")], [])[0]!.text).toContain("Keep Licash open until it is done");
    const failed = closingNotices([exit("force_closing", { error: "no fee" })], [])[0]!;
    expect(failed.key).toContain("failed");
    expect(failed.text).toContain("Open Licash to try again");
  });
  test("a hub's answer to a forced close, and a claim's fee too low", () => {
    expect(closingNotices([], [recovery("asserted")]).map((n) => n.key)).toEqual(["dispute c1"]);
    expect(closingNotices([], [recovery("claimed", { fee_capped: true })]).map((n) => n.key)).toEqual(["fee c1"]);
    expect(closingNotices([], [recovery("done", { fee_capped: true })])).toEqual([]);
  });
  test("nothing for what waits, covers or pays; a hub is never named", () => {
    expect(closingNotices([exit("waiting"), exit("covered"), exit("paying"), exit("cashing_out")], [recovery("requested")])).toEqual([]);
    for (const n of closingNotices([exit("needs_consent"), exit("never_fitted")], [recovery("asserted")])) expect(n.text).not.toContain("hub.example.org");
  });
});

describe("the capability", () => {
  test("is false where the app cannot watch while closed, in every literal", async () => {
    expect(await Bun.file("src/desktop.tsx").text()).toContain("watchesClosed: false");
    expect(await Bun.file("src/web.tsx").text()).toContain("watchesClosed: false");
    const mock = await Bun.file("src/mock.tsx").text();
    expect(mock).toContain("watchesClosed: false");
    expect(mock).toContain('watchesClosed: kind === "android"');
  });
});

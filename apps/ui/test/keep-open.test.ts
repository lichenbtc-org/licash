import { describe, expect, test } from "bun:test";
import { closingNotices, keepOpen, keepOpenSays, openBefore, unwatchedDetail, unwatchedSays } from "../src/keep-open-logic";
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

describe("the sheet's notice on a contract nobody looks after closed", () => {
  test("says to keep it open while set up, and what happens if nobody comes back", () => {
    const says = unwatchedSays(false);
    expect(says.text).toContain("then come back now and then");
    expect(says.more).toContain("your balance stays at the hub, not protected, and the reserve comes back to you");
  });
  test("with a reserve of hers it says it comes back, and with none it says nothing does", () => {
    expect(unwatchedSays(false, 25_000).more).toContain("and the reserve comes back to you");
    const none = unwatchedSays(false, 0).more!;
    expect(none).toContain("your balance stays at the hub, not protected.");
    expect(none).not.toContain("reserve");
  });
  test("a contract's own notice, with no reserve, never says one comes back", () => {
    const plan = { request_by: 1_000 } as ContractSafety;
    expect(unwatchedDetail(plan, 0, 600, 0, false, false, 25_000).text).toContain("the reserve comes back to you");
    for (const height of [0, 500, 1_050]) expect(unwatchedDetail(plan, height, 600, 0, false, false, 0).text).not.toContain("reserve");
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
  test("a claim's fee too low says what pays it by the contract's reserve: none, or not known, as before", () => {
    const told = (reserve?: number | null, watching = false) => closingNotices([], [recovery("claimed", { fee_capped: true, reserve })], watching)[0]!.text;
    for (const watching of [false, true]) {
      expect(told(25_000, watching)).toContain("than its reserve pays");
      expect(told(null, watching)).toContain("than its reserve pays");
      expect(told(undefined, watching)).toContain("than its reserve pays");
      expect(told(0, watching)).not.toContain("reserve");
      expect(told(0, watching)).toContain("paid from your coins");
    }
  });
  test("a claim's fee too low says now, and by when from the claim's last safe block, in each case", () => {
    const now = Math.floor(new Date(2026, 11, 6, 12, 0).getTime() / 1000);
    const told = (publish_by: number | null | undefined, height: number, blockSecs = 600, reserve: number | null = 25_000, watching = false) =>
      closingNotices([], [recovery("claimed", { fee_capped: true, reserve, publish_by })], watching, { height, blockSecs, now })[0]!.text;
    for (const watching of [false, true]) {
      for (const reserve of [25_000, null, 0]) {
        const lead = reserve === 0 ? "than the one set for it to get its claim onchain, paid from your coins." : "than its reserve pays to get its claim onchain.";
        expect(told(1_006, 1_000, 600, reserve, watching)).toMatch(new RegExp(`${lead} Open Licash and allow it now: it has until about Dec 6, \\d+:\\d\\d [AP]M\\.$`));
        for (const unknown of [told(null, 1_000, 600, reserve, watching), told(undefined, 1_000, 600, reserve, watching), told(1_006, 0, 600, reserve, watching)]) {
          expect(unknown).toBe(`A forced close needs a higher fee ${lead} Open Licash and allow it now: how long it has left is not known.`);
        }
        for (const height of [1_006, 1_007]) {
          expect(told(1_006, height, 600, reserve, watching)).toBe(`A forced close needs a higher fee ${lead} Open Licash and allow it now: its time has run out, and the close fails if the hub takes back what it claimed first.`);
        }
      }
    }
  });
  test("the time named is the blocks left times the network's block time", () => {
    const now = Math.floor(new Date(2026, 11, 6, 12, 0).getTime() / 1000);
    const at = (blockSecs: number) => closingNotices([], [recovery("claimed", { fee_capped: true, publish_by: 1_006 })], false, { height: 1_000, blockSecs, now })[0]!.text;
    expect(at(600)).toContain("until about Dec 6, 1:00 PM.");
    expect(at(30)).toContain("until about Dec 6, 12:03 PM.");
  });
  test("the time named says its year only when it is not the year it is told in", () => {
    const at = (now: Date) => closingNotices([], [recovery("claimed", { fee_capped: true, publish_by: 1_006 })], false, { height: 1_000, blockSecs: 600, now: Math.floor(now.getTime() / 1000) })[0]!.text;
    expect(at(new Date(2031, 11, 31, 22, 0))).toContain("until about Dec 31, 11:00 PM.");
    expect(at(new Date(2031, 11, 31, 23, 30))).toContain("until about Jan 1, 2032, 12:30 AM.");
  });
  test("a claim's time never names an hour that goes stale, or says a span", () => {
    for (const publish_by of [1_006, null, 990]) {
      const text = closingNotices([], [recovery("claimed", { fee_capped: true, publish_by })], false, { height: 1_000, blockSecs: 30, now: 0 })[0]!.text;
      expect(text).not.toMatch(/within the hour|about an hour|min\b|sec\b/);
    }
  });
  test("a contract closed with its hub says its reserve comes back only if it holds one", () => {
    const told = (reserve?: number | null) => closingNotices([exit("folding", { reserve })], [], true)[0]!.text;
    expect(told(25_000)).toContain("and its reserve are on their way back");
    expect(told(null)).toContain("and its reserve are on their way back");
    expect(told(0)).toBe("Contract paid out and closed: what was left is on its way back onchain");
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

describe("Android says a claim's time as the view does (Watch.kt, Protect.kt, Words.kt)", () => {
  const ANDROID = "../mobile/android/app/src/main/kotlin/org/licash/wallet";
  test("its notice: the same lead, then now and by when, not known, or passed", async () => {
    const watch = await Bun.file(`${ANDROID}/Watch.kt`).text();
    const logic = await Bun.file("src/keep-open-logic.ts").text();
    for (const fragment of [
      "A forced close needs a higher fee than the one set for it to get its claim onchain, paid from your coins. ",
      "A forced close needs a higher fee than its reserve pays to get its claim onchain. ",
      "Open Licash and allow it now: it has until about ${blockClock(window.blocks, blockSecs, now)}.",
      "Open Licash and allow it now: how long it has left is not known.",
      "Open Licash and allow it now: its time has run out, ",
      "and the close fails if the hub takes back what it claimed first.",
    ]) {
      expect(watch).toContain(fragment);
    }
    for (const fragment of [
      "A forced close needs a higher fee than the one set for it to get its claim onchain, paid from your coins.",
      "A forced close needs a higher fee than its reserve pays to get its claim onchain.",
      "Open Licash and allow it now: it has until about ${dateOf(chain.now + window.blocks * chain.blockSecs, chain.now)}.",
      "Open Licash and allow it now: how long it has left is not known.",
      "Open Licash and allow it now: its time has run out, and the close fails if the hub takes back what it claimed first.",
    ]) {
      expect(logic).toContain(fragment);
    }
    expect(watch).not.toContain("allow it within the hour");
    expect(logic).not.toContain("within the hour");
  });
  test("its fee sheet's sentence in each case", async () => {
    const protect = await Bun.file(`${ANDROID}/ui/Protect.kt`).text();
    const view = await Bun.file("src/vault-logic.ts").text();
    for (const fragment of [
      "It must be in a block within about ${window.span} ($blocks), or the close fails and what it claimed is lost.",
      "It must be in a block soon, or the close fails and what it claimed is lost. ",
      "How long is left is not known: allow it now.",
      "Its time has run out: the hub can now take back what it claimed, and the close fails if it does. ",
      "It can still get in a block first: allow it now.",
      '"1 block" else "${digits(window.blocks.toULong())} blocks"',
    ]) {
      expect(protect).toContain(fragment);
    }
    for (const fragment of [
      "It must be in a block within about ${window.span} (${window.blocks === 1",
      "or the close fails and what it claimed is lost.",
      "It must be in a block soon, or the close fails and what it claimed is lost. How long is left is not known: allow it now.",
      "Its time has run out: the hub can now take back what it claimed, and the close fails if it does. It can still get in a block first: allow it now.",
    ]) {
      expect(view).toContain(fragment);
    }
    expect(protect).not.toContain("within about an hour");
  });
  test("its three cases are decided as the view's helper does", async () => {
    const words = await Bun.file(`${ANDROID}/ui/Words.kt`).text();
    expect(words).toContain("if (publishBy == null || height <= 0) return PublishWindow.Unknown");
    expect(words).toContain("return if (left <= 0) PublishWindow.Passed else PublishWindow.Left(left, span(left, blockSecs))");
    const view = await Bun.file("src/vault-logic.ts").text();
    expect(view).toContain('if (publishBy == null || height <= 0) return { kind: "unknown" };');
    expect(view).toContain('return blocks <= 0 ? { kind: "passed" } : { kind: "left", blocks, span: blocksSpan(blocks, blockSecs) };');
  });
  test("the engine tells it from the chain's height, the network's block time and the clock", async () => {
    const engine = await Bun.file(`${ANDROID}/Engine.kt`).text();
    expect(engine).toContain("exitNotices(ui.exits, ui.recoveries, ui.chain.height, blockSeconds(ui.network), at)");
    expect(await Bun.file(`${ANDROID}/ui/MoneyHub.kt`).text()).toContain("height = ui.chain.height,");
  });
});

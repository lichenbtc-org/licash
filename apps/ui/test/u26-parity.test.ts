// U26 and U27: a browser that may delete the data (storage-risk.ts), and what
// a vault in a tab says (keep-open-logic.ts), and the Bitcoin row's trouble.

import { describe, expect, test } from "bun:test";
import { settingUpSays, unwatchedDetail, unwatchedSays } from "../src/keep-open-logic";
import { bitcoinTrouble } from "../src/settings";
import { SAFARI_DELETES, SAFARI_INSTALL, STORAGE_NOT_KEPT, isStorageNotKept, isWebKit, storageRiskOf } from "../src/storage-risk";
import { holdsAnything, storageSays } from "../src/storage-banner";
import type { Balance, Connection, ContractSafety } from "../src/types";

const SAFARI = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15";
const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_4 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Mobile/15E148 Safari/604.1";
const IPHONE_CHROME = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_4 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/123.0 Mobile/15E148 Safari/604.1";
const CHROME = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/123.0 Safari/537.36";
const FIREFOX = "Mozilla/5.0 (X11; Linux x86_64; rv:124.0) Gecko/20100101 Firefox/124.0";

const env = (userAgent: string, over: Partial<Parameters<typeof storageRiskOf>[0]> = {}) => ({ userAgent, navigatorStandalone: false, displayStandalone: false, persisted: false, ...over });

describe("whether the browser may delete the wallet's data", () => {
  test("a Safari tab, not installed and not promised, is the one that deletes after 7 days", () => {
    expect(storageRiskOf(env(SAFARI))).toEqual({ atRisk: true, safariTab: true, standalone: false });
    expect(storageRiskOf(env(IPHONE)).safariTab).toBe(true);
  });
  test("installed (Add to Dock, Add to Home Screen) it is not a tab", () => {
    expect(storageRiskOf(env(IPHONE, { navigatorStandalone: true })).safariTab).toBe(false);
    expect(storageRiskOf(env(SAFARI, { displayStandalone: true })).safariTab).toBe(false);
    expect(storageRiskOf(env(SAFARI, { displayStandalone: true })).standalone).toBe(true);
  });
  test("on an iPhone every browser is WebKit, and the rule is the same", () => {
    expect(isWebKit(IPHONE_CHROME)).toBe(true);
  });
  test("a browser's promise is the other way out: persisted is not at risk", () => {
    expect(storageRiskOf(env(SAFARI, { persisted: true })).atRisk).toBe(false);
    expect(storageRiskOf(env(CHROME, { persisted: true }))).toEqual({ atRisk: false, safariTab: false, standalone: false });
  });
  test("other browsers are at risk only in the plain sense of no promise, never Safari's", () => {
    for (const ua of [CHROME, FIREFOX]) {
      expect(isWebKit(ua)).toBe(false);
      expect(storageRiskOf(env(ua))).toEqual({ atRisk: true, safariTab: false, standalone: false });
    }
  });
});

describe("the core's refusal while storage is not kept", () => {
  test("is known by its kind, or by the marker said in its message", () => {
    expect(STORAGE_NOT_KEPT).toBe("storage_not_kept");
    expect(isStorageNotKept({ kind: "storage_not_kept", message: "x" })).toBe(true);
    expect(isStorageNotKept({ kind: "failed", message: "refused: storage_not_kept" })).toBe(true);
  });
  test("no other failure is taken for it", () => {
    expect(isStorageNotKept({ kind: "failed", message: "the hub did not answer" })).toBe(false);
    expect(isStorageNotKept(null)).toBe(false);
    expect(isStorageNotKept("storage")).toBe(false);
  });
});

describe("the notice", () => {
  const balance = (over: Partial<Balance>): Balance => ({ notes_msat: 0, notes_pending_msat: 0, onchain: 0, moving: 0, kept: 0, opening: 0, covered_msat: 0, reserved: 0, fees: 0, opening_coins: 0, ...over });
  test("only where something is held: notes, bitcoin onchain or a vault", () => {
    expect(holdsAnything(balance({}), [])).toBe(false);
    expect(holdsAnything(null, [])).toBe(false);
    expect(holdsAnything(balance({ notes_msat: 1 }), [])).toBe(true);
    expect(holdsAnything(balance({ onchain: 1 }), null)).toBe(true);
    expect(holdsAnything(balance({}), [{}] as never)).toBe(true);
  });
  test("says the 7 days, the install and the backup; with a vault, that its data is in it", () => {
    const plain = storageSays(false);
    expect(plain).toContain(SAFARI_DELETES);
    expect(plain).toContain(SAFARI_INSTALL);
    expect(plain).toContain("Dock (macOS)");
    expect(plain).toContain("Home Screen (iPhone)");
    expect(plain).toContain("backup");
    expect(storageSays(true)).toContain("has a contract");
    expect(storageSays(true)).toContain(SAFARI_DELETES);
    expect(storageSays(true)).toContain(SAFARI_INSTALL);
  });
});

describe("a contract in a tab", () => {
  const now = Math.floor(new Date(2026, 11, 6, 12, 0).getTime() / 1000);
  const plan = (over: Partial<ContractSafety> = {}): ContractSafety => ({ request_by: 1_100, assert_height: 1_200, response_window: 50, exit_margin: 100, timeout_slack: 10, challenge_window: 144, exit_blocks: 300, ...over });
  test("the sheet before opening one: keep the tab open while it is set up, then come back; no date, no block", () => {
    const says = unwatchedSays(true);
    expect(says.title).toBe("Needs this tab open");
    expect(says.text).toContain("Keep this tab open until the contract is ready");
    expect(says.text).toContain("A closed tab can't look after it.");
    expect(says.more).toContain("pauses the setup");
    expect(says.more).toContain("Settings, Advanced, Recovery safety");
    for (const words of [says.title, says.text, says.more!]) expect(words).not.toMatch(/block|notes|deadline|vault/);
  });
  test("the desktop's, without its tray: Licash, not a tab", () => {
    const says = unwatchedSays(false);
    expect(says.title).toBe("Needs Licash open");
    expect(says.text).toContain("Closed, Licash can't look after it.");
    expect(`${says.title} ${says.text} ${says.more}`).not.toContain("tab");
  });
  test("its own: the date and time to come back by, its block only in advanced mode", () => {
    const basic = unwatchedDetail(plan(), 1_000, 600, now, true, false);
    expect(basic.title).toMatch(/^Come back before \w{3} \d+(, \d{4})?, \d+:\d\d (AM|PM)$/);
    expect(basic.text).toContain("A closed tab can't look after this contract.");
    expect(basic.text).toContain("it ends on its own");
    expect(unwatchedDetail(plan(), 1_000, 600, now, true, true).title).toMatch(/\(block 1,100\)$/);
  });
  test("past its date, or with no plan or chain: said as it is", () => {
    expect(unwatchedDetail(plan(), 1_200, 600, now, true, false).title).toBe("Its date to come back by has passed");
    expect(unwatchedDetail(null, 1_000, 600, now, true, false).title).toBe("Come back now and then");
    expect(unwatchedDetail(plan({ request_by: null }), 1_000, 600, now, true, false).title).toBe("Come back now and then");
    expect(unwatchedDetail(plan(), 0, 600, now, true, false).title).toBe("Come back now and then");
    expect(unwatchedDetail(plan(), 0, 600, now, true, true).title).toBe("Come back before block 1,100");
  });
  test("while it is set up: what closing does", () => {
    expect(settingUpSays(true).title).toBe("Keep this tab open until it is ready");
    expect(settingUpSays(false).title).toBe("Keep Licash open until it is ready");
    expect(settingUpSays(true).text).toContain("pauses the setup");
  });
});

describe("the Bitcoin row's trouble", () => {
  const row = (state: Connection["state"], detail: string): Connection => ({ kind: "bitcoin", name: "Bitcoin", state, detail, ms: null, url: null });
  test("is the core's text, whole, when the row is not up", () => {
    expect(bitcoinTrouble({ connections: [row("down", "Contracts aren't watched: no chain source")] })).toBe("Contracts aren't watched: no chain source");
    expect(bitcoinTrouble({ connections: [row("trying", "Catching up")] })).toBe("Catching up");
  });
  test("none when up, or none said", () => {
    expect(bitcoinTrouble({ connections: [row("ok", "Up to date")] })).toBeNull();
    expect(bitcoinTrouble({ connections: [row("down", "  ")] })).toBeNull();
    expect(bitcoinTrouble({ connections: [] })).toBeNull();
  });
});

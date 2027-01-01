// U37: what Android has that the view had not (Funding.kt, Details.kt, Backup.kt, Money.kt, Settings.kt).

import { describe, expect, test } from "bun:test";
import { birthdayHint, birthdayOk } from "../src/backup-says";
import { behindBitcoin } from "../src/home-logic";
import { CHECKING, asRow, fundSays, fundTitle, onchainSenders, quietStep, stageSays } from "../src/vault-logic";
import { stepWords } from "../src/vaults";
import type { Connection, Scan } from "../src/types";

describe("the setup card says where the funding stands (Funding.kt setupWords)", () => {
  test("nothing sent yet asks for bitcoin", () => {
    expect(stepWords({ type: "fund" }).line).toBe("Send bitcoin to open it. It protects what you hold.");
    expect(stepWords({ type: "fund", coming: false }).line).toBe("Send bitcoin to open it. It protects what you hold.");
  });
  test("bitcoin on its way says so, under the same title and button", () => {
    expect(stepWords({ type: "fund", coming: true })).toEqual({ title: "Set up your contract", line: "Your bitcoin is on its way.", action: "Continue" });
  });
});

describe("the setup card checks for payments while the wallet is behind (Funding.kt setupWords)", () => {
  test("nothing seen yet, behind: no invitation to send again, the address still one tap away", () => {
    expect(stepWords({ type: "fund", behind: true })).toEqual({ title: "Checking for payments", line: "Already sent bitcoin? No need to send it again.", action: "Show address" });
  });
  test("caught up, or bitcoin seen: as before", () => {
    expect(stepWords({ type: "fund", behind: false }).line).toBe("Send bitcoin to open it. It protects what you hold.");
    expect(stepWords({ type: "fund", behind: true, coming: true })).toEqual({ title: "Set up your contract", line: "Your bitcoin is on its way.", action: "Continue" });
  });
  test("the step carries whether the wallet is behind", () => {
    const birthday = { due: false, block: null };
    expect(quietStep({ fund: true, behind: true, birthday })).toEqual({ type: "fund", coming: undefined, behind: true });
    expect(quietStep({ fund: false, behind: true, birthday })).toBeNull();
  });
  const scan = (next: number, height: number): Scan => ({ from: 1, next, height, tweaks: true, found: 0, found_value: 0 });
  const bitcoin = (state: Connection["state"]): Connection[] => [{ kind: "bitcoin", name: "Bitcoin", state, detail: "", ms: null, url: null }];
  test("behind as Android's Watch.kt behind: the chain source not up to date, or payments not looked for to the tip", () => {
    expect(behindBitcoin({ connections: bitcoin("ok"), scan: null })).toBe(true);
    expect(behindBitcoin({ connections: bitcoin("ok"), scan: scan(500, 900) })).toBe(true);
    expect(behindBitcoin({ connections: bitcoin("ok"), scan: scan(901, 900) })).toBe(false);
    expect(behindBitcoin({ connections: bitcoin("trying"), scan: scan(901, 900) })).toBe(true);
  });
  test("a wallet with no hub is behind while its scan is, as any", () => {
    expect(behindBitcoin({ connections: bitcoin("ok"), scan: { ...scan(500, 900), tweaks: false } })).toBe(true);
    expect(behindBitcoin({ connections: bitcoin("ok"), scan: { ...scan(901, 900), tweaks: false } })).toBe(false);
  });
});

describe("the first funding's page (Funding.kt stageSays, fundTitle, fundSays)", () => {
  test("a test network sends test bitcoin, with no exchange", () => {
    expect(stageSays("waiting", 0)).toBe("Send bitcoin to this address, from any wallet or exchange.");
    expect(stageSays("waiting", 0, true)).toBe("Send test bitcoin to this address.");
  });
  test("a block's time is the network's own", () => {
    expect(stageSays("seen", 50_000)).toBe("50,000 sat on its way. One block is enough, about 10 min.");
    expect(stageSays("seen", 50_000, true, 30)).toBe("50,000 sat on its way. One block is enough, about 30 sec.");
  });
  test("opening says the core's first estimate", () => {
    expect(stageSays("opening", 0)).toBe("This takes about 15 min. You can leave the app.");
    expect(stageSays("opening", 0)).not.toContain("few minutes");
  });
  test("behind with nothing seen, it checks for payments as Home's card does", () => {
    const titles = { waiting: "Waiting", seen: "Seen", in_block: "In a block", opening: "Opening contract", ready: "Ready" } as const;
    expect(fundTitle("waiting", true, titles)).toBe(CHECKING);
    expect(fundTitle("waiting", true, titles)).toBe(stepWords({ type: "fund", behind: true }).title);
    expect(fundSays("waiting", 0, true, false, 600)).toBe(stepWords({ type: "fund", behind: true }).line);
    expect(fundTitle("waiting", false, titles)).toBe("Fund your contract");
    expect(fundTitle("seen", true, titles)).toBe("Seen");
    expect(fundSays("seen", 1, true, false, 600)).toBe(stageSays("seen", 1));
  });
  test("the words are Android's", async () => {
    const kotlin = await Bun.file(`${ANDROID}/Funding.kt`).text();
    for (const words of ["Send test bitcoin to this address.", "Send bitcoin to this address, from any wallet or exchange.", "Fund your contract", "Checking for payments"]) {
      expect(kotlin).toContain(`"${words}"`);
    }
  });
});

describe("the onchain tab says who can pay it (Receive.kt senderWords)", () => {
  test("a test network asks for test bitcoin, as the funding guide does", () => {
    expect(onchainSenders(false)).toBe("Any Bitcoin wallet or exchange that sends onchain.");
    expect(onchainSenders(true)).toBe("Any wallet or faucet that sends test bitcoin onchain.");
    expect(onchainSenders(true)).toContain("test bitcoin");
  });
  test("the words are Android's", async () => {
    const kotlin = await Bun.file(`${ANDROID}/Receive.kt`).text();
    for (const test of [false, true]) {
      expect(kotlin).toContain(`"${onchainSenders(test)}"`);
    }
  });
});

describe("the backup reminder is one line (NextStep.kt asRow)", () => {
  test("only a backup is a row, the other steps are cards", () => {
    expect(asRow({ type: "backup" })).toBe(true);
    expect(asRow({ type: "confirm" })).toBe(false);
    expect(asRow({ type: "fund" })).toBe(false);
    expect(asRow({ type: "birthday", block: 1 })).toBe(false);
  });
  test("its words are Android's", async () => {
    expect(stepWords({ type: "backup" }).title).toBe("Back up your wallet");
    expect(stepWords({ type: "backup" }).action).toBe("Back up");
    const kotlin = await Bun.file(`${ANDROID}/NextStep.kt`).text();
    expect(kotlin).toContain('"Back up your wallet"');
    expect(kotlin).toContain('"Back up",');
  });
});

describe("the first catching up promises no notification (Notify.kt leaveSays)", () => {
  test("the view says it keeps catching up, and never that it notifies", async () => {
    const view = await viewSource("catching-up.tsx");
    expect(view).toContain("it keeps catching up.");
    expect(view).not.toMatch(/notification/i);
  });
});

describe("the wallet birthday asked of a restore (Backup.kt)", () => {
  test("a block number above 0, or nothing", () => {
    for (const ok of ["1", "899000", " 42 "]) expect(birthdayOk(ok)).toBe(true);
    for (const bad of ["0", "00", "-1", "1.5", "abc", "12x", ""]) expect(birthdayOk(bad)).toBe(false);
  });
  test("what is said under it", () => {
    expect(birthdayHint("desktop", false)).toBe("The block written with the words. Empty: looks through all of Bitcoin.");
    expect(birthdayHint("web", false)).toBe("The block written with the words. Empty: looks from now.");
    expect(birthdayHint("desktop", true)).toBe("A block number");
  });
});

// Words Android says that the view says in the same words: read from Android's own source, so that a change there shows here.
const ANDROID = "../mobile/android/app/src/main/kotlin/org/licash/wallet/ui";
const flat = (text: string) => text.replace(/\\"/g, '"').replace(/"\s*\+\s*"/g, "").replace(/\s+/g, " ");
/** The text of the constant `name` of an Android file: its string parts joined. */
async function androidWords(file: string, name: string): Promise<string> {
  const source = await Bun.file(`${ANDROID}/${file}`).text();
  const found = new RegExp(`val ${name} =\\s*((?:"(?:[^"\\\\\\n]|\\\\.)*"\\s*\\+?\\s*)+)`).exec(source);
  if (!found) throw new Error(`${name} is not in ${file}`);
  return (found[1]!.match(/"((?:[^"\\\n]|\\.)*)"/g) ?? []).map((s) => s.slice(1, -1)).join("");
}
const viewSource = async (...files: string[]) => flat((await Promise.all(files.map((f) => Bun.file(`src/${f}`).text()))).join("\n"));

describe("the meanings behind an (i) are Android's", () => {
  for (const [file, name, view] of [
    ["Money.kt", "ON_BITCOIN_MEANS", "money.tsx"],
    ["Words.kt", "SAFE_ONCHAIN_MEANS", "money.tsx"],
    ["Words.kt", "PROTECTED_MEANS", "money.tsx"],
    ["Words.kt", "NOT_PROTECTED_MEANS", "money.tsx"],
    ["Words.kt", "RAISED_MEANS", "fees.ts"],
    ["Cold.kt", "COLD_MEANS", "settings-apps.tsx"],
    ["Bridges.kt", "ADDRESS_AUTO", "settings-apps.tsx"],
    ["Bridges.kt", "ADDRESS_RECEIVING", "settings-apps.tsx"],
    ["Cold.kt", "COLD_PRIVACY_MEANS", "settings-apps.tsx"],
    ["Cold.kt", "ALL_BUT_KEPT", "settings-apps.tsx"],
    ["Protect.kt", "CLAIM_MEANS", "vaults.tsx"],
    ["Protect.kt", "OUTPUT_MEANS", "vault-logic.ts"],
    ["Choose.kt", "NO_RANGE", "choose-logic.ts"],
    ["Funding.kt", "USE_BALANCE_SAYS", "vaults.tsx"],
    ["Funding.kt", "ALREADY_SENT", "vault-logic.ts"],
    ["Money.kt", "OPENING_MEANS", "money.tsx"],
    ["Funding.kt", "SPLIT_INTEREST", "vault-logic.ts"],
    ["ContractFlow.kt", "FLOW_YOU", "contract-flow.tsx"],
    ["ContractFlow.kt", "FLOW_HUB", "contract-flow.tsx"],
    ["ContractFlow.kt", "FLOW_SPEND", "contract-flow.tsx"],
    ["ContractFlow.kt", "FLOW_RESERVE", "contract-flow.tsx"],
    ["ContractFlow.kt", "FLOW_FEE", "contract-flow.tsx"],
    ["ContractFlow.kt", "FLOW_NETWORK", "contract-flow.tsx"],
    ["ContractFlow.kt", "FLOW_ROOM", "contract-flow.tsx"],
    ["Backup.kt", "COPY_WARNING", "secret-copy.ts"],
    ["Backup.kt", "COPY_ADVICE", "secret-copy.ts"],
    ["Backup.kt", "WORDS_COPIED", "secret-copy.ts"],
    ["Backup.kt", "WRITE_DOWN", "backup-says.ts"],
    ["Backup.kt", "ONE_COPY", "backup-says.ts"],
    ["Backup.kt", "RESTORE_WORDS", "backup-says.ts"],
    ["Backup.kt", "NO_WORDS", "backup-says.ts"],
    ["Setup.kt", "BACKUP_FIRST", "backup-says.ts"],
    ["Setup.kt", "FOLDER_FIRST", "backup-says.ts"],
    ["Settings.kt", "DELETE_SAYS", "home-logic.ts"],
    ["Backup.kt", "HUB_BACKUPS_SAYS", "backup-says.ts"],
  ] as const) {
    test(`${name}`, async () => expect(await viewSource(view)).toContain(flat(await androidWords(file, name))));
  }
});

describe("the lines Android's Settings and technical details have", () => {
  test("How Licash works says it holds a guide to a vault", async () => {
    expect(await Bun.file(`${ANDROID}/Settings.kt`).text()).toContain('sub = "The tour, and a guide to a contract"');
    expect(await viewSource("settings.tsx")).toContain('"The tour, and a guide to a contract"');
  });
  test("every label of Android's technical facts of a line is the view's", async () => {
    const kotlin = await Bun.file(`${ANDROID}/Details.kt`).text();
    const labels = new Set([...kotlin.matchAll(/(?:Fact|lock)\("([^"$]+)"/g)].map((m) => m[1]!));
    const view = await viewSource("details.tsx");
    const missing = [...labels].filter((l) => !view.includes(`"${l}"`));
    // What Android shows beyond a line's own facts (an export, the explorer) is in the view in its own way.
    expect(missing).toEqual([]);
  });
});

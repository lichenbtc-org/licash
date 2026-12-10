// U37: what Android has that the view had not (Funding.kt, Details.kt, Backup.kt, Money.kt, Settings.kt).

import { describe, expect, test } from "bun:test";
import { birthdayHint, birthdayOk } from "../src/backup-says";
import { stepWords } from "../src/vaults";

describe("the setup card says where the funding stands (Funding.kt setupWords)", () => {
  test("nothing sent yet asks for bitcoin", () => {
    expect(stepWords({ type: "fund" }).line).toBe("Send bitcoin to open it. It protects what you hold.");
    expect(stepWords({ type: "fund", coming: false }).line).toBe("Send bitcoin to open it. It protects what you hold.");
  });
  test("bitcoin on its way says so, under the same title and button", () => {
    expect(stepWords({ type: "fund", coming: true })).toEqual({ title: "Set up your contract", line: "Your bitcoin is on its way.", action: "Continue" });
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
    ["Protect.kt", "CLAIM_MEANS", "vaults.tsx"],
    ["Protect.kt", "OUTPUT_MEANS", "vault-logic.ts"],
    ["Choose.kt", "PAY_WITH_NOTES", "vaults.tsx"],
    ["Funding.kt", "USE_BALANCE_SAYS", "vaults.tsx"],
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

// U25: the block explorer payments link to, chosen in Settings (Prefs.kt `explorer`,
// Engine.kt `explorerBase`).

import { describe, expect, test } from "bun:test";
import { explorerChoice, explorerProblem, writeExplorerChoice, type Store } from "../src/prefs";
import { explorerAddressLink, explorerBase, explorerLink } from "../src/send-logic";

const memory = (): Store => {
  const items: Record<string, string> = {};
  return { getItem: (k) => items[k] ?? null, setItem: (k, v) => void (items[k] = v) };
};

describe("the explorer chosen", () => {
  test("the network's own until chosen, with no storage too", () => {
    expect(explorerChoice(memory())).toBe("default");
    expect(explorerChoice(null)).toBe("default");
    expect(explorerBase("mutinynet")).toBe("https://mutinynet.com");
    expect(explorerBase("regtest")).toBeNull();
  });
  test("an address of one's own, without its trailing slash, for any network", () => {
    expect(explorerBase("mutinynet", "https://explorer.example.org/")).toBe("https://explorer.example.org");
    expect(explorerBase("regtest", " https://explorer.example.org ")).toBe("https://explorer.example.org");
    expect(explorerLink("regtest", "ab".repeat(32), )).toBeNull();
  });
  test("empty is no links at all", () => {
    expect(explorerBase("mutinynet", "")).toBeNull();
    expect(explorerBase("bitcoin", "  ")).toBeNull();
  });
  test("kept as written, trimmed", () => {
    const store = memory();
    writeExplorerChoice(store, "  https://explorer.example.org  ");
    expect(explorerChoice(store)).toBe("https://explorer.example.org");
    writeExplorerChoice(store, "");
    expect(explorerChoice(store)).toBe("");
  });
  test("only an address of http or https is taken, never one a link would run", () => {
    expect(explorerProblem("default")).toBeNull();
    expect(explorerProblem("")).toBeNull();
    expect(explorerProblem("https://explorer.example.org")).toBeNull();
    expect(explorerProblem("http://explorer.example.org/signet")).toBeNull();
    for (const bad of ["javascript:alert(1)", "data:text/html,x", "explorer.example.org", "ftp://x.org", "https://"]) expect(explorerProblem(bad)).not.toBeNull();
    expect(explorerBase("mutinynet", "javascript:alert(1)")).toBeNull();
  });
  test("the links are the address with /tx/ and /address/", () => {
    const base = "https://explorer.example.org";
    expect(`${explorerBase("regtest", base)}/tx/abc`).toBe("https://explorer.example.org/tx/abc");
    expect(explorerAddressLink("mutinynet", "tb1qx")).toBe("https://mutinynet.com/address/tb1qx");
  });
});

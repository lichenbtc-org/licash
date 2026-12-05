import { describe, expect, test } from "bun:test";
import { validPassword } from "../src/browser-controls";
import { providerURL } from "../src/settings";
import { setupPage } from "../src/setup";

describe("wallet setup", () => {
  test("requires eight matching characters for a new password", () => {
    expect(validPassword("", "")).toBe(false);
    expect(validPassword("abcdefg", "abcdefg")).toBe(false);
    expect(validPassword("abcdefgh", "abcdefgH")).toBe(false);
    expect(validPassword("abcdefgh", "abcdefgh")).toBe(true);
    expect(validPassword("𐐀𐐀𐐀𐐀", "𐐀𐐀𐐀𐐀")).toBe(false);
  });

  test("routes desktop and browser states to the relevant page", () => {
    expect(setupPage({ open: false })).toBe("welcome");
    expect(setupPage({ open: true })).toBe("home");
    expect(setupPage({ open: false, stored: "none" })).toBe("welcome");
    expect(setupPage({ open: false, stored: "locked" })).toBe("unlock");
    expect(setupPage({ open: false, stored: "partial" })).toBe("partial");
    expect(setupPage({ open: true, stored: "open" })).toBe("home");
  });
});

describe("provider URLs", () => {
  test("accepts HTTPS paths and HTTP onion addresses", () => {
    expect(providerURL(" https://SWAP.example/route ")).toBe("https://swap.example/route");
    expect(providerURL("http://swap.onion")).toBe("http://swap.onion/");
  });

  test("rejects ambiguous or unsafe URLs", () => {
    for (const input of [
      "", "/swap", "swap.example", "https:///swap.example", "http://swap.example",
      "javascript:alert(1)", "https://user:secret@swap.example", "https://swap. onion",
      "http://swap.onion.example", "https://swap.example?key=secret", "https://swap.example#key",
    ]) {
      expect(providerURL(input)).toBeNull();
    }
  });
});

import { describe, expect, test } from "bun:test";
import { ERASE_WORD, validPassword } from "../src/browser-controls";
import { typedWord } from "../src/parts";
import { setupPage } from "../src/setup";

describe("erasing the wallet", () => {
  test("asks for the word the core checks again", () => {
    expect(ERASE_WORD).toBe("erase");
  });

  test("takes the word as a phone's keyboard types it, and nothing else", () => {
    expect(typedWord("erase", ERASE_WORD)).toBe(true);
    expect(typedWord("Erase", ERASE_WORD)).toBe(true);
    expect(typedWord(" erase ", ERASE_WORD)).toBe(true);
    expect(typedWord("", ERASE_WORD)).toBe(false);
    expect(typedWord("eras", ERASE_WORD)).toBe(false);
    expect(typedWord("erase it", ERASE_WORD)).toBe(false);
  });
});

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

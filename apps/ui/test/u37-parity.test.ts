// U37: what Android has that the view had not (Funding.kt, Details.kt, Backup.kt, Money.kt, Settings.kt).

import { describe, expect, test } from "bun:test";
import { stepWords } from "../src/vaults";

describe("the setup card says where the funding stands (Funding.kt setupWords)", () => {
  test("nothing sent yet asks for bitcoin", () => {
    expect(stepWords({ type: "fund" }).line).toBe("Send bitcoin to open it. It protects what you hold.");
    expect(stepWords({ type: "fund", coming: false }).line).toBe("Send bitcoin to open it. It protects what you hold.");
  });
  test("bitcoin on its way says so, under the same title and button", () => {
    expect(stepWords({ type: "fund", coming: true })).toEqual({ title: "Set up your vault", line: "Your bitcoin is on its way.", action: "Continue" });
  });
});

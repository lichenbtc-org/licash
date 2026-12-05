import { describe, expect, test } from "bun:test";
import { fromBase64, readFile, toBase64 } from "../src/files";

describe("base64 files", () => {
  test("round trips every byte", () => {
    const bytes = Uint8Array.from({ length: 256 }, (_, i) => i);
    expect([...fromBase64(toBase64(bytes))]).toEqual([...bytes]);
  });

  test("round trips more than one chunk", () => {
    const bytes = Uint8Array.from({ length: 100_000 }, (_, i) => (i * 7) % 256);
    expect(fromBase64(toBase64(bytes))).toEqual(bytes);
  });

  test("agrees with the host's standard alphabet", () => {
    expect(toBase64(new TextEncoder().encode("licash"))).toBe("bGljYXNo");
    expect(toBase64(new Uint8Array())).toBe("");
  });

  test("reads a file whole as a staged one", async () => {
    const file = new File([new Uint8Array([0, 1, 2])], "a.blob");
    expect(await readFile(file)).toEqual({ name: "a.blob", base64: "AAEC" });
  });

  test("refuses a file bigger than the host takes, before sending", async () => {
    const file = new File([new Uint8Array(10)], "big.blob");
    await expect(readFile(file, 5)).rejects.toMatchObject({ message: expect.stringContaining("too big") });
  });
});

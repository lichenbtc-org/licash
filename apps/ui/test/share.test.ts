// The share sheet: files shared where the browser lets files be shared, text where it has a sheet,
// and the download as before where it has none.

import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { canShare, shareFile, shareText } from "../src/share";

type Nav = { share?: (data: ShareData) => Promise<void>; canShare?: (data: ShareData) => boolean };
const nav = navigator as unknown as Nav;
const kept = { share: nav.share, canShare: nav.canShare };
const downloads: string[] = [];
const doc = globalThis as unknown as { document?: unknown };
const keptDocument = doc.document;

beforeEach(() => {
  downloads.length = 0;
  nav.share = undefined;
  nav.canShare = undefined;
  doc.document = {
    createElement: () => {
      const link: { download?: string; hidden?: boolean; click(): void; remove(): void } = { click: () => void downloads.push(link.download ?? ""), remove() {} };
      return link;
    },
    body: { append() {} },
  };
});
afterEach(() => {
  nav.share = kept.share;
  nav.canShare = kept.canShare;
  doc.document = keptDocument;
});

const BASE64 = btoa("licashpay1qq");

describe("no share sheet (the desktop app's webview, most browsers on a computer)", () => {
  test("there is none to offer", () => {
    expect(canShare()).toBe(false);
  });
  test("text is not shared, and a file is saved as it was", async () => {
    expect(await shareText("licash1q")).toBe(false);
    expect(await shareFile("pay.txt", BASE64, "text/plain")).toBe("saved");
    expect(downloads).toEqual(["pay.txt"]);
  });
});

describe("a share sheet that takes files", () => {
  test("the file is what is shared, named and typed", async () => {
    const shared: ShareData[] = [];
    nav.share = async (data) => void shared.push(data);
    nav.canShare = () => true;
    expect(canShare()).toBe(true);
    expect(await shareFile("pay.txt", BASE64, "text/plain")).toBe("shared");
    expect(downloads).toEqual([]);
    const file = shared[0]!.files![0]!;
    expect(file.name).toBe("pay.txt");
    expect(file.type).toStartWith("text/plain");
    expect(await file.text()).toBe("licashpay1qq");
  });
  test("closing the sheet unshared is not a failure, and saves nothing", async () => {
    nav.share = async () => {
      throw Object.assign(new Error("closed"), { name: "AbortError" });
    };
    nav.canShare = () => true;
    expect(await shareFile("pay.txt", BASE64)).toBe("shared");
    expect(downloads).toEqual([]);
  });
  test("a sheet that fails otherwise falls back to the download", async () => {
    nav.share = async () => {
      throw new Error("not allowed");
    };
    nav.canShare = () => true;
    expect(await shareFile("pay.txt", BASE64)).toBe("saved");
    expect(downloads).toEqual(["pay.txt"]);
  });
});

describe("a share sheet that takes text only", () => {
  test("a file is saved, not shared, and text is shared", async () => {
    const shared: ShareData[] = [];
    nav.share = async (data) => void shared.push(data);
    nav.canShare = () => false;
    expect(await shareFile("pay.txt", BASE64)).toBe("saved");
    expect(await shareText("licash1q", "Payment")).toBe(true);
    expect(shared).toEqual([{ text: "licash1q", title: "Payment" }]);
  });
  test("a browser without canShare cannot be asked for files: saved", async () => {
    nav.share = async () => {};
    expect(await shareFile("pay.txt", BASE64)).toBe("saved");
  });
});

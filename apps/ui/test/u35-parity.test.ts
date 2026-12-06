// U35: a file or a shared text opened in the app (Handover.kt, MainActivity.kt).

import { beforeEach, describe, expect, test } from "bun:test";
import { ALREADY_RECEIVED, BACKUP_OPENED, MOST_READ, alreadyReceived, fileArrived, handed, headOf } from "../src/handed";
import { captureLaunchLink, sharedIn, takeLink, takeNotice } from "../src/payment-link";

const PAYMENT = JSON.stringify({ hub: "https://hub.example", signed: "00", notes: [], unlock: "00" });
const bytes = (s: string) => new TextEncoder().encode(s);
const tar = () => {
  const head = new Uint8Array(512);
  head.set(bytes("ustar"), 257);
  return head;
};

beforeEach(() => {
  takeLink();
  takeNotice();
});

describe("what a file holds decides, not its name", () => {
  test("a payment's parts are a payment", () => expect(handed(bytes(`  ${PAYMENT}\n`))).toEqual({ type: "payment", json: PAYMENT }));
  test("a tar archive is a backup, never restored by opening it", () => expect(handed(tar())).toEqual({ type: "backup" }));
  test("a backup larger than a payment is still known by its start", () => expect(handed(tar(), true)).toEqual({ type: "backup" }));
  test("JSON missing a part, text, or more than a payment is not ours", () => {
    expect(handed(bytes('{"hub":"x","signed":"y"}'))).toEqual({ type: "other" });
    expect(handed(bytes("hello"))).toEqual({ type: "other" });
    expect(handed(bytes(PAYMENT), true)).toEqual({ type: "other" });
    expect(handed(new Uint8Array(0))).toEqual({ type: "other" });
  });
  test("only the start of a file is read, and a byte more says it has more", async () => {
    const read = await headOf(new Blob([new Uint8Array(MOST_READ + 5)]));
    expect(read.head.length).toBe(MOST_READ);
    expect(read.more).toBe(true);
    expect((await headOf(new Blob([bytes("abc")]))).more).toBe(false);
  });
});

describe("a file arrived", () => {
  test("a payment waits to open Send, as a link does", () => {
    fileArrived(bytes(PAYMENT));
    expect(takeLink()).toBe(PAYMENT);
    expect(takeNotice()).toBeNull();
  });
  test("a backup says why it is not restored; anything else, that it holds no payment", () => {
    fileArrived(tar());
    expect(takeLink()).toBeNull();
    expect(takeNotice()).toEqual({ text: BACKUP_OPENED, failed: false });
    fileArrived(bytes("hello"));
    expect(takeNotice()).toEqual({ text: "Not a Licash file: it holds no payment.", failed: true });
  });
  test("Android's words", () => {
    expect(BACKUP_OPENED).toBe("That's a wallet backup: it is never restored by opening it. To restore it, choose Restore a wallet when setting up the app.");
    expect(ALREADY_RECEIVED).toBe("This payment is in your wallet already, as delivered before. Nothing more to do.");
  });
});

describe("a payment delivered before", () => {
  test("is told by the wallet's own words", () => {
    expect(alreadyReceived({ message: "the payment was received already" })).toBe(true);
    expect(alreadyReceived({ message: "the hub did not answer" })).toBe(false);
    expect(alreadyReceived({})).toBe(false);
  });
});

describe("a text shared to the page", () => {
  test("its text, else its address, as Android's SEND takes its text", () => {
    expect(sharedIn(`?text=${encodeURIComponent("lnbc1u1pabc")}&title=x`)).toBe("lnbc1u1pabc");
    expect(sharedIn(`?url=${encodeURIComponent("bitcoin:bcrt1qabc")}`)).toBe("bitcoin:bcrt1qabc");
    expect(sharedIn(`?text=&url=${encodeURIComponent("licash:licash1qabc")}`)).toBe("licash:licash1qabc");
  });
  test("none when empty, with control characters, or beyond what a payment is", () => {
    expect(sharedIn("")).toBeNull();
    expect(sharedIn("?text=%20%20")).toBeNull();
    expect(sharedIn("?text=a%00b")).toBeNull();
    expect(sharedIn(`?text=${"a".repeat(MOST_READ + 1)}`)).toBeNull();
  });
  test("opens Send and is taken out of the address, so a reload does not open it again", () => {
    const replaced: string[] = [];
    captureLaunchLink(
      { search: `?vaults=test&title=Pay&text=${encodeURIComponent("lnbc1u1pabc")}`, href: "https://w.example/?x", pathname: "/" },
      { state: null, replaceState: (_s: unknown, _t: string, url?: string | URL | null) => void replaced.push(String(url)) },
    );
    expect(replaced).toEqual(["/?vaults=test"]);
    expect(takeLink()).toBe("lnbc1u1pabc");
  });
  test("a link param that is not ours is not replaced by a text beside it", () => {
    captureLaunchLink({ search: `?link=javascript%3Aalert(1)&text=lnbc1`, href: "https://w.example/", pathname: "/" }, { state: null, replaceState: () => {} });
    expect(takeLink()).toBeNull();
  });
});

describe("the manifest", () => {
  test("takes shared text (a GET, as no service worker takes a POST) and opens .licash files", async () => {
    const manifest = JSON.parse(await Bun.file("manifest.webmanifest").text());
    expect(manifest.share_target).toEqual({ action: ".", method: "GET", params: { title: "title", text: "text", url: "url" } });
    const handler = manifest.file_handlers[0];
    expect(handler.action).toBe(".");
    expect(Object.values(handler.accept).flat()).toEqual([".licash", ".licash"]);
    expect(Object.keys(handler.accept)).toContain("application/vnd.licash.payment+json");
  });
});

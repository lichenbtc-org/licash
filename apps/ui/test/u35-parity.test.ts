// U35: a file opened in the app (Handover.kt, MainActivity.kt), and what the page's address may carry.

import { beforeEach, describe, expect, test } from "bun:test";
import { ALREADY_RECEIVED, BACKUP_OPENED, MOST_READ, alreadyReceived, fileArrived, handed, headOf, paymentText } from "../src/handed";
import { SHARE_CLOSED, captureLaunchLink, takeLink, takeNotice } from "../src/payment-link";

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

describe("a payment file opened in Send or Receive", () => {
  test("is its trimmed text, if no more than a payment can be", async () => {
    expect(await paymentText(new Blob([bytes(`  ${PAYMENT}\n`)]))).toBe(PAYMENT);
    expect(typeof (await paymentText(new Blob([new Uint8Array(MOST_READ).fill(97)])))).toBe("string");
  });
  test("is nothing if it has more than a payment can", async () => {
    expect(await paymentText(new Blob([new Uint8Array(MOST_READ + 1).fill(97)]))).toBeNull();
  });
  test("is read through paymentText, never whole", async () => {
    for (const name of ["send", "receive"]) {
      const source = await Bun.file(`src/${name}.tsx`).text();
      expect(source).toContain("paymentText(");
      expect(source).not.toContain(".text()");
    }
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

describe("what the page is opened with", () => {
  const launch = (search: string) => {
    const replaced: string[] = [];
    captureLaunchLink(
      { search, href: "https://w.example/?x", pathname: "/" },
      { state: null, replaceState: (_s: unknown, _t: string, url?: string | URL | null) => void replaced.push(String(url)) },
    );
    return replaced;
  };
  const note = "licash:licash1qbearernotecode";
  const q = encodeURIComponent;

  test("a text shared to the page is never opened, and is taken out of the address", () => {
    for (const search of [
      `?text=${q(note)}`,
      `?text=${q("lnbc1u1pabc")}&title=x`,
      `?url=${q("bitcoin:bcrt1qabc")}`,
      `?title=Pay&text=${q(note)}&url=${q("https://x.example")}`,
    ]) {
      expect(launch(search)).toEqual(["/"]);
      expect(takeLink()).toBeNull();
      expect(takeNotice()).toEqual({ text: SHARE_CLOSED, failed: false });
    }
  });
  test("unrelated parameters stay in the address", () => {
    expect(launch(`?vaults=test&title=Pay&text=${q(note)}`)).toEqual(["/?vaults=test"]);
    expect(takeLink()).toBeNull();
  });
  test("the line says nothing of what was shared", () => {
    launch(`?text=${q(note)}&url=${q("lnbc1u1pabc")}&title=secretword`);
    const said = takeNotice()!.text;
    for (const value of [note, "licash1qbearernotecode", "lnbc1u1pabc", "secretword"]) expect(said).not.toContain(value);
    expect(said).not.toContain("\n");
    expect(takeNotice()).toBeNull();
  });
  test("a link is opened and taken out of the address, as before", () => {
    expect(launch(`?vaults=test&link=${q("web+licash:licash1qabc")}`)).toEqual(["/?vaults=test"]);
    expect(takeLink()).toBe("licash:licash1qabc");
    expect(takeNotice()).toBeNull();
  });
  test("a link beside shared text is the one opened, and the text is not said", () => {
    expect(launch(`?link=${q("bitcoin:bcrt1qabc")}&text=${q(note)}`)).toEqual(["/"]);
    expect(takeLink()).toBe("bitcoin:bcrt1qabc");
    expect(takeNotice()).toBeNull();
  });
  test("a link param that is not ours is not replaced by a text beside it", () => {
    launch(`?link=javascript%3Aalert(1)&text=lnbc1`);
    expect(takeLink()).toBeNull();
  });
  test("an address with neither is left alone", () => {
    expect(launch("?vaults=test")).toEqual([]);
    expect(takeLink()).toBeNull();
    expect(takeNotice()).toBeNull();
  });
});

describe("the manifest", () => {
  test("has no share target and opens .licash files", async () => {
    const manifest = JSON.parse(await Bun.file("manifest.webmanifest").text());
    expect(manifest).not.toHaveProperty("share_target");
    const handler = manifest.file_handlers[0];
    expect(handler.action).toBe(".");
    expect(Object.values(handler.accept).flat()).toEqual([".licash", ".licash"]);
    expect(Object.keys(handler.accept)).toContain("application/vnd.licash.payment+json");
  });
});

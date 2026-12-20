// Payment links that open the wallet (payment-link.ts): Android's schemes, read as it reads them,
// the browser's handler named as a page may, and what waits for the wallet to be open.

import { beforeEach, describe, expect, test } from "bun:test";
import { sendIntent, sendSub } from "../src/send-logic";
import { HANDLED, LINK_SCHEMES, arrived, captureLaunchLink, handlerURL, linkInQuery, linkOf, linksAsked, onLink, registerHandlers, takeLink, writeLinksAsked } from "../src/payment-link";

const ADDRESS = "bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh";

describe("which links are ours", () => {
  test("Android's manifest: bitcoin, lightning, licash", () => {
    expect([...LINK_SCHEMES]).toEqual(["bitcoin", "lightning", "licash"]);
  });
  test("a link of one of them is the link, as it was", () => {
    expect(linkOf(`bitcoin:${ADDRESS}?amount=0.001&label=Coffee`)).toBe(`bitcoin:${ADDRESS}?amount=0.001&label=Coffee`);
    expect(linkOf("lightning:lnbc1u1pabc")).toBe("lightning:lnbc1u1pabc");
    expect(linkOf("licash:licash1qabc")).toBe("licash:licash1qabc");
    expect(linkOf("  BITCOIN:" + ADDRESS + "  ")).toBe(`bitcoin:${ADDRESS}`);
  });
  test("a compact receipt link keeps its text, as Send detects it", () => {
    expect(linkOf("licash:licashreceipt1qabc")).toBe("licash:licashreceipt1qabc");
    expect(linkOf("licash:tlicashproof1qabc")).toBe("licash:tlicashproof1qabc");
    expect(linkOf("web+licash:licashreceipt1qabc")).toBe("licash:licashreceipt1qabc");
    expect(linkOf("LICASH:LICASHPROOF1QABC")).toBe("licash:LICASHPROOF1QABC");
    expect(linkInQuery("?link=licash%3Alicashreceipt1qabc")).toBe("licash:licashreceipt1qabc");
  });
  test("what a browser's handler adds is taken off: the web+ of its name, the slashes after its scheme", () => {
    expect(linkOf("web+licash:licash1qabc")).toBe("licash:licash1qabc");
    expect(linkOf("web+lightning:lnbc1u1pabc")).toBe("lightning:lnbc1u1pabc");
    expect(linkOf(`bitcoin://${ADDRESS}`)).toBe(`bitcoin:${ADDRESS}`);
  });
  test("nothing else is one: other schemes, nothing after the scheme, controls, none", () => {
    for (const not of ["https://example.com/", "javascript:alert(1)", "data:text/html,x", "file:///etc/passwd", "bitcoin:", "licash:", "web+evil:abc", "mailto:a@b.c", "", "licash1qabc", ADDRESS]) {
      expect(linkOf(not)).toBeNull();
    }
    expect(linkOf("bitcoin:abc\u0000def")).toBeNull();
    expect(linkOf("bitcoin:abc\ndef")).toBeNull();
    expect(linkOf("bitcoin:" + "a".repeat(5000))).toBeNull();
    expect(linkOf(null)).toBeNull();
    expect(linkOf(undefined)).toBeNull();
  });
});

describe("the page the browser opens", () => {
  test("the link is in its address, as the handler's ?link=", () => {
    expect(linkInQuery(`?link=${encodeURIComponent(`bitcoin:${ADDRESS}?amount=1`)}`)).toBe(`bitcoin:${ADDRESS}?amount=1`);
    expect(linkInQuery("?link=web%2Blicash%3Alicash1qabc")).toBe("licash:licash1qabc");
    expect(linkInQuery("?link=https%3A%2F%2Fexample.com")).toBeNull();
    expect(linkInQuery("?vaults=test")).toBeNull();
    expect(linkInQuery("")).toBeNull();
  });
  test("the handler's address is the page's own, with the link where the browser puts it", () => {
    expect(handlerURL("https://wallet.example.org/")).toBe("https://wallet.example.org/?link=%s");
    expect(handlerURL("https://example.org/licash/index.html?vaults=test#home")).toBe("https://example.org/licash/index.html?link=%s");
  });
});

describe("registering in the browser", () => {
  test("bitcoin as it is, the others as web+ names, each with the page's own address", () => {
    expect(HANDLED.map((h) => h.name)).toEqual(["bitcoin", "web+lightning", "web+licash"]);
    const asked: string[][] = [];
    const nav = { registerProtocolHandler: (scheme: string, url: string | URL) => void asked.push([scheme, String(url)]) };
    expect(registerHandlers(nav, "https://wallet.example.org/")).toEqual(["bitcoin", "web+lightning", "web+licash"]);
    expect(asked.every(([, url]) => url === "https://wallet.example.org/?link=%s")).toBe(true);
  });
  test("a scheme the browser refuses is not a refusal of the rest", () => {
    const nav = {
      registerProtocolHandler: (scheme: string) => {
        if (scheme === "web+lightning") throw new DOMException("unsafe", "SecurityError");
      },
    };
    expect(registerHandlers(nav, "https://wallet.example.org/")).toEqual(["bitcoin", "web+licash"]);
  });
  test("asked is kept, not guessed", () => {
    const items: Record<string, string> = {};
    const store = { getItem: (k: string) => items[k] ?? null, setItem: (k: string, v: string) => void (items[k] = v) };
    expect(linksAsked(store)).toBe(false);
    writeLinksAsked(store);
    expect(linksAsked(store)).toBe(true);
    expect(linksAsked(null)).toBe(false);
  });
});

describe("a link that waits for the wallet", () => {
  beforeEach(() => void takeLink());
  test("is kept until taken, once, the newest only", () => {
    arrived("licash:licash1qold");
    arrived("bitcoin:" + ADDRESS);
    expect(takeLink()).toBe("bitcoin:" + ADDRESS);
    expect(takeLink()).toBeNull();
  });
  test("none arriving changes nothing, and listeners are told of one that does", () => {
    let told = 0;
    const stop = onLink(() => void told++);
    arrived(null);
    expect(told).toBe(0);
    arrived("licash:licash1qabc");
    expect(told).toBe(1);
    stop();
    arrived("licash:licash1qabc");
    expect(told).toBe(1);
  });
  test("the page's launch link is kept and taken out of its address, so a reload does not open it again", () => {
    const replaced: string[] = [];
    captureLaunchLink(
      { search: `?vaults=test&link=${encodeURIComponent("licash:licash1qabc")}`, href: "https://wallet.example.org/?vaults=test&link=x", pathname: "/" },
      { state: { licash: 0 }, replaceState: (_s: unknown, _t: string, url?: string | URL | null) => void replaced.push(String(url)) },
    );
    expect(replaced).toEqual(["/?vaults=test"]);
    expect(takeLink()).toBe("licash:licash1qabc");
  });
  test("a launch link that is not ours is taken out of the address and opens nothing", () => {
    const replaced: string[] = [];
    captureLaunchLink(
      { search: "?link=javascript%3Aalert(1)", href: "https://wallet.example.org/?link=x", pathname: "/" },
      { state: null, replaceState: (_s: unknown, _t: string, url?: string | URL | null) => void replaced.push(String(url)) },
    );
    expect(replaced).toEqual(["/"]);
    expect(takeLink()).toBeNull();
  });
  test("a plain address is left alone", () => {
    const replaced: string[] = [];
    captureLaunchLink({ search: "", href: "https://wallet.example.org/", pathname: "/" }, { state: null, replaceState: () => void replaced.push("x") });
    expect(replaced).toEqual([]);
  });
});

describe("a link opens Send, read as if pasted", () => {
  test("whatever it holds comes through the route whole, the characters of a link included", () => {
    for (const link of [`bitcoin:${ADDRESS}?amount=0.001&label=Coffee%20and%20cake`, "lightning:lnbc1u1pabc", "licash:licash1qabc", `bitcoin:${ADDRESS}?message=a+b&x=%26`]) {
      expect(sendIntent(sendSub({ link })).link).toBe(link);
    }
  });
});

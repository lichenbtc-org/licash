import { describe, expect, test } from "bun:test";
import { pagesPolicy, serverPolicy, withPolicy } from "../csp";
import { configURL } from "../src/config-url";
import { framed } from "../src/frame";

describe("GitHub Pages build", () => {
  test("the meta policy is the server's, without frame-ancestors", async () => {
    const server = await serverPolicy();
    const pages = await pagesPolicy();
    expect(server).toContain("require-trusted-types-for 'script'; trusted-types licash");
    expect(server).toContain("; frame-ancestors 'none'");
    expect(pages).not.toContain("frame-ancestors");
    expect(pages.replace("; base-uri 'none'; form-action 'none'", "; base-uri 'none'; form-action 'none'; frame-ancestors 'none'")).toBe(server);
  });

  test("the index takes the policy once, before any script", async () => {
    const html = withPolicy(await Bun.file("index.html").text(), await pagesPolicy());
    expect(html.match(/http-equiv="Content-Security-Policy"/g)).toHaveLength(1);
    expect(html.indexOf("Content-Security-Policy")).toBeLessThan(html.indexOf("<script"));
    expect(html).not.toMatch(/(?:src|href)="\//);
  });

  test("the config sits beside the worker, at the root or under a path", () => {
    expect(configURL("https://example.org/worker.js")).toBe("https://example.org/config.json");
    expect(configURL("https://example.org/licash/worker.js")).toBe("https://example.org/licash/config.json");
  });

  test("the worker asks for it through that, never by an absolute path", async () => {
    const worker = await Bun.file("src/worker.ts").text();
    expect(worker).toContain("configURL(import.meta.url)");
    expect(worker).not.toContain('"/config.json"');
  });

  test("a page in a frame, or one that cannot tell, is framed", () => {
    const top = {};
    expect(framed({ top, self: top })).toBe(false);
    expect(framed({ top: {}, self: top })).toBe(true);
    const hidden = { get top(): unknown { throw new DOMException("blocked", "SecurityError"); }, self: top };
    expect(framed(hidden)).toBe(true);
  });
});

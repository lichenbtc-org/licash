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

describe("installing the web page (Add to Dock, Add to Home Screen)", () => {
  test("a manifest with a name, standalone display and the icons Chrome and Safari take", async () => {
    const manifest = JSON.parse(await Bun.file("manifest.webmanifest").text());
    expect(manifest.name).toBe("Licash");
    expect(manifest.display).toBe("standalone");
    expect(manifest.start_url).toBe(".");
    const sizes = manifest.icons.map((i: { sizes: string }) => i.sizes);
    expect(sizes).toContain("192x192");
    expect(sizes).toContain("512x512");
    for (const icon of manifest.icons) expect(await Bun.file(icon.src).exists()).toBe(true);
  });
  test("the index links it, and the iOS icon, by relative paths, and says it is an app", async () => {
    const html = await Bun.file("index.html").text();
    expect(html).toContain('rel="manifest" href="manifest.webmanifest"');
    expect(html).toContain('rel="apple-touch-icon" href="apple-touch-icon.png"');
    expect(html).toContain('name="apple-mobile-web-app-capable"');
    expect(await Bun.file("apple-touch-icon.png").exists()).toBe(true);
  });
  test("the policy lets the page read its manifest, from itself only", async () => {
    expect(await pagesPolicy()).toContain("manifest-src 'self'");
  });
  test("a web page's tab says it is the web wallet, the desktop window keeps the index's title", async () => {
    const build = await Bun.file("build.ts").text();
    expect(await Bun.file("index.html").text()).toContain("<title>Licash</title>");
    expect(build).toContain('const webTitle = "<title>Licash web wallet</title>"');
    expect(build).toContain("const html = web ? index.replace(sharedTitle, webTitle) : index;");
  });
  test("the build copies them beside a web page, not into the desktop's", async () => {
    const build = await Bun.file("build.ts").text();
    expect(build).toContain('"manifest.webmanifest"');
    expect(build).toContain("if (web) for (const file of installFiles)");
  });
});

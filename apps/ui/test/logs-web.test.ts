// The log on the web: Advanced's "Show the log" and About's "Export logs" are on every platform
// (the web core serves `logs` and `export_logs`); only deleting the wallet and Tor's reset stay the desktop's.

import { describe, expect, test } from "bun:test";

describe("the log rows", () => {
  test("are not gated by the desktop", async () => {
    const settings = await Bun.file("src/settings.tsx").text();
    expect(settings).toContain("<DeviceRows />");
    expect(settings).toContain("<ShowLog />");
    expect(settings).not.toContain('core.kind === "desktop" ? <ShowLog />');
    expect(settings).not.toContain('core.kind === "desktop" ? <DeviceRows />');
  });
  test("the export saves the file the core answers, text, by its name", async () => {
    const device = await Bun.file("src/settings-device.tsx").text();
    expect(device).toContain('core.call<Staged>("export_logs")');
    expect(device).toContain('saveFile(file.name, file.base64, "text/plain")');
  });
  test("the web reads its storage from the browser, not the desktop host's call", async () => {
    const device = await Bun.file("src/settings-device.tsx").text();
    expect(device.indexOf('core.kind === "web"')).toBeGreaterThan(-1);
    expect(device.indexOf('core.kind === "web"')).toBeLessThan(device.indexOf('core.call<Storage>("storage")'));
  });
  test("what stays the desktop's is still gated", async () => {
    const settings = await Bun.file("src/settings.tsx").text();
    expect(settings).toContain('core.kind === "desktop" ? <DeleteWallet />');
    expect(settings).toContain('core.kind === "desktop" && props.state.tor ? <ResetTor />');
  });
});

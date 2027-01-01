import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";

// The web view serves a payment's details and Advanced mode: every call the
// Details page makes there is one the web core answers.
describe("the web wallet's payment details", () => {
  test("its caps open the Details page and Advanced mode, no desktop-only parts", async () => {
    const web = await Bun.file("src/web.tsx").text();
    expect(web).toMatch(/advanced: true, details: true/);
    expect(web).toMatch(/stats: true, contacts: true/);
  });

  test("the core answers the calls the Details page makes", async () => {
    const dispatch = await Bun.file("../web/core/src/worker.rs").text();
    for (const call of ["details", "notes_of", "handover", "history"]) expect(dispatch).toContain(`"${call}" false`);
  });

  test("the core answers the contacts' and Stats' calls, named as the desktop host's", async () => {
    const dispatch = await Bun.file("../web/core/src/worker.rs").text();
    const host = await Bun.file("../desktop/host/src/lib.rs").text();
    for (const call of ["contacts", "contacts_of", "contact_of", "stats", "balance_over", "balance_samples"]) {
      expect(dispatch).toContain(`"${call}" false`);
      expect(host).toContain(`"${call}" false`);
    }
    for (const call of ["save_contact", "remove_contact"]) {
      expect(dispatch).toContain(`"${call}" true`);
      expect(host).toContain(`"${call}" true`);
    }
  });

  test("identities are on with contacts, and the core answers their calls", async () => {
    const page = await Bun.file("src/identities.tsx").text();
    expect(page).toContain("hasIdentities = (core: Core): boolean => core.caps.contacts;");
    const dispatch = await Bun.file("../web/core/src/worker.rs").text();
    const host = await Bun.file("../desktop/host/src/lib.rs").text();
    for (const call of ["codes", "add_code", "extra_code", "ask_code_invoice_for", "follow_code_invoice"]) {
      expect(dispatch).toContain(`"${call}" `);
      expect(host).toContain(`"${call}" `);
    }
  });

  test("the core answers the calls of paying out to a Bitcoin address, named as the desktop host's", async () => {
    const dispatch = await Bun.file("../web/core/src/worker.rs").text();
    const host = await Bun.file("../desktop/host/src/lib.rs").text();
    for (const call of ["payout_quote", "payout_offers", "payout_range", "pay_out"]) {
      expect(dispatch).toContain(`"${call}" `);
      expect(host).toContain(`"${call}" `);
    }
  });

  test("Receive's more ways are a cap the web and desktop set, and the core answers their calls", async () => {
    expect(await Bun.file("src/web.tsx").text()).toContain("receiveWays: true");
    expect(await Bun.file("src/desktop.tsx").text()).toContain("receiveWays: true");
    const more = await Bun.file("src/receive-more.tsx").text();
    expect(more).toContain("core.caps.receiveWays");
    expect(more).not.toContain("core.kind");
    const dispatch = await Bun.file("../web/core/src/worker.rs").text();
    const host = await Bun.file("../desktop/host/src/lib.rs").text();
    for (const call of ["silent_address", "donation_address", "keep_donation_address", "buy_donation_address"]) {
      expect(dispatch).toContain(`"${call}" `);
      expect(host).toContain(`"${call}" `);
    }
    // A bridge's Lightning Address is offered where the core keeps bridge accounts: the cap says so.
    expect(dispatch).toContain('"bridge_account"');
    expect(more).toContain("core.caps.bridges");
  });

  test("encrypted backup files and the full state bundle are served by the web core", async () => {
    const web = await Bun.file("src/web.tsx").text();
    expect(web).toContain("backupFiles: true, stateBundle: true");
    expect(await Bun.file("src/desktop.tsx").text()).toContain("stateBundle: true");
    const dispatch = await Bun.file("../web/core/src/worker.rs").text();
    const host = await Bun.file("../desktop/host/src/lib.rs").text();
    for (const call of ["prepare_backup", "backup_published", "find_backup", "backup_file_most", "state_bundle_most", "export_state_bundle", "from_state_bundle", "from_backup"]) {
      expect(dispatch).toContain(`"${call}" `);
      expect(host).toContain(`"${call}"`);
    }
    // The view asks the web for the password it seals the seed under, before it reads a file.
    const page = await Bun.file("src/restore.tsx").text();
    expect(page).toContain("core.caps.stateBundle");
    expect(page).toContain("core.caps.lock ? { password }");
    expect(page).toContain("restore-file-password-first");
  });

  test("the web core answers moves, holdings and cold storage, named as the desktop host's, and the caps are on", async () => {
    const web = await Bun.file("src/web.tsx").text();
    expect(web).toContain("cold: true");
    expect(web).toContain("holdings: true");
    const dispatch = await Bun.file("../web/core/src/worker.rs").text();
    const host = await Bun.file("../desktop/host/src/lib.rs").text();
    for (const call of ["move_offers", "move_notes", "holdings", "visited", "notes", "cold", "set_cold", "clear_cold", "run_cold"]) {
      expect(dispatch).toContain(`"${call}" `);
      expect(host).toContain(`"${call}" `);
    }
  });

  test("the web core answers the bridge calls, named as the desktop host's, and the cap is on", async () => {
    expect(await Bun.file("src/web.tsx").text()).toContain("bridges: true");
    const dispatch = await Bun.file("../web/core/src/worker.rs").text();
    const host = await Bun.file("../desktop/host/src/lib.rs").text();
    const calls = ["bridges", "adopt_bridge", "add_bridge", "remove_bridge", "set_bridge_rules", "bridge_account", "connect_app", "revoke_app", "bridge_address", "bridge_zap_key", "top_up_bridge", "withdraw_bridge", "top_up_bridges", "export_bridge", "import_notes", "imported_notes", "discard_imported"];
    for (const call of calls) {
      expect(dispatch).toContain(`"${call}" `);
      expect(host).toContain(`"${call}" `);
    }
    // The recovery device's protected side is served; its vault side (recoveries) only with vaults.
    for (const call of ["pairing_code", "export_hub", "exported_hubs", "unfreeze_hub"]) expect(dispatch).toContain(`"${call}" `);
    expect(dispatch).not.toContain(`"recoveries" `);
  });

  test("the web core answers the dust calls, named and flagged as the desktop host's", async () => {
    const dispatch = await Bun.file("../web/core/src/worker.rs").text();
    const host = await Bun.file("../desktop/host/src/lib.rs").text();
    for (const [call, flag] of [["dust", "false"], ["donate_dust", "true"]]) {
      expect(host).toContain(`"${call}" ${flag} (`);
      expect(dispatch).toContain(`"${call}" ${flag} (`);
    }
    // A donation is asked only by the sheet that confirms it.
    const asking = readdirSync("src").filter((f) => /\.tsx?$/.test(f) && readFileSync(`src/${f}`, "utf8").includes('"donate_dust"'));
    expect(asking).toEqual(["dust.tsx"]);
  });

  test("the web core answers the calls only the desktop host served, each as the host says whether it changes the wallet", async () => {
    const dispatch = await Bun.file("../web/core/src/worker.rs").text();
    const host = await Bun.file("../desktop/host/src/lib.rs").text();
    const calls = [
      "bitcoin_address", "move_largest_to_licash", "move_coin_to_licash", "move_coin_fee", "pay_all_quote", "pay_offers", "choose_pay_offer",
      "relearn_hub", "hub_resting_ms", "hub_answers_ms",
      "fees_raised", "approve_fees", "words_due", "has_words", "words",
    ];
    for (const call of calls) {
      const flag = host.match(new RegExp(`"${call}" (true|false) \\(`))?.[1];
      expect(flag).toBeDefined();
      expect(dispatch).toContain(`"${call}" ${flag} (`);
    }
    // Asked outside the wallet's calls on the host, and the web core's `calls!` as the rest.
    for (const call of ["logs", "export_logs"]) {
      expect(host).toContain(`"${call}" =>`);
      expect(dispatch).toContain(`"${call}" false (`);
    }
  });

  // Every call the view makes is one the web serves (the core's dispatch, the vaults' list, or the page's own folder calls),
  // or a desktop-only call the view gates; a new view call the web does not serve fails here.
  test("every call the view makes is served by the web, or desktop-only and gated in the view", async () => {
    const src = async (file: string) => Bun.file(`src/${file}`).text();
    const names = (text: string, pattern: RegExp) => [...text.matchAll(pattern)].map((m) => m[1]!);
    const called = new Set<string>();
    for await (const file of new Bun.Glob("*.{ts,tsx}").scan("src")) {
      const text = await src(file);
      for (const pattern of [/\.call(?:<[^()]*>)?\(\s*"([a-z0-9_]+)"/g, /useAnswer(?:<[^()]*>)?\(\s*"([a-z0-9_]+)"/g, /\bcall: "([a-z0-9_]+)"/g]) {
        for (const name of names(text, pattern)) called.add(name);
      }
    }
    // The patterns find the calls: a refactor that hides them from it must not make this test vacuous.
    expect(called.size).toBeGreaterThan(100);

    const worker = await Bun.file("../web/core/src/worker.rs").text();
    const vaults = (await Bun.file("../web/core/src/vault/dispatch.rs").text()).split("const ALL")[1]!.split("];")[0]!;
    const folder = (await src("web.tsx")).split("const folderCalls")[1]!.split("};")[0]!;
    const served = new Set([...names(worker, /"([a-z0-9_]+)" (?:true|false) \(/g), ...names(vaults, /"([a-z0-9_]+)"/g), ...names(folder, /^\s+([a-z0-9_]+):/gm)]);

    // Desktop-only: each is made only where the view gates it by `core.kind` or a cap, as the `gate` text in the file says.
    const desktopOnly: { call: string; file: string; gate: string }[] = [
      { call: "delete_wallet", file: "settings-device.tsx", gate: 'settings.tsx|core.kind === "desktop" ? <DeleteWallet />' },
      { call: "reset_tor", file: "settings-device.tsx", gate: 'settings.tsx|core.kind === "desktop" && props.state.tor ? <ResetTor />' },
      // The web core keeps no sizes: About's Storage row there is the browser's own estimate, and the call is not made.
      { call: "storage", file: "settings-device.tsx", gate: 'settings-device.tsx|if (core.kind === "web") {' },
      // The folder to restore from is read by the host in the desktop app; a browser reads it in the page (folder-read.ts).
      { call: "read_backup_folder", file: "folder-read.ts", gate: 'folder-read.ts|if (core.kind === "desktop") {' },
      // Tor is off on the web (`caps.tor` false, so no Tor page), and its status is asked only while Tor is on.
      { call: "tor_status", file: "settings.tsx", gate: 'settings.tsx|if (!on) return setStatus(null)' },
    ];
    // Calls the web core has yet to answer: not gated, the view fails them as it does any refused call.
    // Remove an entry when the web serves it: this test fails while a pending call is served.
    const pending: string[] = [];

    for (const { call, file, gate } of desktopOnly) {
      expect(called.has(call), `${call} is no longer called: drop it from the list`).toBe(true);
      expect(served.has(call), `${call} is served by the web: drop it from the list`).toBe(false);
      expect(await src(file)).toContain(`"${call}"`);
      const [gateFile, text] = gate.split("|") as [string, string];
      expect(await src(gateFile), `${call} must be gated by ${text}`).toContain(text);
    }
    for (const call of pending) {
      expect(called.has(call)).toBe(true);
      expect(served.has(call), `${call} is served by the web now: drop it from pending`).toBe(false);
    }
    const allowed = new Set([...desktopOnly.map((d) => d.call), ...pending]);
    const unserved = [...called].filter((call) => !served.has(call) && !allowed.has(call)).sort();
    expect(unserved, "calls the view makes that the web core does not answer").toEqual([]);
  });

  test("the block server is named as Android names it, on the web and the desktop, and the core keeps it", async () => {
    const page = await Bun.file("src/settings.tsx").text();
    // The desktop app names it too (its host keeps `cdn` in its settings, `settings` answering it), not Android's page.
    expect(page).toContain('core.kind === "web" || core.kind === "desktop" ? <BlockServer />');
    expect(page).toContain('core.call("settings", { cdn: cdn.trim() })');
    expect(page).toContain("default, a URL, or empty for none");
    // The page hands the deploy's `cdn` on, as it does its `chain`.
    const worker = await Bun.file("src/worker.ts").text();
    expect(worker).toContain('cdn: typeof cdn === "string" ? cdn : null');
    // The core takes it in `configure` and `settings`, and keeps it as `cdn`.
    const core = await Bun.file("../web/core/src/worker.rs").text();
    expect(core).toContain("chain: Option<String>, cdn: Option<String>");
    expect(core).toContain('const CDN: &str = "cdn";');
    const host = await Bun.file("../desktop/host/src/lib.rs").text();
    expect(host).toContain('said["cdn"] = self.block_server().into();');
    expect(host).toContain("cdn: Option<String>,");
    // Android's own preference is the same word.
    expect(await Bun.file("../mobile/android/app/src/main/kotlin/org/licash/wallet/Prefs.kt").text()).toContain('getString("cdn", "default")');
  });

  test("Save contact is shown only where contacts are", async () => {
    const page = await Bun.file("src/details.tsx").text();
    expect(page).toContain("activity.from && core.caps.contacts ? <SaveContact");
  });
});

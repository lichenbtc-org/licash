import { describe, expect, test } from "bun:test";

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
    for (const call of ["payout_quote", "payout_offers", "payout_most", "pay_out"]) {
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
    const page = await Bun.file("src/settings-backup.tsx").text();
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
    const calls = ["bridges", "find_bridges", "add_bridge", "remove_bridge", "set_bridge_rules", "bridge_account", "connect_app", "revoke_app", "bridge_address", "top_up_bridge", "withdraw_bridge", "top_up_bridges", "export_bridge", "import_notes", "imported_notes", "discard_imported"];
    for (const call of calls) {
      expect(dispatch).toContain(`"${call}" `);
      expect(host).toContain(`"${call}" `);
    }
    // The recovery device's protected side is served; its vault side (recoveries) only with vaults.
    for (const call of ["pairing_code", "export_hub", "exported_hubs", "unfreeze_hub"]) expect(dispatch).toContain(`"${call}" `);
    expect(dispatch).not.toContain(`"recoveries" `);
  });

  test("the web core answers the calls only the desktop host served, each as the host says whether it changes the wallet", async () => {
    const dispatch = await Bun.file("../web/core/src/worker.rs").text();
    const host = await Bun.file("../desktop/host/src/lib.rs").text();
    const calls = [
      "bitcoin_address", "move_largest_to_licash", "pay_offers", "choose_pay_offer", "renew_limit",
      "optimize_notes", "optimization_quote", "relearn_hub", "hub_resting_ms", "hub_answers_ms",
      "fees_raised", "approve_fees", "words_due", "words",
    ];
    for (const call of calls) {
      const flag = host.match(new RegExp(`"${call}" (true|false) \\(`))?.[1];
      expect(flag).toBeDefined();
      expect(dispatch).toContain(`"${call}" ${flag} (`);
    }
    // Asked outside the wallet's calls on the host, and the web core's `calls!` as the rest.
    for (const call of ["set_renew_limit", "logs", "export_logs"]) {
      expect(host).toContain(`"${call}" =>`);
      expect(dispatch).toContain(`"${call}" false (`);
    }
  });

  test("Save contact is shown only where contacts are", async () => {
    const page = await Bun.file("src/details.tsx").text();
    expect(page).toContain("activity.from && core.caps.contacts ? <SaveContact");
  });
});

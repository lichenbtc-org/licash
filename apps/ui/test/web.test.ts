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

  test("encrypted backup files are served by the web core, the unencrypted state bundle is not", async () => {
    const web = await Bun.file("src/web.tsx").text();
    expect(web).toContain("backupFiles: true, stateBundle: false");
    expect(await Bun.file("src/desktop.tsx").text()).toContain("stateBundle: true");
    const dispatch = await Bun.file("../web/core/src/worker.rs").text();
    const host = await Bun.file("../desktop/host/src/lib.rs").text();
    for (const call of ["prepare_backup", "backup_published", "find_backup", "backup_file_most"]) {
      expect(dispatch).toContain(`"${call}" `);
      expect(host).toContain(`"${call}"`);
    }
    expect(host).toContain('"from_backup"');
    expect(dispatch).toContain('"from_backup" true');
    for (const call of ["export_state_bundle", "from_state_bundle"]) expect(dispatch).not.toContain(`"${call}"`);
    // The view hides the bundle where the cap is off, and asks the web for the password it seals the seed under.
    const page = await Bun.file("src/settings-backup.tsx").text();
    expect(page).toContain("core.caps.stateBundle");
    expect(page).toContain("core.caps.lock ? { password }");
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
    // The recovery device is the vault side's: not served on the web.
    for (const call of ["pairing_code", "exported_hubs", "recoveries"]) expect(dispatch).not.toContain(`"${call}"`);
  });

  test("Save contact is shown only where contacts are", async () => {
    const page = await Bun.file("src/details.tsx").text();
    expect(page).toContain("activity.from && core.caps.contacts ? <SaveContact");
  });
});

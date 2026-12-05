import { describe, expect, test } from "bun:test";

// The web view serves a payment's details and Advanced mode: every call the
// Details page makes there is one the web core answers.
describe("the web wallet's payment details", () => {
  test("its caps open the Details page and Advanced mode, no desktop-only parts", async () => {
    const web = await Bun.file("src/web.tsx").text();
    expect(web).toMatch(/advanced: true, details: true/);
    expect(web).toMatch(/contacts: false/);
  });

  test("the core answers the calls the Details page makes", async () => {
    const dispatch = await Bun.file("../web/core/src/worker.rs").text();
    for (const call of ["details", "notes_of", "handover", "history"]) expect(dispatch).toContain(`"${call}" false`);
  });

  test("Save contact is shown only where contacts are", async () => {
    const page = await Bun.file("src/details.tsx").text();
    expect(page).toContain("activity.from && core.caps.contacts ? <SaveContact");
  });
});

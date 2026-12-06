// Shot scenarios of the notes of a payment drawn (notes-flow-view.tsx, Flow.kt),
// on Details' advanced "Notes". Built on "details-advanced", read when asked (a getter).

import type { NoteLine, NotesOf } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const note = (amount_msat: number, i: number): NoteLine => ({ id: `n${i}-${amount_msat}`, hub: "https://hub.example", amount_msat, made_by: "x", made_by_itself: true, spent_by: null, linking: "linked", gone: false, added_at: 1_700_000_000 });
const paid = (to: NotesOf["paid"][number]["to"], notes_msat: number[]): NotesOf["paid"][number] => ({ to, hub: "https://hub.example", amount_msat: notes_msat.reduce((s, n) => s + n, 0), notes_msat });

const from = (notes: NotesOf): Scenario => ({
  get state() {
    return scenarios["details-advanced"]!.state;
  },
  get answers() {
    return { ...scenarios["details-advanced"]!.answers, notes_of: notes };
  },
  script: async (page) => {
    await scenarios["details-advanced"]!.script!(page);
    await page.locator("summary", { hasText: /^Notes$/ }).click();
    await page.getByTestId("notes-flow").waitFor();
    await page.getByTestId("notes-in-out").evaluate((e) => e.scrollIntoView({ block: "start" }));
    await page.waitForTimeout(150);
  },
});

export const scenariosNotes: Record<string, Scenario> = {
  // A payment: notes spent, a part to the payee, the hub's fee, the change kept.
  "notes-flow-payment": from({
    spent: [8192, 4096, 1024, 1024, 512].map((a, i) => note(a * 1000, i)),
    made: [],
    paid: [paid("payee", [8192_000, 2048_000]), paid("hub", [64_000, 8_000]), paid("kept", [4096_000, 512_000, 8_000])],
  }),
  // As received: no spent, the notes made the wallet's.
  "notes-flow-received": from({ spent: [], made: [4096, 1024, 1024, 128].map((a, i) => note(a * 1000, i)), paid: [] }),
  // A note optimization: many in, few kept.
  "notes-flow-many": from({
    spent: Array.from({ length: 14 }, (_, i) => note((1 << (i % 6)) * 1000, i)),
    made: [],
    paid: [paid("kept", [32_000, 16_000, 4_000])],
  }),
};

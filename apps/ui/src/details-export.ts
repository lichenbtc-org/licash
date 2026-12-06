// Exporting a line of the history as JSON, to share for debugging (Android's
// Details.kt `exportName`, `EXPORT_DETAILS_MEANS`, the core's `activity_json`).

import type { Activity, Details, NotesOf } from "./types";

/** What exporting a line of the history as JSON shares, said before it is. */
export const EXPORT_DETAILS_MEANS =
  "For debugging. It holds this payment's ids, amounts, hubs and notes, and its invoice, address and payer if any. Whoever gets it can tell it is yours, and its hub could tell which of your later payments spend these notes. Share it only with someone you trust.";

/** The file a line of the history is exported to: `licash-sent-1a2b3c4d.json`. */
export const exportName = (a: Pick<Activity, "kind" | "id">): string => `licash-${a.kind}-${a.id.replace(/[^\p{L}\p{N}]/gu, "").slice(0, 8)}.json`;

/** The line, its details and its notes as JSON, `null` where not known: as the core's `activity_json` writes it. */
export const activityJson = (activity: Activity, details: Details | null, notes: NotesOf | null): string => JSON.stringify({ activity, details, notes }, null, 2);

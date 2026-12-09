// The notes held, in advanced mode, as a picture: each note a small note, as
// wide as its amount on a logarithmic scale (a doubling is one fixed step
// wider), its amount beside it, and whether its hub knows that amount. Twin
// of NoteList.kt.

import { msatDigits, shortHost } from "./format";
import type { Notes } from "./types";

/** Px a note is wide with no steps, and each step (a doubling) adds (NoteList.kt `NOTE_BASE`, `NOTE_STEP`). */
const NOTE_BASE = 4;
const NOTE_STEP = 4;
/** Px of room for the picture: a note of 2^33 msat (4M sat) and a little over (NoteList.kt `NOTE_ROOM`). */
const NOTE_ROOM = 140;

/** A note's width in steps: the base 2 logarithm of its `amountMsat`, so a doubling is one more (NoteList.kt `noteSteps`). */
export const noteSteps = (amountMsat: number): number => (amountMsat <= 0 ? 0 : Math.log2(amountMsat));

/** The width of a note's picture, in px. */
export const noteWidth = (amountMsat: number): number => Math.min(NOTE_ROOM, NOTE_BASE + NOTE_STEP * noteSteps(amountMsat));

/** Of the notes held, one row each note, the smallest first; `hubs` names each row's hub too (Settings, where notes of every hub list). */
export function NoteList(props: { notes: Notes[]; hubs?: boolean }) {
  const sorted = [...props.notes].sort((a, b) => a.hub.localeCompare(b.hub) || a.amount_msat - b.amount_msat);
  return (
    <div class="note-list">
      {sorted.map((n, i) => (
        <div key={i} class="note-row" data-testid="note">
          <span class="note-room">
            <span class="note" style={{ width: `${noteWidth(n.amount_msat)}px` }} />
          </span>
          <span class="note-amount">{`${props.hubs ? `${shortHost(n.hub)} · ` : ""}${msatDigits(n.amount_msat)} sat`}</span>
          <span class="note-count">{n.known_to_hub ? "its hub knows it" : ""}</span>
        </div>
      ))}
    </div>
  );
}

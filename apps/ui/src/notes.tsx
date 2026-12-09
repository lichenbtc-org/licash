// The notes held, in advanced mode, as a picture: each denomination a small
// note, as wide as its size on a logarithmic scale (a doubling is one fixed
// step wider), its amount beside it, and how many there are. Twin of
// NoteList.kt.

import { digits, msatDigits, shortHost } from "./format";
import type { Notes } from "./types";

/** Px a note is wide with no steps, and each step (a doubling) adds (NoteList.kt `NOTE_BASE`, `NOTE_STEP`). */
const NOTE_BASE = 4;
const NOTE_STEP = 4;
/** Px of room for the picture: a note of 2^33 msat (4M sat) and a little over (NoteList.kt `NOTE_ROOM`). */
const NOTE_ROOM = 140;

/** A note's width in steps: the base 2 logarithm of its `denominationMsat`, so a doubling is one more (NoteList.kt `noteSteps`). */
export const noteSteps = (denominationMsat: number): number => (denominationMsat <= 0 ? 0 : Math.log2(denominationMsat));

/** The width of a note's picture, in px. */
export const noteWidth = (denominationMsat: number): number => Math.min(NOTE_ROOM, NOTE_BASE + NOTE_STEP * noteSteps(denominationMsat));

/** Of the notes held, one row each denomination, the smallest first; `hubs` names each row's hub too (Settings, where notes of every hub list). */
export function NoteList(props: { notes: Notes[]; hubs?: boolean }) {
  const sorted = [...props.notes].sort((a, b) => a.hub.localeCompare(b.hub) || a.denomination_msat - b.denomination_msat);
  return (
    <div class="note-list">
      {sorted.map((n) => (
        <div key={`${n.hub}${n.denomination_msat}`} class="note-row" data-testid="denomination">
          <span class="note-room">
            <span class="note" style={{ width: `${noteWidth(n.denomination_msat)}px` }} />
          </span>
          <span class="note-amount">{`${props.hubs ? `${shortHost(n.hub)} · ` : ""}${msatDigits(n.denomination_msat)} sat`}</span>
          <span class="note-count">{`${digits(n.count)} ×`}</span>
        </div>
      ))}
    </div>
  );
}

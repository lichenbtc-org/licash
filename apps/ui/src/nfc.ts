// Reading a bearer note from a phone held against this one, with Web NFC
// (Chrome on Android only): the other phone presents the note's text as the
// one URI record of an NDEF message. What is read is text, handed on as a QR
// code read is; nothing is written, and the reading stops with its signal.

/** Words for a reading that went wrong, as the scanner's own are. */
export const NFC_NOTHING = "Nothing to take there: hold the phones together again.";
export const NFC_UNREADABLE = "Couldn't read it: hold the phones together again.";
export const NFC_DENIED = "Allow NFC to tap phones, or scan instead.";
export const NFC_FAILED = "NFC is off or not available here: scan instead.";

/** What of an NDEF message is used: its records' type, bytes and text encoding. */
export type NdefMessage = { records: ReadonlyArray<{ recordType: string; data?: DataView; encoding?: string }> };

/** Whether this browser can read NFC tags at all (Chrome on Android, in a secure context). */
export const nfcPossible = (): boolean => typeof window !== "undefined" && typeof (window as any).NDEFReader === "function";

function decode(data: DataView | undefined, encoding = "utf-8"): string {
  if (!data) return "";
  const bytes = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  try {
    return new TextDecoder(encoding).decode(bytes);
  } catch {
    // An encoding this browser has no name for: read as the usual one.
    return new TextDecoder().decode(bytes);
  }
}

/** The text of a message: its first URL record's, else its first text record's, trimmed; null if none or empty. */
export function ndefText(message: NdefMessage): string | null {
  const url = message.records.find((r) => r.recordType === "url" || r.recordType === "absolute-url");
  const record = url ?? message.records.find((r) => r.recordType === "text");
  const text = record ? decode(record.data, url ? "utf-8" : record.encoding).trim() : "";
  return text || null;
}

/**
 * Listens for a tag until `signal` aborts (silently): `onText` is given the
 * text of each message read, `onProblem` what to tell of one that could not
 * be, or of NFC refused or missing. Must be started by a tap (a user gesture).
 */
export async function readNfc(signal: AbortSignal, onText: (text: string) => void, onProblem: (problem: string) => void): Promise<void> {
  try {
    const reader = new (window as any).NDEFReader();
    reader.onreading = (e: { message: NdefMessage }) => {
      if (signal.aborted) return;
      const text = ndefText(e.message);
      if (text) onText(text);
      else onProblem(NFC_NOTHING);
    };
    reader.onreadingerror = () => !signal.aborted && onProblem(NFC_UNREADABLE);
    await reader.scan({ signal });
  } catch (e) {
    const name = e instanceof DOMException || e instanceof Error ? e.name : "";
    if (name === "AbortError" || signal.aborted) return;
    onProblem(name === "NotAllowedError" ? NFC_DENIED : NFC_FAILED);
  }
}

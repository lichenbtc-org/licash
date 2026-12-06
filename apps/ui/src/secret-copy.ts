// What is secret, copied (Backup.kt `secret`, `clearLater`, `WORDS_COPIED`;
// Bridges.kt `URI_COPIED`): the words, an app's connection. Said when it is
// copied, why it should not stay on the clipboard; and cleared a minute after
// if it still holds it. A page may read the clipboard only with a permission
// the person gave (reading asks, and asking a minute later is no way to ask):
// where it is not given, nothing is cleared, and what is said stays true.

/** How long a secret copied stays on the clipboard. */
export const SECRET_KEPT_MS = 60_000;

/** Said once the words are copied. */
export const WORDS_COPIED = "The words are now on your clipboard, where other apps can read them. Paste them somewhere safe, then clear the clipboard by copying any other text.";

/** Said once an app's connection is copied: who else may read it, and for how long. */
export const URI_COPIED = "Copied for a minute: other apps can read the clipboard meanwhile, and whoever has it pays from this account. Paste it into the app now.";

/** The part of the browser a copy needs, so a test gives its own. */
export interface Board {
  writeText(text: string): Promise<void>;
  readText(): Promise<string>;
  /** Whether reading the clipboard is allowed already, without asking. */
  mayRead(): Promise<boolean>;
}

export function browserBoard(): Board {
  return {
    writeText: (text) => navigator.clipboard.writeText(text),
    readText: () => navigator.clipboard.readText(),
    mayRead: async () => {
      try {
        const status = await navigator.permissions.query({ name: "clipboard-read" as PermissionName });
        return status.state === "granted";
      } catch {
        return false;
      }
    },
  };
}

/** `text` on the clipboard; `after` ms later cleared if it still holds it and may be read (never asking): what was copied since is left alone. */
export async function copySecret(text: string, board: Board = browserBoard(), after = SECRET_KEPT_MS, later: (f: () => void, ms: number) => unknown = setTimeout): Promise<void> {
  await board.writeText(text);
  later(async () => {
    try {
      if (!(await board.mayRead())) return;
      if ((await board.readText()) === text) await board.writeText("");
    } catch {
      // Not readable now (the page is in the background): left, as Android's is.
    }
  }, after);
}

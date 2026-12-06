// The share sheet (`navigator.share`): phones, some browsers; the desktop app's webview has none.

import { fromBase64, saveFile } from "./bytes";

/** Whether this page has a share sheet at all (phones, some browsers; the desktop app's webview has none). */
export const canShare = (): boolean => typeof navigator !== "undefined" && typeof navigator.share === "function";

/**
 * Share `base64` as the file `name` through the share sheet, with the file
 * itself where the browser lets files be shared (`canShare`); else saved as a
 * download, as `saveFile` does. Closing the sheet unshared is not a failure.
 * Says which it did.
 */
export async function shareFile(name: string, base64: string, type = "application/octet-stream"): Promise<"shared" | "saved"> {
  const file = new File([fromBase64(base64) as BlobPart], name, { type });
  if (canShare() && typeof navigator.canShare === "function" && navigator.canShare({ files: [file] })) {
    try {
      await navigator.share({ files: [file], title: name });
      return "shared";
    } catch (e) {
      if ((e as { name?: string }).name === "AbortError") return "shared";
      // The sheet could not take it: saved instead.
    }
  }
  saveFile(name, base64, type);
  return "saved";
}

/** Share `text` through the share sheet; true if it opened (closed unshared too), false where there is none, or it failed. */
export async function shareText(text: string, title?: string): Promise<boolean> {
  if (!canShare()) return false;
  try {
    await navigator.share({ text, ...(title ? { title } : {}) });
    return true;
  } catch (e) {
    return (e as { name?: string }).name === "AbortError";
  }
}

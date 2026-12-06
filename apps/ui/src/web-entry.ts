import { framed } from "./frame";
import { fileArrived, headOf } from "./handed";
import { captureLaunchLink, noticed } from "./payment-link";

// The web page's script: the wallet, unless framed. The wallet's module
// is read only past the check, so nothing of it runs in a frame.
if (framed(window)) {
  const notice = document.createElement("main");
  notice.className = "page";
  notice.textContent = "Licash does not run inside another page. Open it in its own tab.";
  document.getElementById("app")?.replaceChildren(notice);
} else {
  // A link the browser opened this page with (its protocol handler): kept, and opened once the wallet is.
  captureLaunchLink(location, history);
  // A file the browser opened this page with (the manifest's `file_handlers`, an installed page): read, and what it holds decides.
  const queue = (window as unknown as { launchQueue?: { setConsumer(consumer: (params: { files: { getFile(): Promise<File> }[] }) => void): void } }).launchQueue;
  queue?.setConsumer(async (params) => {
    const handle = params.files[0];
    if (!handle) return;
    try {
      const { head, more } = await headOf(await handle.getFile());
      fileArrived(head, more);
    } catch {
      noticed("That file could not be read.", true);
    }
  });
  await import("./web");
}

import { framed } from "./frame";
import { captureLaunchLink } from "./payment-link";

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
  await import("./web");
}

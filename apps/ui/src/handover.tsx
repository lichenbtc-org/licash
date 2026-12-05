// A payment kept as a file or text to hand to the payee, after Android's
// sharePayment (Send.kt): saved as a file, and shared as text where the
// device has a share sheet (`navigator.share`: phones, some browsers; the
// desktop webview has none, and has the copy button beside it).

import { saveFile, toBase64 } from "./files";
import { Button } from "./parts";

/** Whether this page can open a share sheet for text. */
const canShare = () => typeof navigator !== "undefined" && typeof navigator.share === "function";

/** Save the payment `text` as a file, and share it as text if possible. */
export function HandoverActions(props: { id: string; text: string }) {
  const share = async () => {
    try {
      await navigator.share({ text: props.text });
    } catch {
      // Closed without sharing: not a failure.
    }
  };
  return (
    <div class="stack">
      <Button
        label="Save as a file"
        kind="quiet"
        onClick={() => saveFile(`licash-payment-${props.id.slice(0, 8)}.txt`, toBase64(new TextEncoder().encode(props.text)), "text/plain")}
        testid="handover-file"
      />
      {canShare() ? <Button label="Share as text" kind="quiet" onClick={share} testid="share-text" /> : null}
    </div>
  );
}

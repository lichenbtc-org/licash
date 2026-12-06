// A payment kept as a file or text to hand to the payee, after Android's
// sharePayment (Send.kt): saved as a file, and shared as text where the
// device has a share sheet (`navigator.share`: phones, some browsers; the
// desktop webview has none, and has the copy button beside it).

import { canShare, saveFile, shareFile, shareText, toBase64 } from "./files";
import { Button } from "./parts";

/** Save the payment `text` as a file, and share it as text if possible. */
export function HandoverActions(props: { id: string; text: string }) {
  const name = `licash-payment-${props.id.slice(0, 8)}.txt`;
  const bytes = () => toBase64(new TextEncoder().encode(props.text));
  return (
    <div class="stack">
      <Button
        label="Save as a file"
        kind="quiet"
        onClick={() => saveFile(name, bytes(), "text/plain")}
        testid="handover-file"
      />
      {canShare() ? <Button label="Share file" kind="quiet" onClick={() => void shareFile(name, bytes(), "text/plain")} testid="share-file" /> : null}
      {canShare() ? <Button label="Share as text" kind="quiet" onClick={() => void shareText(props.text)} testid="share-text" /> : null}
    </div>
  );
}

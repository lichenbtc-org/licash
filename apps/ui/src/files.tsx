// Files in and out of the view: a file is saved as a download of a Blob
// and opened with an `<input type="file">`, read whole as base64 (the way
// the host takes backup files and state bundles, as Staged).

import { useRef } from "preact/hooks";
import { Button } from "./parts";
import { toBase64 } from "./bytes";
import type { Staged } from "./types";

export { fromBase64, saveFile, toBase64 } from "./bytes";
export { canShare, shareFile, shareText } from "./share";

/** A file read whole, rejected if bigger than `most` bytes (the host's own limit, said before sending). */
export async function readFile(file: File, most?: number): Promise<Staged> {
  if (most !== undefined && file.size > most) throw { kind: "failed", message: `${file.name} is too big (at most ${most} bytes).` };
  return { name: file.name, base64: toBase64(new Uint8Array(await file.arrayBuffer())) };
}

/** A button opening the file chooser; `chosen` is given the files picked. */
export function PickFile(props: {
  label: string;
  chosen: (files: File[]) => void | Promise<void>;
  multiple?: boolean;
  kind?: "primary" | "quiet" | "text";
  testid?: string;
}) {
  const input = useRef<HTMLInputElement>(null);
  return (
    <>
      <input
        ref={input}
        type="file"
        hidden
        multiple={props.multiple}
        data-testid={props.testid ? `${props.testid}-input` : undefined}
        onChange={async (e) => {
          const files = [...(e.currentTarget.files ?? [])];
          e.currentTarget.value = "";
          if (files.length) await props.chosen(files);
        }}
      />
      <Button label={props.label} kind={props.kind ?? "quiet"} onClick={() => input.current?.click()} testid={props.testid} />
    </>
  );
}

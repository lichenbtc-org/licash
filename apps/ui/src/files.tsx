// Files in and out of the view: a file is saved as a download of a Blob
// and opened with an `<input type="file">`, read whole as base64 (the way
// the host takes backup files and state bundles, as Staged).

import { useRef } from "preact/hooks";
import { Button } from "./parts";
import type { Staged } from "./types";

export function toBase64(bytes: Uint8Array): string {
  let text = "";
  for (let i = 0; i < bytes.length; i += 0x8000) text += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(text);
}

export function fromBase64(base64: string): Uint8Array {
  const text = atob(base64);
  const bytes = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) bytes[i] = text.charCodeAt(i);
  return bytes;
}

/** Save `base64` as the file `name`: a download, as a click on a link would. */
export function saveFile(name: string, base64: string, type = "application/octet-stream"): void {
  const url = URL.createObjectURL(new Blob([fromBase64(base64) as BlobPart], { type }));
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  link.hidden = true;
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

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

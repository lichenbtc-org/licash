import { afterEach, describe, expect, test } from "bun:test";
import { NFC_DENIED, NFC_FAILED, NFC_NOTHING, NFC_UNREADABLE, ndefText, nfcPossible, readNfc, type NdefMessage } from "../src/nfc";

const NOTE = "licash:tlicashbearer1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx7wl9pslzf3u4ehjtmm7c3sh9fqm8v2q4";

const view = (bytes: Uint8Array) => new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
const utf8 = (text: string) => view(new TextEncoder().encode(text));
/** UTF-16 little endian, as a text record may carry it. */
const utf16 = (text: string) => {
  const bytes = new Uint8Array(text.length * 2);
  for (let i = 0; i < text.length; i++) new DataView(bytes.buffer).setUint16(i * 2, text.charCodeAt(i), true);
  return view(bytes);
};
const message = (...records: NdefMessage["records"]): NdefMessage => ({ records });

describe("the text of an NDEF message", () => {
  test("a url record's is read", () => {
    expect(ndefText(message({ recordType: "url", data: utf8(NOTE) }))).toBe(NOTE);
  });

  test("an absolute-url record's is read", () => {
    expect(ndefText(message({ recordType: "absolute-url", data: utf8(NOTE) }))).toBe(NOTE);
  });

  test("a text record's is read in its encoding", () => {
    expect(ndefText(message({ recordType: "text", data: utf8(`${NOTE}\n`), encoding: "utf-8" }))).toBe(NOTE);
    expect(ndefText(message({ recordType: "text", data: utf8("ñandú") }))).toBe("ñandú");
    expect(ndefText(message({ recordType: "text", data: utf16(NOTE), encoding: "utf-16le" }))).toBe(NOTE);
    expect(ndefText(message({ recordType: "text", data: utf16(NOTE), encoding: "utf-16" }))).toBe(NOTE);
  });

  test("a url record comes before a text one, whatever their order", () => {
    const text = { recordType: "text", data: utf8("hello") };
    expect(ndefText(message(text, { recordType: "url", data: utf8(NOTE) }))).toBe(NOTE);
  });

  test("records of other types are skipped", () => {
    const other = { recordType: "mime", data: utf8("nope") };
    expect(ndefText(message(other, { recordType: "url", data: utf8(NOTE) }))).toBe(NOTE);
    expect(ndefText(message(other, { recordType: "empty" }))).toBeNull();
  });

  test("no record, no data or only blanks is no text", () => {
    expect(ndefText(message())).toBeNull();
    expect(ndefText(message({ recordType: "url" }))).toBeNull();
    expect(ndefText(message({ recordType: "url", data: utf8("  \n") }))).toBeNull();
  });
});

type Fake = { onreading?: (e: { message: NdefMessage }) => void; onreadingerror?: () => void; signal?: AbortSignal };

/** An NDEFReader on the global scope whose `scan` runs `scan`, given the reader. */
function install(scan: (reader: Fake) => Promise<void>) {
  const readers: Fake[] = [];
  (globalThis as any).window = globalThis;
  (globalThis as any).NDEFReader = class {
    onreading?: Fake["onreading"];
    onreadingerror?: Fake["onreadingerror"];
    constructor() {
      readers.push(this);
    }
    scan(options: { signal: AbortSignal }) {
      (this as Fake).signal = options.signal;
      return scan(this as Fake);
    }
  };
  return readers;
}

const refuse = (name: string) => () => Promise.reject(new DOMException("no", name));

afterEach(() => {
  delete (globalThis as any).NDEFReader;
  delete (globalThis as any).window;
});

describe("reading NFC", () => {
  test("it is possible only with an NDEFReader", () => {
    expect(nfcPossible()).toBe(false);
    (globalThis as any).window = globalThis;
    expect(nfcPossible()).toBe(false);
    install(async () => {});
    expect(nfcPossible()).toBe(true);
  });

  test("a reading gives its text", async () => {
    const texts: string[] = [];
    const problems: string[] = [];
    const readers = install(async () => {});
    await readNfc(new AbortController().signal, (t) => texts.push(t), (p) => problems.push(p));
    readers[0]!.onreading!({ message: message({ recordType: "url", data: utf8(NOTE) }) });
    expect(texts).toEqual([NOTE]);
    expect(problems).toEqual([]);
  });

  test("a message without text, and one unreadable, are problems", async () => {
    const problems: string[] = [];
    const readers = install(async () => {});
    await readNfc(new AbortController().signal, () => problems.push("text"), (p) => problems.push(p));
    readers[0]!.onreading!({ message: message({ recordType: "mime", data: utf8("x") }) });
    readers[0]!.onreadingerror!();
    expect(problems).toEqual([NFC_NOTHING, NFC_UNREADABLE]);
  });

  test("nothing is said of a reading after the signal aborted", async () => {
    const said: string[] = [];
    const stop = new AbortController();
    const readers = install(async () => {});
    await readNfc(stop.signal, (t) => said.push(t), (p) => said.push(p));
    stop.abort();
    readers[0]!.onreading!({ message: message({ recordType: "url", data: utf8(NOTE) }) });
    readers[0]!.onreadingerror!();
    expect(said).toEqual([]);
  });

  test("a refused permission and an unsupported one are told apart", async () => {
    for (const [name, said] of [
      ["NotAllowedError", NFC_DENIED],
      ["NotSupportedError", NFC_FAILED],
      ["NotReadableError", NFC_FAILED],
      ["SecurityError", NFC_FAILED],
    ] as const) {
      install(refuse(name));
      const problems: string[] = [];
      await readNfc(new AbortController().signal, () => {}, (p) => problems.push(p));
      expect(problems).toEqual([said]);
    }
  });

  test("a scan that cannot be made at all is NFC not available", async () => {
    (globalThis as any).window = globalThis;
    (globalThis as any).NDEFReader = class {
      constructor() {
        throw new TypeError("no");
      }
    };
    const problems: string[] = [];
    await readNfc(new AbortController().signal, () => {}, (p) => problems.push(p));
    expect(problems).toEqual([NFC_FAILED]);
  });

  test("an abort is silent", async () => {
    const stop = new AbortController();
    install(() => {
      stop.abort();
      return Promise.reject(new DOMException("aborted", "AbortError"));
    });
    const problems: string[] = [];
    await readNfc(stop.signal, () => problems.push("text"), (p) => problems.push(p));
    expect(problems).toEqual([]);
  });

  test("the scan is given the signal", async () => {
    const stop = new AbortController();
    const readers = install(async () => {});
    await readNfc(stop.signal, () => {}, () => {});
    expect(readers[0]!.signal).toBe(stop.signal);
  });
});

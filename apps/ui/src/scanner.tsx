// Reading a QR code, as Android's Scanner does: from the camera, in a square
// with rounded corners, "Zoom" and "Light" under it, in the words Android
// has; and, as Android has no files to open, from an image too: chosen,
// pasted or dropped; and, where bearer notes are read, from a phone held
// against this one (`nfc.ts`). What is read goes to `onText`, as pasted text
// goes. The camera starts only when asked for, and stops with the sheet, the
// page hidden or the code read; no frame is kept or recorded.

import { useEffect, useRef, useState } from "preact/hooks";
import { useCore } from "./app";
import { readFrame } from "./bearer-logic";
import { nfcPossible, readNfc } from "./nfc";
import { Button, Say, Sheet } from "./parts";
import { NO_QR, readImage, readQr } from "./qr-decode";

/** Android's words for a camera not allowed, and one that does not start. */
export const CAMERA_DENIED = "Allow the camera to scan QR codes, or paste instead.";
export const CAMERA_FAILED = "The camera is not available: paste instead.";

/** Whether this page can ask for a camera at all (not in an insecure context, nor in a browser without one). */
export const cameraPossible = (): boolean => typeof navigator !== "undefined" && typeof navigator.mediaDevices?.getUserMedia === "function";

/** The first image among the files of a paste or a drop, if any. */
export function imageOf(data: DataTransfer | null): File | null {
  return [...(data?.files ?? [])].find((f) => f.type.startsWith("image/")) ?? null;
}

/**
 * What to spread on a field to take an image pasted into it or dropped on
 * it: `take` is given the image, or null for a drop of something else (text
 * pasted is left to the field). `dropping` is true while one is held over.
 */
export function useImageTarget(take: (image: File | null) => void) {
  const [dropping, setDropping] = useState(false);
  const files = (e: DragEvent) => !!e.dataTransfer && [...e.dataTransfer.types].includes("Files");
  return {
    dropping,
    target: {
      onPaste: (e: ClipboardEvent) => {
        const image = imageOf(e.clipboardData);
        if (!image) return;
        e.preventDefault();
        take(image);
      },
      onDragOver: (e: DragEvent) => {
        if (!files(e)) return;
        e.preventDefault();
        setDropping(true);
      },
      onDragLeave: () => setDropping(false),
      onDrop: (e: DragEvent) => {
        if (!files(e)) return;
        e.preventDefault();
        setDropping(false);
        take(imageOf(e.dataTransfer));
      },
    },
  };
}

/** A button opening the chooser of an image. */
function PickImage(props: { chosen: (image: File) => void }) {
  const input = useRef<HTMLInputElement>(null);
  return (
    <>
      <input
        ref={input}
        type="file"
        accept="image/*"
        hidden
        data-testid="scan-image-input"
        onChange={(e) => {
          const [image] = [...(e.currentTarget.files ?? [])];
          e.currentTarget.value = "";
          if (image) props.chosen(image);
        }}
      />
      <Button label="Choose an image" kind="quiet" onClick={() => input.current?.click()} testid="scan-image" />
    </>
  );
}

type Camera = "idle" | "on" | "denied" | "failed";

/**
 * The sheet to scan in: the camera, if this page can have one and it is not
 * refused, once asked for; an image always. `close` is called once `onText`
 * has been given what was read. With `continuous`, the camera goes on
 * reading the frames of an animated bearer note (`bearer_scan`) until its
 * text is whole; any other code is read once, as without it.
 */
export function ScanSheet(props: { close: () => void; onText: (text: string) => void; what?: string; continuous?: boolean }) {
  const core = useCore();
  const [camera, setCamera] = useState<Camera>("idle");
  const [problem, setProblem] = useState<string | null>(null);
  // How far an animated code is read.
  const [reading, setReading] = useState<string | null>(null);
  // Phones held together, for a bearer note: only where notes are read.
  const [tapping, setTapping] = useState(false);
  const possible = cameraPossible();
  const tappable = !!props.continuous && nfcPossible();
  const given = useRef(false);

  /** What was read, once: the sheet closed, the text on its way. */
  const found = (text: string) => {
    if (given.current) return;
    given.current = true;
    props.close();
    props.onText(text);
  };
  const latest = useRef(found);
  latest.current = found;

  // The reading of the other phone lasts until a text, a problem, or the sheet closing.
  useEffect(() => {
    if (!tapping) return;
    const stop = new AbortController();
    void readNfc(
      stop.signal,
      (text) => {
        stop.abort();
        setTapping(false);
        latest.current(text);
      },
      (why) => {
        stop.abort();
        setTapping(false);
        setProblem(why);
      },
    );
    return () => stop.abort();
  }, [tapping]);

  /** What the camera read; true once it is done with the camera. */
  const fromCamera = async (text: string): Promise<boolean> => {
    if (!props.continuous) {
      found(text);
      return true;
    }
    const verdict = await readFrame((method, args) => core.call(method, args), text);
    if (verdict.keep) {
      setProblem(null);
      setReading(verdict.said);
      return false;
    }
    if ("text" in verdict) {
      found(verdict.text);
      return true;
    }
    setReading(null);
    setProblem(verdict.problem);
    setCamera("idle");
    return true;
  };

  // The frames read so far are forgotten once the sheet closes.
  useEffect(() => {
    if (!props.continuous) return;
    return () => void core.call("bearer_scan_reset").catch(() => {});
  }, []);

  const fromImage = async (image: File) => {
    setProblem(null);
    const text = await readImage(image);
    if (text) found(text);
    else setProblem(NO_QR);
  };

  // A refusal remembered by the browser is known before asking again.
  useEffect(() => {
    let gone = false;
    try {
      navigator.permissions?.query({ name: "camera" as PermissionName }).then(
        (status) => !gone && status.state === "denied" && setCamera("denied"),
        () => {},
      );
    } catch {
      // No such permission to ask about: asked when the camera is.
    }
    return () => {
      gone = true;
    };
  }, []);

  // An image pasted while the sheet is open, wherever the focus is.
  useEffect(() => {
    const paste = (e: ClipboardEvent) => {
      const image = imageOf(e.clipboardData);
      if (!image) return;
      e.preventDefault();
      void fromImage(image);
    };
    document.addEventListener("paste", paste);
    return () => document.removeEventListener("paste", paste);
  }, []);

  return (
    <Sheet title={props.what ?? "Scan"} close={props.close}>
      {camera === "on" ? (
        <Viewfinder onText={fromCamera} failed={(why) => setCamera(why)} stopped={() => setCamera("idle")} />
      ) : camera === "denied" || camera === "failed" ? (
        <div class="scan-view" data-testid="scan-view">
          <p class="scan-note" data-testid="scan-note">{camera === "denied" ? CAMERA_DENIED : CAMERA_FAILED}</p>
        </div>
      ) : null}
      {reading && camera === "on" ? (
        <p class="quiet center" role="status" data-testid="scan-reading">
          {reading}
        </p>
      ) : null}
      {camera === "idle" && possible ? <Button label="Use the camera" onClick={() => setCamera("on")} testid="scan-camera" /> : null}
      {tappable && !tapping ? (
        <Button
          label="Tap phones"
          kind="quiet"
          onClick={() => {
            setProblem(null);
            setTapping(true);
          }}
          testid="scan-nfc"
        />
      ) : null}
      {tapping ? (
        <p class="quiet center" role="status" data-testid="scan-nfc-on">
          Hold your phone against theirs
        </p>
      ) : null}
      <PickImage chosen={(image) => void fromImage(image)} />
      <Say text="Or paste an image of a QR code, or drop one on the field." />
      {problem ? (
        <p class="hint error center" role="alert" data-testid="scan-problem">
          {problem}
        </p>
      ) : null}
    </Sheet>
  );
}

type Capabilities = { zoom?: { min: number; max: number; step?: number }; torch?: boolean };

/**
 * The camera at work, from asking for it to letting it go: a frame looked at
 * a few times a second until a code is read, and not kept. `failed` says why
 * it could not start, `stopped` that the page was hidden.
 */
function Viewfinder(props: { onText: (text: string) => Promise<boolean>; failed: (why: "denied" | "failed") => void; stopped: () => void }) {
  const video = useRef<HTMLVideoElement>(null);
  const track = useRef<MediaStreamTrack | null>(null);
  const [caps, setCaps] = useState<Capabilities>({});
  const [zoom, setZoom] = useState(0);
  const [light, setLight] = useState(false);
  const callbacks = useRef(props);
  callbacks.current = props;

  useEffect(() => {
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let stream: MediaStream | null = null;
    // The text last read: a frame held in view is not read again.
    let last: string | null = null;
    const stop = () => {
      stopped = true;
      clearTimeout(timer);
      stream?.getTracks().forEach((t) => t.stop());
      if (video.current) video.current.srcObject = null;
      track.current = null;
    };
    const away = () => {
      if (stopped) return;
      stop();
      callbacks.current.stopped();
    };
    const hidden = () => document.hidden && away();
    document.addEventListener("visibilitychange", hidden);
    window.addEventListener("pagehide", away);
    (async () => {
      try {
        // 1280 by 720: dense codes need more than a default 640 by 480.
        stream = await navigator.mediaDevices.getUserMedia({
          audio: false,
          video: { facingMode: { ideal: "environment" }, width: { ideal: 1280 }, height: { ideal: 720 } },
        });
      } catch (e) {
        const name = e instanceof DOMException ? e.name : "";
        if (!stopped) callbacks.current.failed(name === "NotAllowedError" || name === "SecurityError" ? "denied" : "failed");
        return;
      }
      if (stopped) return stop();
      const element = video.current!;
      element.srcObject = stream;
      const first = stream.getVideoTracks()[0] ?? null;
      track.current = first;
      setCaps((first?.getCapabilities?.() ?? {}) as Capabilities);
      await element.play().catch(() => {});
      const look = async () => {
        if (stopped) return;
        if (element.readyState >= 2 && element.videoWidth) {
          const text = await readQr(element, false).catch(() => null);
          if (text && text !== last && !stopped) {
            last = text;
            if (await callbacks.current.onText(text)) return stop();
          }
        }
        if (!stopped) timer = setTimeout(look, 120);
      };
      void look();
    })();
    return () => {
      document.removeEventListener("visibilitychange", hidden);
      window.removeEventListener("pagehide", away);
      stop();
    };
  }, []);

  // Constraints the camera may refuse: the control then stays where it was.
  const apply = (constraint: Record<string, unknown>) =>
    track.current?.applyConstraints({ advanced: [constraint] } as MediaTrackConstraints).catch(() => {});

  return (
    <div class="scan-view" data-testid="scan-view">
      <video ref={video} class="scan-video" muted playsInline autoplay aria-label="Camera" data-testid="scan-video" />
      {caps.zoom || caps.torch ? (
        <div class="scan-controls">
          {caps.zoom ? (
            <>
              <span class="scan-label">Zoom</span>
              <input
                type="range"
                min={caps.zoom.min}
                max={caps.zoom.max}
                step={caps.zoom.step ?? 0.1}
                value={zoom || caps.zoom.min}
                aria-label="Zoom"
                data-testid="scan-zoom"
                onInput={(e) => {
                  const value = Number(e.currentTarget.value);
                  setZoom(value);
                  void apply({ zoom: value });
                }}
              />
            </>
          ) : (
            <span class="scan-spacer" />
          )}
          {caps.torch ? (
            <button
              class={light ? "scan-light on" : "scan-light"}
              aria-pressed={light}
              data-testid="scan-light"
              onClick={() => {
                setLight(!light);
                void apply({ torch: !light });
              }}
            >
              Light
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

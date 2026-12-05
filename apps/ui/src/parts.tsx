// The shared parts every screen is made of (apps/DESIGN.md, "One look"):
// a top bar, groups of lines, one primary button, a failure said in a
// title and a line, a wait that says how long it has lasted.

import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import qrcode from "qrcode-generator";
import type { Failure } from "./types";

export function TopBar(props: { title: string; back?: () => void; children?: ComponentChildren }) {
  return (
    <header class="top">
      {props.back ? (
        <button class="back" aria-label="Back" onClick={props.back} data-testid="back">
          ‹
        </button>
      ) : (
        <span />
      )}
      <h1>{props.title}</h1>
      <span>{props.children}</span>
    </header>
  );
}

export function Group(props: { title?: string; children: ComponentChildren }) {
  return (
    <section class="group">
      {props.title ? <h2>{props.title}</h2> : null}
      {props.children}
    </section>
  );
}

/** A fact: its label, its value, a quieter part after it (a fee's share). */
export function Line(props: { label: string; value: ComponentChildren; quiet?: string; testid?: string }) {
  return (
    <div class="line" data-testid={props.testid}>
      <span class="label">{props.label}</span>
      <span class="value">
        {props.value}
        {props.quiet ? <span class="quiet"> · {props.quiet}</span> : null}
      </span>
    </div>
  );
}

/**
 * A button that is its own wait: busy, it says so and cannot be pressed
 * again. `kind` is primary (one a screen), quiet, or danger.
 */
export function Button(props: {
  label: string;
  onClick: () => void | Promise<void>;
  kind?: "primary" | "quiet" | "danger";
  disabled?: boolean;
  testid?: string;
}) {
  const [busy, setBusy] = useState(false);
  const press = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await props.onClick();
    } finally {
      setBusy(false);
    }
  };
  return (
    <button
      class={`button ${props.kind ?? "primary"}`}
      disabled={props.disabled || busy}
      aria-busy={busy}
      onClick={press}
      data-testid={props.testid}
    >
      {busy ? <span class="spinner" aria-hidden="true" /> : null}
      {props.label}
      {busy ? <Waited /> : null}
    </button>
  );
}

/** The seconds a wait has lasted, once past a few. */
export function Waited() {
  const [seconds, setSeconds] = useState(0);
  useEffect(() => {
    const started = Date.now();
    const timer = setInterval(() => setSeconds(Math.floor((Date.now() - started) / 1000)), 1000);
    return () => clearInterval(timer);
  }, []);
  return seconds >= 3 ? <span class="waited"> {seconds} s</span> : null;
}

/** What failed (a title), why (a line), and what to do, if anything. */
export function Problem(props: { title: string; failure: Failure | string; children?: ComponentChildren }) {
  const why = typeof props.failure === "string" ? props.failure : props.failure.message;
  return (
    <div class="problem" role="alert" data-testid="problem">
      <strong>{props.title}</strong>
      <p>{why}</p>
      {props.children}
    </div>
  );
}

/** An outcome: a mark, a title (said by screen readers), a line, its buttons. */
export function Outcome(props: {
  mark: "done" | "waiting" | "failed";
  title: string;
  line?: string;
  children?: ComponentChildren;
}) {
  const glyph = { done: "✓", waiting: "…", failed: "!" }[props.mark];
  return (
    <div class={`outcome ${props.mark}`} data-testid="outcome">
      <div class="disc" aria-hidden="true">
        {glyph}
      </div>
      <h2 aria-live="polite">{props.title}</h2>
      {props.line ? <p>{props.line}</p> : null}
      <div class="buttons">{props.children}</div>
    </div>
  );
}

/** A QR code of `text`, drawn as SVG: no markup made of strings. */
export function Qr(props: { text: string }) {
  const code = qrcode(0, "M");
  code.addData(props.text);
  code.make();
  const count = code.getModuleCount();
  let path = "";
  for (let row = 0; row < count; row++) {
    for (let col = 0; col < count; col++) {
      if (code.isDark(row, col)) path += `M${col + 2} ${row + 2}h1v1h-1z`;
    }
  }
  const size = count + 4;
  return (
    <svg class="qr" viewBox={`0 0 ${size} ${size}`} role="img" aria-label="QR code" shape-rendering="crispEdges">
      <rect width={size} height={size} fill="#fff" />
      <path d={path} fill="#000" />
    </svg>
  );
}

/** Text to copy, and a button copying it. */
export function Copy(props: { text: string; testid?: string }) {
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    await navigator.clipboard.writeText(props.text);
    setCopied(true);
    setTimeout(() => setCopied(false), 1500);
  };
  return (
    <div class="copy">
      <code data-testid={props.testid}>{props.text}</code>
      <button class="button quiet small" onClick={copy}>
        {copied ? "Copied" : "Copy"}
      </button>
    </div>
  );
}

/** A note that this wallet is for test coins only, never hidden. */
export function TestOnly(props: { network: string | null }) {
  return (
    <p class="test-only" data-testid="test-only">
      Test coins only{props.network ? ` (${props.network})` : ""}: worth nothing.
    </p>
  );
}

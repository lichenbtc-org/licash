// The shared parts every screen is made of, after the Android app's
// (apps/mobile/.../ui/Parts.kt) and apps/DESIGN.md, "One look": a top bar,
// groups of entries and lines, one primary button, a failure said in a
// title and a line, a wait that says how long it has lasted. Styled in
// style.css by class; long text ellipsizes or wraps there, never overflows.

import type { ComponentChildren, JSX } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import qrcode from "qrcode-generator";
import { Cheer } from "./cheer";
import { amountText, compared, host, middle, msatDigits, shortHost, splitFraction } from "./format";
import { called } from "./prefs";
import { Icon, type IconName } from "./icons";
import { feelConfirm, feelReject, feelToggle } from "./feel";
import { hubTrouble, isLicashCode, shortCode } from "./send-logic";
import { ticking } from "./vault-logic";
import { waitLines } from "./waited-logic";
import { copySecret } from "./secret-copy";
import { canShare, shareText } from "./share";
import type { Failure } from "./types";

export function Wordmark() {
  return <span class="wordmark">licash</span>;
}

/** The network, unless Bitcoin's own: a pill of its name. */
export function NetworkChip(props: { network: string | null }) {
  if (!props.network || props.network === "bitcoin") return null;
  return (
    <span class="chip" data-testid="network">
      {props.network}
    </span>
  );
}

/** A screen's way back and title (one line, ellipsized); `children` is what else it offers. */
export function TopBar(props: { title: string; back?: () => void; children?: ComponentChildren }) {
  return (
    <header class="top">
      {props.back ? (
        <button class="icon-button" aria-label="Back" onClick={props.back} data-testid="back">
          <Icon name="back" />
        </button>
      ) : null}
      <h1 class={props.back ? "" : "lone"}>{props.title}</h1>
      {props.children}
    </header>
  );
}

/** A titled card of rows; untitled on a page whose title says it. */
export function Group(props: { title?: string; children: ComponentChildren }) {
  return (
    <section class="group">
      {props.title ? <h2>{props.title}</h2> : null}
      <div class="card">{props.children}</div>
    </section>
  );
}

/** What a row is about, a glyph on a tile of its color. */
export function Tile(props: { icon: IconName; tone?: "primary" | "secondary" | "error" }) {
  return (
    <span class={`tile ${props.tone ?? "primary"}`}>
      <Icon name={props.icon} size={18} />
    </span>
  );
}

/** A value in a slot: the decimals of an amount alone smaller and quieter, as one text (Fraction.kt `withFraction`); anything else as it is. */
export function Value(props: { value: ComponentChildren }) {
  const split = typeof props.value === "string" ? splitFraction(props.value) : null;
  if (!split) return <>{props.value}</>;
  return (
    <>
      {split[0]}
      <span class="fraction">{split[1]}</span>
      {split[2]}
    </>
  );
}

/**
 * A row of a list: its title (one line), a line under it, its value at the
 * end; with `onClick` it opens something, and says so with a chevron.
 */
export function Entry(props: {
  title: ComponentChildren;
  sub?: string;
  value?: ComponentChildren;
  icon?: IconName;
  tone?: "primary" | "secondary" | "error";
  danger?: boolean;
  /** The whole of what the title shortens. */
  tooltip?: string;
  /** Its line under the title said whole, over as many lines as it takes (what is trouble is not to be cut). */
  wrap?: boolean;
  onClick?: () => void;
  testid?: string;
  valueTestid?: string;
  subTestid?: string;
}) {
  const body = (
    <>
      {props.icon ? <Tile icon={props.icon} tone={props.tone} /> : null}
      <span class="entry-text">
        <span class={props.danger ? "entry-title danger" : "entry-title"}>{props.title}</span>
        {props.sub ? <span class={props.wrap ? "entry-sub wrap" : "entry-sub"} data-testid={props.subTestid}>{props.sub}</span> : null}
      </span>
      {props.value != null ? (
        <span class="entry-value" data-testid={props.valueTestid}>
          <Value value={props.value} />
        </span>
      ) : null}
      {props.onClick ? <Icon name="chevron" size={20} class="chevron" /> : null}
    </>
  );
  return props.onClick ? (
    <button class="entry" title={props.tooltip} onClick={props.onClick} data-testid={props.testid}>
      {body}
    </button>
  ) : (
    <div class="entry" title={props.tooltip} data-testid={props.testid}>
      {body}
    </div>
  );
}

/** A fact: its label, its value at the end, a quieter part after it (a fee's share). */
export function Line(props: { label: ComponentChildren; value: ComponentChildren; quiet?: string; testid?: string }) {
  return (
    <div class="line" data-testid={props.testid}>
      <span class="label">{props.label}</span>
      <span class="value">
        <Value value={props.value} />
        {props.quiet ? <span class="quiet-part"> · {props.quiet}</span> : null}
      </span>
    </div>
  );
}

/** A hub (by the name it announced when added, else its short address) or provider by its short name, the whole host in a tooltip. */
export function Host(props: { url: string; hub?: boolean }) {
  return (
    <span class="host" title={host(props.url)}>
      {props.hub ? called(props.url) : shortHost(props.url)}
    </span>
  );
}

/** Something on or off, as a row with a switch (a real checkbox with the role of one). */
export function Toggle(props: {
  title: string;
  on: boolean;
  set: (on: boolean) => void;
  sub?: string;
  icon?: IconName;
  means?: string;
  disabled?: boolean;
  testid?: string;
}) {
  return (
    <div class="entry toggle">
      {props.icon ? <Tile icon={props.icon} /> : null}
      <label class="entry-text">
        {/* The switch first, so the label is its: the (i) beside the title is a button, and would be taken for it. */}
        <input
          type="checkbox"
          role="switch"
          class="switch"
          checked={props.on}
          disabled={props.disabled}
          onChange={(e) => {
            feelToggle(e.currentTarget.checked);
            props.set(e.currentTarget.checked);
          }}
          data-testid={props.testid}
        />
        <span class="entry-title">
          {props.title}
          {props.means ? <Info title={props.title} text={props.means} /> : null}
        </span>
        {props.sub ? <span class="entry-sub wrap">{props.sub}</span> : null}
      </label>
    </div>
  );
}

/**
 * The one thing to do on a screen (`primary`), another beside it (`quiet`,
 * tonal), or what destroys (`danger`). A button that is its own wait: busy,
 * it says so and cannot be pressed again.
 */
export function Button(props: {
  label: string;
  onClick: () => void | Promise<void>;
  kind?: "primary" | "quiet" | "danger" | "text";
  disabled?: boolean;
  small?: boolean;
  /** Drawn faint, as what is grayed but still taps. */
  grayed?: boolean;
  /** Waiting on something else before it can be pressed: a spinner, and shut. */
  loading?: boolean;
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
      class={`button ${props.kind ?? "primary"}${props.small ? " small" : ""}${props.grayed ? " grayed" : ""}`}
      disabled={props.disabled || props.loading || busy}
      aria-busy={busy || props.loading}
      onClick={press}
      data-testid={props.testid}
    >
      {busy || props.loading ? <span class="spinner" aria-hidden="true" /> : null}
      <span class="button-label">{props.label}</span>
      {busy ? <Waited /> : null}
    </button>
  );
}

/** The buttons of a screen: pinned to the bottom of a phone (Android's Receive), or following the content as Android's do on `follow`; under the content on a desktop. */
export function Actions(props: { children: ComponentChildren; row?: boolean; inline?: boolean; follow?: boolean }) {
  return <div class={`actions${props.row ? " row" : ""}${props.inline ? " inline" : ""}${props.follow ? " follow" : ""}`}>{props.children}</div>;
}

/**
 * What is waited on, in one place (Waited.kt): inline, the seconds it has
 * lasted, once past a few. Given a `stage` (only one the code knows) or
 * `leave` (the work goes on without this screen), an area of its own: a
 * spinner, the stage, the seconds ticking and that the screen may be left.
 */
export function Waited(props: { stage?: string | null; leave?: boolean }) {
  const [seconds, setSeconds] = useState(0);
  useEffect(() => {
    const started = Date.now();
    const timer = setInterval(() => setSeconds(Math.floor((Date.now() - started) / 1000)), 1000);
    return () => clearInterval(timer);
  }, []);
  if (props.stage || props.leave) {
    return (
      <div class="waiting" role="status" data-testid="waiting">
        <span class="spinner" aria-hidden="true" />
        <div class="waiting-text">
          {waitLines(props.stage, ticking(seconds), !!props.leave).map((line) => (
            <span key={line} data-testid={line === ticking(seconds) ? "elapsed" : undefined}>
              {line}
            </span>
          ))}
        </div>
      </div>
    );
  }
  return seconds >= 3 ? <span class="waited"> {seconds} s</span> : null;
}

/** A state in a glyph and a word or two; with `onClick` it opens more, and says so with a chevron (Parts.kt `Pill`). */
export function Pill(props: { icon: IconName; text: string; tone?: "ok" | "warn"; testid?: string; onClick?: () => void }) {
  const body = (
    <>
      <Icon name={props.icon} size={18} />
      <span class="pill-text">{props.text}</span>
      {props.onClick ? <Icon name="chevron" size={20} class="chevron" /> : null}
    </>
  );
  return props.onClick ? (
    <button class="pill going" onClick={props.onClick} data-testid={props.testid}>
      {body}
    </button>
  ) : (
    <span class={`pill ${props.tone ?? ""}`} data-testid={props.testid}>
      {body}
    </span>
  );
}

/**
 * One of a few, side by side, the one chosen standing out: radio inputs
 * (so a keyboard, a screen reader and a test all drive it as a group).
 */
export function Segmented<T extends string>(props: {
  name: string;
  options: { value: T; label: string; testid?: string }[];
  chosen: T;
  choose: (value: T) => void;
  label?: string;
}) {
  return (
    <div class="segmented" role="radiogroup" aria-label={props.label ?? props.name}>
      {props.options.map((o) => (
        <label key={o.value} class={o.value === props.chosen ? "segment on" : "segment"}>
          <input
            type="radio"
            name={props.name}
            checked={o.value === props.chosen}
            onChange={() => props.choose(o.value)}
            // Chosen again, as Android's selectable is: a radio already checked fires no change.
            onClick={() => o.value === props.chosen && props.choose(o.value)}
            data-testid={o.testid}
          />
          <span>{o.label}</span>
        </label>
      ))}
    </div>
  );
}

/** What a word means, in a sheet, behind an (i). */
export function Info(props: { title: string; text: string }) {
  const [shown, setShown] = useState(false);
  return (
    <>
      <button class="icon-button small" aria-label={`About ${props.title}`} onClick={() => setShown(true)}>
        <Icon name="info" size={20} />
      </button>
      {shown ? (
        <Sheet title={props.title} close={() => setShown(false)}>
          <Say text={props.text} />
        </Sheet>
      ) : null}
    </>
  );
}

/** A paragraph of a sheet. */
export function Say(props: { text: string }) {
  return <p class="say">{props.text}</p>;
}

/**
 * What Tab can land on in `node`, in order: shown, not disabled, not a file
 * input hidden behind its button, and of a group of radios only the one
 * Tab stops at (the checked one, else the first). A sheet's Tab wraps from the
 * last of these to the first: one that cannot take focus there would trap it.
 */
export function tabbable(node: HTMLElement): HTMLElement[] {
  const all = [...node.querySelectorAll<HTMLElement>("button:not([disabled]), input:not([disabled]), textarea:not([disabled]), select:not([disabled]), a[href], summary, [tabindex]:not([tabindex='-1'])")];
  const shown = all.filter((el) => el.getClientRects().length > 0 && getComputedStyle(el).visibility !== "hidden" && !(el instanceof HTMLInputElement && el.type === "file"));
  return shown.filter((el) => {
    if (!(el instanceof HTMLInputElement) || el.type !== "radio" || !el.name) return true;
    const group = shown.filter((o): o is HTMLInputElement => o instanceof HTMLInputElement && o.type === "radio" && o.name === el.name);
    return el === (group.find((o) => o.checked) ?? group[0]);
  });
}

/** The parts of a document `lockPage` touches. */
export interface PageLock {
  defaultView: { scrollY: number; scrollTo(x: number, y: number): void } | null;
  documentElement: { classList: { add(name: string): void; remove(name: string): void } };
  body: { style: { top: string } };
}

let locks = 0;
let lockedAt = 0;

/**
 * Keeps the page still behind a sheet, which iOS Safari otherwise scrolls
 * (and bounces) under a finger on it. The first lock marks the page open
 * (style.css pins the body on a touch screen, at the scroll it had) and the
 * last release gives the scroll back, so sheets over sheets count. Returns
 * the release, safe to call twice.
 */
export function lockPage(doc: PageLock): () => void {
  if (locks++ === 0) {
    lockedAt = doc.defaultView?.scrollY ?? 0;
    doc.body.style.top = `-${lockedAt}px`;
    doc.documentElement.classList.add("sheet-open");
  }
  let held = true;
  return () => {
    if (!held) return;
    held = false;
    if (--locks > 0) return;
    doc.documentElement.classList.remove("sheet-open");
    doc.body.style.top = "";
    doc.defaultView?.scrollTo(0, lockedAt);
  };
}

/**
 * What a tap asked for, over the page: from the bottom on a phone, in the
 * middle on a desktop. Focus stays inside it, Escape or a tap outside
 * closes it, unless `busy` (what it started is under way).
 */
export function Sheet(props: { title: string; close: () => void; busy?: boolean; children: ComponentChildren }) {
  const panel = useRef<HTMLDivElement>(null);
  const busy = useRef(props.busy);
  busy.current = props.busy;
  const close = useRef(props.close);
  close.current = props.close;
  useEffect(() => {
    const unlock = lockPage(document);
    const before = document.activeElement as HTMLElement | null;
    const node = panel.current!;
    node.focus({ preventScroll: true });
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !busy.current) {
        e.stopPropagation();
        close.current();
      } else if (e.key === "Tab") {
        const items = tabbable(node);
        if (!items.length) return e.preventDefault();
        const first = items[0]!;
        const last = items[items.length - 1]!;
        const at = document.activeElement;
        if (e.shiftKey && (at === first || at === node)) (e.preventDefault(), last.focus());
        else if (!e.shiftKey && at === last) (e.preventDefault(), first.focus());
        else if (!node.contains(at)) (e.preventDefault(), first.focus());
      }
    };
    document.addEventListener("keydown", key, true);
    return () => {
      document.removeEventListener("keydown", key, true);
      unlock();
      before?.focus?.();
    };
  }, []);
  return (
    <div class="scrim" onClick={(e) => e.target === e.currentTarget && !props.busy && props.close()}>
      <div class="sheet" role="dialog" aria-modal="true" aria-label={props.title} tabIndex={-1} ref={panel}>
        <div class="grab" aria-hidden="true" />
        <h2>{props.title}</h2>
        {props.children}
      </div>
    </div>
  );
}

/** What failed (a title), why (a line), and what to do, if anything. */
export function Problem(props: { title: string; failure: Failure | string; children?: ComponentChildren }) {
  const said = typeof props.failure === "string" ? props.failure : props.failure.message;
  const why = hubTrouble(said) ?? said;
  return (
    <div class="problem" role="alert" data-testid="problem">
      <strong>{props.title}</strong>
      <p>{why}</p>
      {props.children}
    </div>
  );
}

/**
 * What she must know before going on, not a failure (apps/DESIGN.md, "Risk is
 * never hidden"): a warning glyph, a title, a line, and what to do. Only the
 * glyph is in the error color: red text is for what failed and what destroys.
 * `more` is said behind an (i) beside the title; `strong` outlines it, for
 * what puts a contract at risk; `status` makes it a polite live region.
 */
export function Notice(props: {
  title?: string;
  text?: string;
  more?: string;
  strong?: boolean;
  status?: boolean;
  testid?: string;
  children?: ComponentChildren;
}) {
  return (
    <div class={props.strong ? "notice strong" : "notice"} role={props.status ? "status" : undefined} data-testid={props.testid}>
      <Icon name="warning" size={20} />
      <div class="notice-body">
        {props.title ? (
          <p class="notice-title">
            <span>{props.title}</span>
            {props.more ? <Info title={props.title} text={props.more} /> : null}
          </p>
        ) : null}
        {props.text ? <p class="notice-text">{props.text}</p> : null}
        {props.children}
      </div>
    </div>
  );
}

/** An outcome: a mark, a title (said by screen readers), a line, its buttons. */
export function Outcome(props: {
  mark: "done" | "waiting" | "ask" | "failed";
  title: string;
  line?: string;
  /** A done outcome that draws its check as a cheer, where something was reached. */
  cheer?: boolean;
  /** What is said under the title, more than a line: before the buttons. */
  detail?: ComponentChildren;
  children?: ComponentChildren;
}) {
  const icon: IconName = { done: "check", waiting: "history", ask: "info", failed: "warning" }[props.mark] as IconName;
  // An outcome is felt once, as it is shown (Send.kt `Tone`): done, or failed.
  useEffect(() => {
    if (props.mark === "done") feelConfirm();
    else if (props.mark === "failed") feelReject();
  }, [props.mark]);
  return (
    <div class={`outcome ${props.mark}`} data-testid="outcome">
      {props.cheer && props.mark === "done" ? (
        <div class="disc cheered">
          <Cheer size={80} />
        </div>
      ) : (
        <div class="disc" aria-hidden="true">
          <Icon name={icon} size={40} />
        </div>
      )}
      <h2 aria-live="polite">{props.title}</h2>
      {props.line ? <p class="line-text"><Value value={props.line} /></p> : null}
      {props.detail}
      <div class="buttons">{props.children}</div>
    </div>
  );
}

/** A step of a timeline: a mark, its title and what it says. */
export function Step(props: { mark: "done" | "now" | "next" | "failed"; title: string; detail?: string; last?: boolean; children?: ComponentChildren }) {
  return (
    <div class={`step ${props.mark}${props.last ? " last" : ""}`}>
      <span class="mark" aria-hidden="true">
        {props.mark === "done" ? <Icon name="check" size={14} /> : null}
      </span>
      <div class="step-text">
        <span class="entry-title">{props.title}</span>
        {props.detail ? <span class="entry-sub wrap">{props.detail}</span> : null}
        {props.children}
      </div>
    </div>
  );
}

/** What to do next, in a card of its own: a bare glyph in the primary color (as Android draws it), a title and a line, one tonal button. */
export function StepCard(props: { icon: IconName; title: string; sub: string; children: ComponentChildren; testid?: string }) {
  return (
    <section class="step-card" data-testid={props.testid}>
      <div class="step-card-head">
        <span class="step-icon" aria-hidden="true">
          <Icon name={props.icon} size={24} />
        </span>
        <span class="entry-text">
          <span class="entry-title">{props.title}</span>
          <span class="entry-sub wrap">{props.sub}</span>
        </span>
      </div>
      {props.children}
    </section>
  );
}

/** A step that warns, on one line: a warning glyph, its title and its action beside it (Android's `StepRow`). */
export function StepRow(props: { title: string; action: string; onClick: () => void | Promise<void>; testid?: string }) {
  return (
    <section class="step-row" data-testid={props.testid}>
      <span class="step-row-icon" aria-hidden="true">
        <Icon name="warning" size={20} />
      </span>
      <span class="step-row-title">{props.title}</span>
      <Button label={props.action} kind="text" onClick={props.onClick} testid={props.testid ? `${props.testid}-go` : undefined} />
    </section>
  );
}

/** An amount as a figure: the number big, its unit small beside it. */
export function Figures(props: { msat: number | null; testid?: string; heading?: boolean; compared?: boolean }) {
  const text = props.msat === null ? "…" : props.compared ? compared(props.msat).split(" ")[0]! : msatDigits(props.msat);
  return (
    <div class={props.heading ? "figures heading" : "figures"} data-testid={props.testid}>
      <span class="figure-number">
        <Value value={text} />
      </span>
      {props.msat === null ? null : <span class="figure-unit"> sat</span>}
    </div>
  );
}

/**
 * An amount in sat typed by a person, big and centered, digits grouped as
 * typed. With up to three decimals (millisatoshis) unless `wholeSat`, which
 * takes whole sat only.
 */
export function AmountField(props: { value: string; set: (value: string) => void; testid?: string; label: string; wholeSat?: boolean }) {
  const grouped = (text: string) => {
    const digits = text.replace(/\D/g, "").replace(/^0+(?=\d)/, "").slice(0, 15);
    return digits ? Number(digits).toLocaleString("en-US") : "";
  };
  return (
    <label class="amount-field">
      <span class="sr">{props.label}</span>
      <span class="amount-row">
        <input
          inputMode={props.wholeSat ? "numeric" : "decimal"}
          autoComplete="off"
          value={props.value}
          placeholder="0"
          onInput={(e) => props.set(props.wholeSat ? grouped(e.currentTarget.value) : amountText(e.currentTarget.value, props.value))}
          data-testid={props.testid}
          size={Math.max(1, props.value.length)}
        />
        <span class="figure-unit">sat</span>
      </span>
    </label>
  );
}

/** A labelled text field of a form. */
export function Field(props: { label: string; children: JSX.Element; hint?: string; error?: boolean }) {
  // The label is inside the field while it is empty and not focused, on its border once not (an outlined field, Android's).
  const filled = Boolean((props.children.props as { value?: unknown } | undefined)?.value);
  return (
    <label class={filled ? "field filled" : "field"}>
      <span class="field-label">{props.label}</span>
      {props.children}
      {props.hint ? <span class={props.error ? "hint error" : "hint"}>{props.hint}</span> : null}
    </label>
  );
}

/** Whether `typed` is `word`, as a phone's keyboard may type it: capitalized, or with a space after. */
export function typedWord(typed: string, word: string) {
  return typed.trim().toLowerCase() === word;
}

/** Where `word` is typed before what nothing brings back: a short label, the word itself shown in the box. */
export function WordField(props: { word: string; value: string; set: (value: string) => void; testid?: string }) {
  return (
    <Field label={`Type ${props.word} to confirm`}>
      <input
        value={props.value}
        onInput={(e) => props.set(e.currentTarget.value)}
        placeholder={props.word}
        autoComplete="off"
        autoCapitalize="off"
        autoCorrect="off"
        spellcheck={false}
        data-testid={props.testid}
      />
    </Field>
  );
}

/** Folded under a word until tapped (what few ask for). */
export function More(props: { label?: string; children: ComponentChildren }) {
  return (
    <details class="more">
      <summary>{props.label ?? "More"}</summary>
      {props.children}
    </details>
  );
}

/** The characters a QR code's alphanumeric mode holds: capitals, digits and nine marks (a text of only these is drawn smaller). */
const QR_ALPHANUMERIC = /^[0-9A-Z $%*+\-./:]+$/;

/** A QR code of `text`, drawn as SVG on its white card: no markup made of strings. */
export function Qr(props: { text: string }) {
  const code = qrcode(0, "M");
  code.addData(props.text, QR_ALPHANUMERIC.test(props.text) ? "Alphanumeric" : "Byte");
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
    <div class="qr-card">
      <svg class="qr" viewBox={`0 0 ${size} ${size}`} role="img" aria-label="QR code" shape-rendering="crispEdges">
        <rect width={size} height={size} fill="#fff" />
        <path d={path} fill="#000" />
      </svg>
    </div>
  );
}

/**
 * A code or invoice, shortened as Android shows it (10 characters, "…", 8;
 * a Licash code by what tells wallets apart, `shortCode`),
 * and a button copying the whole. The whole is in the page for tests and
 * screen readers (`testid`), and in the tooltip; with `full`, the whole is
 * shown, wrapping wherever it must (a hub's address). `compact` is a row for
 * an id inside a list or a timeline: smaller, its `label` in front.
 */
export function Copy(props: { text: string; testid?: string; label?: string; full?: boolean; secret?: boolean; copied?: () => void; compact?: boolean }) {
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    // A secret (an app's connection) is cleared a minute on, if the page may read the clipboard (secret-copy.ts).
    if (props.secret) await copySecret(props.text);
    else await navigator.clipboard.writeText(props.text);
    props.copied?.();
    setCopied(true);
    setTimeout(() => setCopied(false), 1500);
  };
  return (
    <div class={props.compact ? "copy compact" : "copy"}>
      <code title={props.text}>
        {props.label ? <span class="copy-label">{props.label}</span> : null}
        {props.full ? (
          <span class="copy-full" data-testid={props.testid}>
            {props.text}
          </span>
        ) : (
          <>
            <span aria-hidden="true">{isLicashCode(props.text) ? shortCode(props.text) : middle(props.text)}</span>
            <span class="sr" data-testid={props.testid}>
              {props.text}
            </span>
          </>
        )}
      </code>
      <button class="button quiet small" onClick={copy}>
        <Icon name={copied ? "check" : "copy"} size={18} />
        <span class="button-label">{copied ? "Copied" : "Copy"}</span>
      </button>
      {canShare() ? (
        <button class="icon-button small" aria-label="Share" onClick={() => void shareText(props.text)} data-testid={props.testid ? `${props.testid}-share` : "share"}>
          <Icon name="share" size={20} />
        </button>
      ) : null}
    </div>
  );
}

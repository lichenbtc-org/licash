// Identities, after Android's Receive.kt and PaymentNote.kt: the extra codes
// of one wallet (`codes`, `add_code`, `extra_code`), each an address of its
// own that no one can tell is the wallet's or another's. Picked on Receive
// for the address shown, and on Send for the address shared with a payee.
// Index 0 is the wallet's own code, "Main identity".

import { useEffect, useState } from "preact/hooks";
import { useCore, useHostState } from "./app";
import type { Core } from "./core";
import { failureOf } from "./core";
import { Actions, Button, Entry, Field, Group, Problem, Sheet } from "./parts";
import type { ExtraCode, Failure } from "./types";

/** The wallet's own code, as an identity: the one its contacts know. */
export const MAIN_IDENTITY = "Main identity";

/** What a separate code is, said where one is made. */
export const SEPARATE_WORDS =
  "An address of its own to be paid at: no one can tell it's yours, or link it to your other identities. Payments to it move to your balance, less a hub fee.";

/** The most characters of an identity's name, as the wallet takes it. */
export const MAX_LABEL = 40;

/** Whether this core has identities. The desktop host does; the web core gains the calls later: change this one line then. */
export const hasIdentities = (core: Core): boolean => core.caps.contacts && core.kind !== "web";

/** What is typed as an identity's name: its words one space apart, null if blank. */
export function labelOf(typed: string): string | null {
  return typed.split(/\s+/).filter(Boolean).join(" ").slice(0, MAX_LABEL) || null;
}

/** The name of identity `index` among `codes`: 0 the wallet's own. */
export function codeName(index: number, codes: readonly ExtraCode[]): string {
  return index === 0 ? MAIN_IDENTITY : (codes.find((c) => c.index === index)?.label ?? `Identity ${index}`);
}

/** What an extra code took, in words. */
export function codeWords(code: ExtraCode): string {
  if (code.payments === 0) return "Anonymous, nothing received yet";
  return `Anonymous, ${code.payments === 1 ? "1 payment" : `${code.payments} payments`} received`;
}

/** The extra codes, none while the core has none or has not answered, and a way to add one. */
export function useCodes(): { codes: ExtraCode[]; add: (label: string) => Promise<ExtraCode> } {
  const core = useCore();
  const revision = useHostState()?.revision ?? -1;
  const [codes, setCodes] = useState<ExtraCode[]>([]);
  const on = hasIdentities(core);
  useEffect(() => {
    if (!on) return;
    let current = true;
    core.call<ExtraCode[]>("codes").then(
      (found) => current && setCodes(found),
      () => {},
    );
    return () => {
      current = false;
    };
  }, [core, on, revision]);
  const add = async (label: string) => {
    const made = await core.call<ExtraCode>("add_code", { label });
    setCodes((before) => [...before.filter((c) => c.index !== made.index), made]);
    return made;
  };
  return { codes, add };
}

/** "Which identity": the main one, each extra code, and a new anonymous one. */
export function WhichIdentity(props: { codes: ExtraCode[]; pick: (index: number) => void; makeNew: () => void; close: () => void }) {
  return (
    <Sheet title="Which identity" close={props.close}>
      <Group>
        <Entry title={MAIN_IDENTITY} sub="The one your contacts know" onClick={() => props.pick(0)} testid="code-0" />
        {props.codes.map((c) => (
          <Entry key={c.index} title={c.label} sub={codeWords(c)} onClick={() => props.pick(c.index)} testid={`code-${c.index}`} />
        ))}
        <Entry title="New anonymous identity" sub="No one can tell it's yours" icon="add" onClick={props.makeNew} testid="new-code" />
      </Group>
    </Sheet>
  );
}

/** "Share which address": the main identity or one of the extra codes. */
export function ShareWhich(props: { codes: ExtraCode[]; pick: (index: number) => void; close: () => void }) {
  return (
    <Sheet title="Share which address" close={props.close}>
      <Group>
        <Entry title={MAIN_IDENTITY} sub="The one your contacts know" onClick={() => props.pick(0)} testid="share-as-0" />
        {props.codes.map((c) => (
          <Entry key={c.index} title={c.label} sub="A separate code" onClick={() => props.pick(c.index)} testid={`share-as-${c.index}`} />
        ))}
      </Group>
    </Sheet>
  );
}

/** A new anonymous identity: named, made by the wallet (it asks its hubs, seconds), closed once made. */
export function NewIdentity(props: { add: (label: string) => Promise<ExtraCode>; made: (code: ExtraCode) => void; close: () => void }) {
  const [typed, setTyped] = useState("");
  const [creating, setCreating] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);
  const label = labelOf(typed);
  const create = async () => {
    if (!label || creating) return;
    setCreating(true);
    setFailure(null);
    try {
      props.made(await props.add(label));
    } catch (e) {
      setFailure(failureOf(e));
      setCreating(false);
    }
  };
  return (
    <Sheet title="New anonymous identity" close={props.close} busy={creating}>
      <div class="stack">
        <Field label="Name, only you see it">
          <input
            value={typed}
            maxLength={MAX_LABEL}
            autoComplete="off"
            onInput={(e) => setTyped(e.currentTarget.value)}
            onKeyDown={(e) => e.key === "Enter" && void create()}
            data-testid="code-label"
          />
        </Field>
        <p class="quiet">{SEPARATE_WORDS}</p>
        {failure ? <Problem title="Couldn't make it" failure={failure} /> : null}
        <Actions inline>
          <Button label={creating ? "Creating…" : "Create"} onClick={create} disabled={!label || creating} testid="create-code" />
        </Actions>
      </div>
    </Sheet>
  );
}

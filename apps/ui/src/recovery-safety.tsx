// Settings, Advanced: Recovery safety (Settings.kt `ExitMargin`, `ExitConsentEntry`):
// the margin a forced close is planned with, in days, and her consent to exit a
// vault that is ending, with the address its notes are paid out to. Given, shown
// and revoked here only, never assumed.

import { useState } from "preact/hooks";
import { useAction } from "./action";
import { useAnswer, useCore, useHostState } from "./app";
import { Button, Field, Group, Problem, Say } from "./parts";
import { EXIT_MARGIN_DAYS, exitMarginBlocks, exitMarginDays, writeExitMarginDays } from "./prefs";
import { pageStore } from "./prefs";
import type { Contract, ExitConsent } from "./types";
import { consentProblem } from "./vault-logic";

const MARGIN_SAYS =
  "Time reserved for a forced close to play out (your exit margin), about 14 days by default. Nothing closes on its own unless you allow exits below. Your wallet must stay online and confirm its timeout promptly; a hub may answer late until that timeout wins.";

const EXITS_SAY =
  "Allowed, as a contract nears its end and no other at its hub protects your notes there, Licash pays those notes out to your address for at most 1% and 1,000 sat, then closes the contract early. If they are not paid out a day before its last safe block, it forces the contract closed. Not allowed, it only tells you. Revoking stops new steps; steps under way are finished.";

/** The days typed, if a margin: a whole number of 1 to 30. */
const daysOf = (text: string): number | null => (/^\d+$/.test(text.trim()) && Number(text) >= 1 && Number(text) <= 30 ? Number(text) : null);

export function RecoverySafety() {
  const core = useCore();
  const revision = useHostState()?.revision;
  const consent = useAnswer<ExitConsent | null>("exit_consent", undefined, revision);
  const contracts = useAnswer<Contract[]>("contracts");
  const [days, setDays] = useState(() => String(exitMarginDays(pageStore())));
  const [saved, setSaved] = useState(false);
  const [address, setAddress] = useState("");
  const margin = useAction();
  const allow = useAction();
  const revoke = useAction();
  const value = daysOf(days);
  const problem = address.trim() ? consentProblem(address, "") : null;
  return (
    <Group title="Recovery safety">
      <div class="stack">
        <Say text={MARGIN_SAYS} />
        <div class="recovery-row">
          <Field label="Days" hint="1 to 30, estimated from block times">
            <input
              inputMode="numeric"
              value={days}
              onInput={(e) => {
                setDays(e.currentTarget.value);
                setSaved(false);
              }}
              autoComplete="off"
              data-testid="exit-margin"
            />
          </Field>
          <Button
            label={saved ? "Saved" : "Save"}
            kind="quiet"
            disabled={value === null || saved}
            onClick={async () => {
              if (value === null) return;
              writeExitMarginDays(pageStore(), value);
              // A consent keeps the margin given with it: saving a new one gives it again.
              const done = consent ? await margin.run(() => core.call("consent_to_exit", { address: consent.address, exit_margin: exitMarginBlocks(value) })) : true;
              setSaved(done !== undefined);
            }}
            testid="exit-margin-save"
          />
        </div>
        {margin.failure ? <Problem title="Couldn't save it" failure={margin.failure} /> : null}
        <p class="recovery-title">Exits</p>
        <Say text={EXITS_SAY} />
        {consent ? (
          <>
            <Say text={`Allowed, paying out to ${consent.address}.`} />
            <Button label="Revoke" kind="quiet" onClick={() => void revoke.run(() => core.call("revoke_exit_consent"))} testid="revoke-exits" />
            {revoke.failure ? <Problem title="Couldn't revoke it" failure={revoke.failure} /> : null}
          </>
        ) : !contracts?.length ? (
          <Say text="Asked once a contract protects your notes." />
        ) : (
          <>
            <Field label="Onchain address" hint="Where your notes are paid out to">
              <input value={address} onInput={(e) => setAddress(e.currentTarget.value)} autoComplete="off" spellcheck={false} data-testid="consent-address" />
            </Field>
            {problem ? <p class="hint error" data-testid="consent-problem">{problem}</p> : null}
            {allow.failure ? <Problem title="Couldn't allow exits" failure={allow.failure} /> : null}
            <Button
              label="Allow exits"
              kind="quiet"
              disabled={!address.trim() || problem !== null}
              onClick={() => void allow.run(() => core.call("consent_to_exit", { address: address.trim(), exit_margin: exitMarginBlocks(daysOf(days) ?? EXIT_MARGIN_DAYS) }))}
              testid="allow-exits"
            />
          </>
        )}
      </div>
    </Group>
  );
}

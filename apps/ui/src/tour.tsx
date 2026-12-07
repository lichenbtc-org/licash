// How Licash works: the tour of Android's Tour.kt, a slide a step.

import { useState } from "preact/hooks";
import type { IconName } from "./icons";
import { TourArt } from "./tour-art";
import type { ComponentChildren } from "preact";
import { useAnswer, useCore } from "./app";
import { Actions, Button, Wordmark } from "./parts";
import { useRouter } from "./router";
import type { Contract, Hub } from "./types";
import { hasVault } from "./vault-logic";

export interface Slide {
  title: string;
  line: string;
  icon: IconName;
}

export const SLIDES: Slide[] = [
  { icon: "vault", title: "Bitcoin is gold in a vault", line: "Real and safe, but heavy to move." },
  { icon: "history", title: "A gold bar for a loaf of bread?", line: "Paying onchain is slow, costs a fee, and shows the baker your change." },
  { icon: "bolt", title: "So people pay with ecash tokens", line: "Instant and private. A hub, like a vault company, issues them. Alone, a token is only its promise." },
  { icon: "lock", title: "Licash tokens come with your own vault", line: "In Bitcoin, that vault is a contract: real bitcoin locked for you alone, so your tokens can be redeemed for sure, even if the hub disappears." },
  {
    icon: "shield",
    title: "Your contract protects your tokens",
    line: "You choose how much it protects. You lock bitcoin in it, and your hub can add its own. Your tokens are protected up to that amount.",
  },
];

/**
 * The tour, a slide a step. `onboarding`, as Android's first run: the wordmark
 * and Skip over it, Next under, and on its last slide its `finale` (make a
 * wallet) in place of Done. Else (Settings' replay) Done, and Skip under Next.
 */
export function Tour(props: { done?: () => void; onboarding?: { finale: ComponentChildren } }) {
  const [at, setAt] = useState(0);
  const end = at === SLIDES.length - 1;
  const slide = SLIDES[at]!;
  const first = props.onboarding;
  return (
    <div class={first ? "tour onboarding" : "tour"} data-testid="tour">
      {first ? (
        <header class="top home-top tour-top">
          <Wordmark />
          <span class="spacer" />
          {end ? null : <Button label="Skip" kind="text" onClick={() => setAt(SLIDES.length - 1)} testid="tour-skip" />}
        </header>
      ) : null}
      <div class="hero">
        <TourArt key={at} slide={at} />
        <h2 class="hero-title" data-testid="tour-title">{slide.title}</h2>
        <p class="hero-line">{slide.line}</p>
      </div>
      <div class="dots" aria-hidden="true">
        {SLIDES.map((_, i) => (
          <span key={i} class={i === at ? "dot on" : "dot"} />
        ))}
      </div>
      {end && first ? (
        first.finale
      ) : (
        <Actions>
          {end && !first ? <ReplayEnd done={() => props.done?.()} /> : end ? <Button label="Done" onClick={() => props.done?.()} testid="tour-done" /> : <Button label="Next" onClick={() => setAt(at + 1)} testid="tour-next" />}
          {end || first ? null : <Button label="Skip" kind="quiet" onClick={() => setAt(SLIDES.length - 1)} testid="tour-skip" />}
        </Actions>
      )}
    </div>
  );
}

/**
 * The end of Settings' replay of the tour: Done, and above it, the rest of the
 * onboarding again, "Guide me to a contract", for a wallet with a hub and no vault
 * protecting or being set up (Funding.kt `guideOffered`): to the page guiding
 * its funding, Done then quiet.
 */
function ReplayEnd(props: { done: () => void }) {
  const core = useCore();
  const router = useRouter();
  const hubs = useAnswer<Hub[]>("hubs");
  const contracts = useAnswer<Contract[]>("contracts");
  const offered = core.caps.vaults && !!hubs?.length && !!contracts && !hasVault(contracts);
  return (
    <>
      {offered ? <Button label="Guide me to a contract" onClick={() => router.push({ page: "vaults", sub: "fund" })} testid="guide-start" /> : null}
      <Button label="Done" kind={offered ? "quiet" : undefined} onClick={props.done} testid="tour-done" />
    </>
  );
}

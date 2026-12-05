// How Licash works: the tour of Android's Tour.kt, a slide a step.

import { useState } from "preact/hooks";
import { Icon, type IconName } from "./icons";
import { Actions, Button } from "./parts";

export interface Slide {
  title: string;
  line: string;
  icon: IconName;
}

export const SLIDES: Slide[] = [
  { icon: "vault", title: "Bitcoin is gold in a vault", line: "Real and safe, but heavy to move." },
  { icon: "history", title: "A gold bar for a loaf of bread?", line: "Paying onchain is slow, costs a fee, and shows the baker your change." },
  { icon: "bolt", title: "So people pay with ecash tokens", line: "Instant and private. A hub, like a vault company, issues them. Alone, a token is only its promise." },
  { icon: "lock", title: "Licash tokens come with your own vault", line: "Real bitcoin is locked in it for you alone, so your tokens can be redeemed for sure, even if the hub disappears." },
  {
    icon: "shield",
    title: "Your vault protects your tokens",
    line: "You choose how much it protects. You lock bitcoin in it, and your hub can add its own. Your tokens are protected up to that amount.",
  },
];

export function Tour(props: { done: () => void }) {
  const [at, setAt] = useState(0);
  const end = at === SLIDES.length - 1;
  const slide = SLIDES[at]!;
  return (
    <div class="tour" data-testid="tour">
      <div class="hero">
        <div class="hero-mark" aria-hidden="true">
          <Icon name={slide.icon} size={72} />
        </div>
        <h2 class="hero-title" data-testid="tour-title">{slide.title}</h2>
        <p class="hero-line">{slide.line}</p>
      </div>
      <div class="dots" aria-hidden="true">
        {SLIDES.map((_, i) => (
          <span key={i} class={i === at ? "dot on" : "dot"} />
        ))}
      </div>
      <Actions>
        {end ? <Button label="Done" onClick={props.done} testid="tour-done" /> : <Button label="Next" onClick={() => setAt(at + 1)} testid="tour-next" />}
        {end ? null : <Button label="Skip" kind="quiet" onClick={() => setAt(SLIDES.length - 1)} testid="tour-skip" />}
      </Actions>
    </div>
  );
}

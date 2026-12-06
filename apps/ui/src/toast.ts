// A line said over the screen by what the person just did, as Android's
// notices are (Engine.kt `notices`): a vault closed, a forced close signed. The
// banner (arrivals-view.tsx) says it, the same one money in is said by.

import type { Told } from "./settled";

const listeners = new Set<(told: Told) => void>();

/** Say `text` over the screen: good news, or `failed`. */
export function tell(text: string, failed = false): void {
  for (const listener of listeners) listener({ text, failed, line: null });
}

/** Be told what is said. */
export function onTold(listener: (told: Told) => void): () => void {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

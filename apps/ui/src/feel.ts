// What the app feels like (Feel.kt): a short haptic for an outcome, done or
// failed, and a tick for a switch. Never on every tap, and never alone: the
// screen says the same in words. Through `navigator.vibrate`, where the
// browser has it (Chromium on Android); the desktop app, iOS and the rest do
// nothing. One helper, so the calls read as Android's `feel.confirm()`.

/** Milliseconds of each buzz: `[on, off, on…]`, as Android's CONFIRM (short, then a firmer one), REJECT (two short) and the switch's tick. */
export const PATTERNS = {
  confirm: [12, 40, 24],
  reject: [30, 50, 30],
  on: [10],
  off: [6],
} as const;

type Vibrate = (pattern: number | number[]) => boolean;

/**
 * What this page can buzz with, or none. Chromium refuses a buzz until the
 * page has been tapped, and says so in the console: none is asked before.
 */
function vibrator(): Vibrate | null {
  if (typeof navigator === "undefined") return null;
  const activation = (navigator as { userActivation?: { hasBeenActive: boolean } }).userActivation;
  if (activation && !activation.hasBeenActive) return null;
  const vibrate = (navigator as { vibrate?: Vibrate }).vibrate;
  return typeof vibrate === "function" ? vibrate.bind(navigator) : null;
}

/** Whether the person asked for no motion: then nothing is felt, as nothing is animated. */
const reduced = (): boolean => typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;

function feel(pattern: readonly number[]): void {
  try {
    if (!reduced()) vibrator()?.([...pattern]);
  } catch {
    // A browser that refuses (no user gesture yet): nothing is felt, nothing is lost.
  }
}

export const feelConfirm = (): void => feel(PATTERNS.confirm);
export const feelReject = (): void => feel(PATTERNS.reject);
/** A switch turned `on`, or off. */
export const feelToggle = (on: boolean): void => feel(on ? PATTERNS.on : PATTERNS.off);

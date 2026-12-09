// What a wait shows besides its seconds (Waited.kt `waitLines`, `LEAVE_SCREEN`).

/** Said while the work goes on without the screen: leaving it loses nothing. */
export const LEAVE_SCREEN = "You can leave this screen";

/** What a wait shows, a line each, in order: the `stage` it is in, if the caller knows one, the seconds, and that the screen may be left. */
export const waitLines = (stage: string | null | undefined, seconds: string, leave: boolean): string[] => [stage ?? null, seconds, leave ? LEAVE_SCREEN : null].filter((l): l is string => l !== null);

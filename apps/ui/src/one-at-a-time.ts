/**
 * `run`, never twice at once: asked while it runs, it is not started again
 * beside it, and the caller waits for the one under way. One asked `after`
 * (something just changed, the page woke) runs once more when that ends,
 * however many asked; one not (a timer's tick) adds nothing to it.
 */
export function oneAtATime(run: () => Promise<void>): (after: boolean) => Promise<void> {
  let running: Promise<void> | null = null;
  let again = false;
  return (after) => {
    if (running) {
      again ||= after;
      return running;
    }
    running = (async () => {
      try {
        do {
          again = false;
          await run();
        } while (again);
      } finally {
        running = null;
      }
    })();
    return running;
  };
}

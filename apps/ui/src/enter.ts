// Enter in a field does what the button beside it does (a sheet's primary
// button, a row's Save), as a form's would: without each field naming its
// action. In a text area, Ctrl or Cmd with Enter, as Enter makes a new line.
// What is off (disabled) is not pressed.

/** The types of input a line is typed in. */
const LINE = new Set(["text", "search", "url", "email", "tel", "password", "number"]);

/** What a button's class says it is for. */
const quiet = (b: HTMLElement) => b.classList.contains("text") || b.classList.contains("danger");

/**
 * The button Enter in `field` presses: climbing from it to the sheet or page
 * that holds it, the first container with a button that can be pressed: its
 * primary one, else the only one there is. None if that is not clear.
 */
export function enterTarget(field: HTMLElement): HTMLButtonElement | null {
  const limit = field.closest<HTMLElement>(".sheet, main") ?? document.body;
  for (let box = field.parentElement; box; box = box === limit ? null : box.parentElement) {
    const buttons = [...box.querySelectorAll<HTMLButtonElement>("button.button:not([disabled])")].filter((b) => !quiet(b));
    if (!buttons.length) continue;
    const primary = buttons.filter((b) => b.classList.contains("primary"));
    if (primary.length === 1) return primary[0]!;
    return buttons.length === 1 ? buttons[0]! : null;
  }
  return null;
}

/** Install the habit on the page; the way to stop it. */
export function installEnter(): () => void {
  const key = (e: KeyboardEvent) => {
    if (e.key !== "Enter" || e.isComposing || e.defaultPrevented || e.shiftKey || e.altKey) return;
    const el = e.target;
    const line = el instanceof HTMLInputElement && LINE.has(el.type);
    const area = el instanceof HTMLTextAreaElement && (e.ctrlKey || e.metaKey);
    if (!line && !area) return;
    const press = enterTarget(el as HTMLElement);
    if (!press) return;
    e.preventDefault();
    press.click();
  };
  document.addEventListener("keydown", key);
  return () => document.removeEventListener("keydown", key);
}

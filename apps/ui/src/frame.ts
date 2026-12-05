// The page refuses to run inside a frame: GitHub Pages cannot send
// frame-ancestors or X-Frame-Options, so the page checks it itself.
export function framed(win: { top: unknown; self: unknown }): boolean {
  try {
    return win.top !== win.self;
  } catch {
    // A top window this page may not read is one it is framed in.
    return true;
  }
}

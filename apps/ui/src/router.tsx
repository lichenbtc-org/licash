// Where the person is, as a stack of screens: `push` opens one over the
// current, `pop` goes back, `replace` swaps the current. Kept in step with
// the browser's history (each push is an entry), so the back button, a
// phone's back gesture and the Tauri webview's all do what the arrow does.
//
// A route is a page and, for a page with sub-pages (Settings), which one.
// A sub-page is a route of the same router, not a router of its own.

import { createContext } from "preact";
import { useContext, useEffect, useState } from "preact/hooks";

export type Page = "home" | "activity" | "send" | "receive" | "settings" | "details" | "stats" | "money" | "contacts" | "vaults" | "bearer";

export interface Route {
  page: Page;
  /**
   * The sub-page of `page`, if it has them: `settings` / `hubs`; for
   * `details`, the line of the history, `kind:id`; for `money`, `onchain`;
   * for `vaults`, `fund` (the guide to a first vault) or `protect` (open one);
   * for `receive`, `onchain` (opens on Onchain); for `bearer`, none (the list of bearer notes) or `make` (make one).
   */
  sub?: string;
}

/**
 * The screen above `route`, where "up" goes when nothing is behind it (a
 * reload deep in the app): a sub-page's page, then Home; none for Home.
 */
export function parentOf(route: Route): Route | null {
  if (route.page === "details" || route.page === "stats") return { page: "activity" };
  // Bearer notes are Send's more: up from them is Send, and from making one, the list of them.
  if (route.page === "bearer") return route.sub ? { page: "bearer" } : { page: "send" };
  if (route.sub) return { page: route.page };
  return route.page === "home" ? null : { page: "home" };
}

/** What the router needs of a window: its history, and the events of it going back. */
export interface HistoryHost {
  history: {
    state: unknown;
    pushState(state: unknown, title: string): void;
    replaceState(state: unknown, title: string): void;
    back(): void;
  };
  addEventListener(type: "popstate", listener: () => void): void;
  removeEventListener(type: "popstate", listener: () => void): void;
}

const sameRoute = (a: Route, b: Route) => a.page === b.page && a.sub === b.sub;

export class Router {
  private stack: Route[];
  private index = 0;
  private listeners = new Set<() => void>();
  private onPop = () => {
    const at = (this.host.history.state as { licash?: number } | null)?.licash;
    // An entry of an earlier visit (before a reload) has no screen here.
    if (typeof at !== "number" || at === this.index || at < 0 || at >= this.stack.length) return;
    this.index = at;
    this.tell();
  };

  constructor(private host: HistoryHost, start: Route = { page: "home" }) {
    this.stack = [start];
    host.history.replaceState({ licash: 0 }, "");
    host.addEventListener("popstate", this.onPop);
  }

  get route(): Route {
    return this.stack[this.index]!;
  }

  /** Whether there is a screen under the current one. */
  get canPop(): boolean {
    return this.index > 0;
  }

  push(route: Route): void {
    if (sameRoute(route, this.route)) return;
    this.stack = [...this.stack.slice(0, this.index + 1), route];
    this.index++;
    this.host.history.pushState({ licash: this.index }, "");
    this.tell();
  }

  replace(route: Route): void {
    this.stack = [...this.stack.slice(0, this.index), route];
    this.host.history.replaceState({ licash: this.index }, "");
    this.tell();
  }

  /** Back to the screen below; with none, up to the parent (or nowhere, on Home). */
  pop(): void {
    if (this.canPop) {
      this.index--;
      this.host.history.back();
      this.tell();
      return;
    }
    const parent = parentOf(this.route);
    if (parent) this.replace(parent);
  }

  /** A top-level page of the navigation (the desktop rail): beside Home, not stacked on another. */
  switchTo(route: Route): void {
    if (route.page === "home") this.home();
    else if (this.route.page === "home") this.push(route);
    else this.replace(route);
  }

  /** Home, whatever is above it: a flow done. */
  home(): void {
    // Entries above stay in the browser's history, dead: going back over them is ignored.
    this.stack = [{ page: "home" }];
    this.index = 0;
    this.host.history.replaceState({ licash: 0 }, "");
    this.tell();
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  dispose(): void {
    this.host.removeEventListener("popstate", this.onPop);
  }

  private tell(): void {
    for (const listener of [...this.listeners]) listener();
  }
}

const RouterContext = createContext<Router | null>(null);

export function RouterProvider(props: { router: Router; children: preact.ComponentChildren }) {
  return <RouterContext.Provider value={props.router}>{props.children}</RouterContext.Provider>;
}

/** The router and the current route, rendered again as it changes. */
export function useRouter(): Router {
  const router = useContext(RouterContext);
  if (!router) throw new Error("no router");
  const [, again] = useState(0);
  useEffect(() => router.subscribe(() => again((n) => n + 1)), [router]);
  return router;
}

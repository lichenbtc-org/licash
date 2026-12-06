// Whether the browser may delete this wallet's data. Safari may delete a site's
// script-writable storage (OPFS included) after 7 days of Safari use without
// the person visiting the site (webkit.org/tracking-prevention); a site
// installed as a web app (Add to Dock on macOS, Add to Home Screen on iOS) is
// exempt, and `persist()` is granted mainly to those. Elsewhere, a browser that
// has not promised to keep the data (`persisted()` false) is at risk in the
// plainer sense that it has not said it will.

export interface StorageRisk {
  /** The browser has not promised to keep this site's data. */
  atRisk: boolean;
  /** A Safari tab (WebKit, not installed): the one that deletes after 7 days. */
  safariTab: boolean;
  /** Installed as a web app. */
  standalone: boolean;
}

/** What is read of the browser, so a test gives its own. */
export interface RiskEnv {
  userAgent: string;
  /** `navigator.standalone` (iOS Safari). */
  navigatorStandalone: boolean;
  /** `(display-mode: standalone)`. */
  displayStandalone: boolean;
  /** `navigator.storage.persisted()`. */
  persisted: boolean;
}

/** WebKit without the marks of another browser built on a different engine (on iOS every browser is WebKit, and says CriOS or FxiOS). */
export const isWebKit = (userAgent: string): boolean => /AppleWebKit/.test(userAgent) && !/Chrome|Chromium|Edg|Android/.test(userAgent);

export function storageRiskOf(env: RiskEnv): StorageRisk {
  const standalone = env.navigatorStandalone || env.displayStandalone;
  return { atRisk: !env.persisted, safariTab: isWebKit(env.userAgent) && !standalone, standalone };
}

/** The browser's own answer. Never throws: a browser that cannot say has promised nothing. */
export async function browserRisk(): Promise<StorageRisk> {
  let persisted = false;
  try {
    persisted = (await navigator.storage?.persisted?.()) === true;
  } catch {
    // Not said: not promised.
  }
  return storageRiskOf({
    userAgent: navigator.userAgent,
    navigatorStandalone: (navigator as { standalone?: boolean }).standalone === true,
    displayStandalone: typeof matchMedia === "function" && matchMedia("(display-mode: standalone)").matches,
    persisted,
  });
}

/** What the web core refuses an opening with when storage is not kept (the vault worker's marker), kept in one place. */
export const STORAGE_NOT_KEPT = "storage_not_kept";

/** Whether `e`, a rejected call, is that refusal. */
export function isStorageNotKept(e: unknown): boolean {
  if (!e || typeof e !== "object") return false;
  const failure = e as { kind?: unknown; message?: unknown };
  return failure.kind === STORAGE_NOT_KEPT || (typeof failure.message === "string" && failure.message.includes(STORAGE_NOT_KEPT));
}

/** Said under a Safari tab's risk, and where there is no install. */
export const SAFARI_INSTALL = "Add Licash to your Dock (macOS) or Home Screen (iPhone) to keep it, and keep a backup.";
export const SAFARI_DELETES = "Safari may delete this wallet's data after 7 days without a visit.";

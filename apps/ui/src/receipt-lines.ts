import { createContext } from "preact";
import { useContext, useEffect, useRef, useState } from "preact/hooks";
import { useCore, useHostState } from "./app";
import { failureOf } from "./core";
import { heightAt, leftWords, onHeight, receipts, refundWords, syncDue, SYNC_EVERY_MS, untilWords, type IssuedInvoice, type ReceiptLine } from "./receipts-logic";
import type { Failure } from "./types";
import { blockSeconds } from "./vault-logic";

export interface ReceiptLines {
  /** Null until the first answer, and always null where the wallet has no receipts. */
  lines: ReceiptLine[] | null;
  /** The invoices this wallet issued, newest first; none until the core answers, and where it has none to give. */
  invoices: IssuedInvoice[];
  failure: Failure | null;
  syncing: boolean;
  refresh: () => void;
  snoozed: Set<string>;
}

export const ReceiptContext = createContext<ReceiptLines | null>(null);

export const useReceiptLines = () => useContext(ReceiptContext)!;

interface Expiry {
  until: (expiry: number, url: string | null) => string;
  left: (expiry: number, url: string | null) => string | null;
  /** `until` of a payment that comes back then, saying so where only its hub's word tells when. */
  refund: (expiry: number, url: string) => string;
}

/** When block `expiry` comes at the hub at `url`, in time and not in blocks, by the height of the wallet's own scan, else by what that hub says. */
export function useExpiry(): Expiry {
  const state = useHostState();
  const [, learned] = useState(0);
  useEffect(() => onHeight(() => learned((n) => n + 1)), []);
  const own = state?.scan?.height;
  const secs = blockSeconds(state?.network ?? null);
  const until = (expiry: number, url: string | null) => untilWords(expiry, heightAt(own, url), secs);
  return { until, left: (expiry, url) => leftWords(expiry, heightAt(own, url), secs), refund: (expiry, url) => refundWords(until(expiry, url), own) };
}

export function useWalletReceipts(): ReceiptLines {
  const core = useCore();
  const scanHeight = useRef<number | undefined>(undefined);
  scanHeight.current = useHostState()?.scan?.height;
  const [lines, setLines] = useState<ReceiptLine[] | null>(null);
  const [invoices, setInvoices] = useState<IssuedInvoice[]>([]);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [syncing, setSyncing] = useState(false);
  const [round, setRound] = useState(0);
  const snoozed = useRef(new Set<string>());
  useEffect(() => {
    if (!core.caps.receipts) return;
    let live = true;
    let running = false;
    let lastSync: number | null = null;
    // The invoices come with the lines, and a core that cannot list them leaves the lines as they are.
    const invoicesOf = () => receipts.invoices(core).catch(() => null);
    const sync = async () => {
      const now = Date.now();
      if (!live || running || document.hidden || !syncDue(lastSync, now)) return;
      running = true;
      lastSync = now;
      setSyncing(true);
      try {
        const found = await receipts.sync(core, true);
        const mine = await invoicesOf();
        // Time is said by the chain's height: while the wallet has none of its own, the hubs say it.
        if (!scanHeight.current) await receipts.hubs(core).catch(() => []);
        if (live) {
          setLines(found);
          if (mine) setInvoices(mine);
          setFailure(null);
        }
      } catch (e) {
        if (live) setFailure(failureOf(e));
      } finally {
        running = false;
        if (live) setSyncing(false);
      }
    };
    void Promise.all([receipts.local(core), invoicesOf()]).then(
      ([found, mine]) => {
        if (!live) return;
        setLines(found);
        if (mine) setInvoices(mine);
      },
      (e) => live && setFailure(failureOf(e)),
    ).then(sync);
    const timer = setInterval(sync, SYNC_EVERY_MS);
    document.addEventListener("visibilitychange", sync);
    window.addEventListener("online", sync);
    return () => {
      live = false;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", sync);
      window.removeEventListener("online", sync);
    };
  }, [core, round]);
  return {
    lines,
    invoices,
    failure,
    syncing,
    refresh: () => setRound((n) => n + 1),
    snoozed: snoozed.current,
  };
}

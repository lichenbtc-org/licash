// Receive's other ways, after Android's (Receive.kt `Way.SILENT`, `DONATIONS`,
// `ADDRESS` and its Other tab): a silent payment address, a donation
// address of a swap provider's, and the Lightning Address of a bridge
// account. Offered as the wallet answers: none the core cannot serve.

import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { useAnswer, useCore } from "./app";
import { failureOf } from "./core";
import { hasVault } from "./vault-logic";
import { Button, Copy, Entry, Group, Problem, Qr } from "./parts";
import {
  MORE,
  RECEIVED_UNPROTECTED,
  type MoreWay,
  type Offer,
  type Registered,
  buyNameLabel,
  closedWays,
  donationName,
  donationRange,
  donationWords,
  openWays,
} from "./receive-logic";
import type { Bridge, BridgeAccount, Contract, DonationAddress, Failure, Hub } from "./types";

export interface More {
  /** The core answers these calls at all: with none, there is no More. */
  served: boolean;
  offer: Offer;
  /** The donation address, once a provider answered with one. */
  donation: DonationAddress | null;
  /** Providers are still asked for a donation address. */
  looking: boolean;
  /** The Lightning Address of a bridge account. */
  address: string | null;
}

/** The more ways the wallet offers now: each looked for out of sight, a way only if found. */
export function useMoreWays(): More {
  const core = useCore();
  const on = core.caps.receiveWays;
  // Lightning Addresses are accounts at bridges, which the core manages: the web's does not (yet).
  const bridged = on && core.caps.bridges;
  const hubs = useAnswer<Hub[]>("hubs");
  const [donation, setDonation] = useState<DonationAddress | null>(null);
  const [looking, setLooking] = useState(true);
  const [address, setAddress] = useState<string | null>(null);
  const hubKey = (hubs ?? []).map((h) => `${h.url}${h.silent}`).join(",");
  useEffect(() => {
    if (!on) return;
    let current = true;
    setLooking(true);
    core.call<DonationAddress | null>("donation_address").then(
      (found) => current && (setDonation(found), setLooking(false)),
      () => current && (setDonation(null), setLooking(false)),
    );
    return () => {
      current = false;
    };
  }, [core, on, hubKey]);
  useEffect(() => {
    if (!bridged) return;
    let current = true;
    // The first Lightning Address of an account at a bridge serving them.
    (async () => {
      const bridges = await core.call<Bridge[]>("bridges");
      for (const b of bridges.filter((b) => b.addresses)) {
        const found = await core.call<BridgeAccount>("bridge_account", { url: b.url }).then((a) => a.lightning_address, () => null);
        if (found) return found;
      }
      return null;
    })().then(
      (found) => current && setAddress(found),
      () => {},
    );
    return () => {
      current = false;
    };
  }, [core, bridged]);
  const silent = on && (hubs ?? []).some((h) => h.silent);
  return { served: on, offer: { silent, donations: on && donation !== null, address: bridged && address !== null }, donation, looking: on && looking, address };
}

/** Whether what a hub holds for the wallet has no vault under it: said under the addresses paid in notes (Funding.kt `RECEIVED_UNPROTECTED`). */
export function useUnprotected(): boolean {
  const core = useCore();
  const contracts = useAnswer<Contract[]>("contracts");
  return core.caps.vaults && contracts !== null && !hasVault(contracts);
}

export function Unprotected() {
  return <p class="unprotected" data-testid="receive-unprotected">{RECEIVED_UNPROTECTED}</p>;
}

/**
 * What the Other tab lists: the identity paid at, the open ways to pick, the
 * closed ones grayed with why, then `children`, the rows of what is not a way
 * to be paid (a bearer note to take, a payment file to open).
 */
export function OtherWays(props: { more: More; pick: (way: MoreWay) => void; identity?: { value: string; pick: () => void }; children?: ComponentChildren }) {
  const open = openWays(props.more.offer);
  const closed = closedWays(props.more.offer, props.more.looking);
  return (
    <Group>
      {props.identity ? <Entry title="Identity" value={props.identity.value} onClick={props.identity.pick} testid="which-code" /> : null}
      {open.map((way) => (
        <Entry key={way} title={MORE[way].label} sub={MORE[way].says} onClick={() => props.pick(way)} testid={`way-${way}`} />
      ))}
      {closed.map(({ way, why }) => (
        <div key={way} class="closed-way" data-testid={`way-${way}-closed`}>
          <Entry title={MORE[way].label} sub={why} />
        </div>
      ))}
      {props.children}
    </Group>
  );
}

/** A way's name, what it asks and who pays it, under its address. */
function Caption(props: { way: MoreWay; asking: string; says: string | null }) {
  return (
    <>
      <p class="address-label" data-testid="way">{MORE[props.way].label}</p>
      <p class="way-asking" data-testid="asking">{props.asking}</p>
      {props.says ? <p class="quiet center">{props.says}</p> : null}
    </>
  );
}

/** One of the other ways, picked in the Other tab's list. */
export function MoreWayView(props: { way: MoreWay; more: More; unprotected: boolean }) {
  switch (props.way) {
    case "silent":
      return <Silent />;
    case "donations":
      return props.more.donation ? (
        <>
          <Donation address={props.more.donation} />
          {props.unprotected ? <Unprotected /> : null}
        </>
      ) : (
        <p class="loading">Asking…</p>
      );
    case "address":
      return props.more.address ? (
        <div class="address">
          <Qr text={`lightning:${props.more.address}`} />
          <Copy text={props.more.address} testid="lightning-address" />
          <Caption way="address" asking="Any amount" says="Paid into your bridge account, held on its operator's word." />
        </div>
      ) : (
        <p class="loading">Asking…</p>
      );
  }
}

function Silent() {
  const core = useCore();
  const [silent, setSilent] = useState<string | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  useEffect(() => {
    core.call<string>("silent_address").then(setSilent, (e) => setFailure(failureOf(e)));
  }, [core]);
  if (failure) return <Problem title="Couldn't show the address" failure={failure} />;
  if (!silent) return <p class="loading">Asking…</p>;
  return (
    <div class="address">
      <Qr text={silent.toUpperCase()} />
      <Copy text={silent} testid="silent" />
      <Caption way="silent" asking="Any amount, onchain" says="Found once in a block. Each payment lands at an address of its own." />
    </div>
  );
}

/** The static address of donations of a swap provider's: shown, its provider is kept, so the same address shows from then on. */
function Donation(props: { address: DonationAddress }) {
  const core = useCore();
  const a = props.address;
  const [registered, setRegistered] = useState<Registered | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  useEffect(() => {
    core.call<string | null>("keep_donation_address", { lnurl: a.lnurl }).then(
      (name) => setRegistered({ lnurl: a.lnurl, name }),
      () => {},
    );
  }, [core, a.lnurl]);
  const name = donationName(a, registered);
  const buy = buyNameLabel(a, registered);
  // Never bought unasked: paid only on a tap, at most the fee shown.
  const get = async () => {
    setFailure(null);
    try {
      const bought = await core.call<string>("buy_donation_address", { lnurl: a.lnurl, max_fee_msat: a.name_fee_msat });
      setRegistered({ lnurl: a.lnurl, name: bought });
    } catch (e) {
      setFailure(failureOf(e));
    }
  };
  return (
    <div class="address">
      <Qr text={a.lnurl} />
      <Copy text={name ?? a.lnurl} testid="donation-address" />
      {buy ? <Button label={buy} kind="quiet" onClick={get} testid="buy-donation-address" /> : null}
      {failure ? <Problem title="Couldn't get the address" failure={failure} /> : null}
      <Caption way="donations" asking={donationRange(a)} says={donationWords(a)} />
    </div>
  );
}

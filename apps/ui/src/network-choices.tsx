// The test networks as chips, as Android's (Onboarding.kt), for a wallet made or restored.

import type { Network } from "./types";

/** The test networks, in Android's order (Onboarding.kt `TEST_NETWORK_CHIPS`). Mainnet is no chip, and is not called Bitcoin here: a wallet is made on a test network only (the host and the web page both refuse mainnet), which "Use mainnet" says too. */
const NETWORKS: { network: Network; label: string }[] = [
  { network: "signet", label: "Signet" },
  { network: "mutinynet", label: "Mutinynet" },
  { network: "regtest", label: "Regtest" },
];

/** What a test network is, said beside them (Onboarding.kt `TEST_NETWORKS`). */
const TEST_NETWORKS = "Test networks use coins of no value: Mutinynet's are free from its faucet. A wallet keeps the network it is made on.";

/** The test networks as chips, as Android's, the one chosen filled. */
export function NetworkChoices({ network, select }: { network: Network; select: (network: Network) => void }) {
  return (
    <>
      <div class="net-chips" role="radiogroup" aria-label="Network">
        {NETWORKS.map((n) => (
          <label key={n.network} class={`net-chip${n.network === network ? " on" : ""}`}>
            <input type="radio" name="network" checked={n.network === network} onChange={() => select(n.network)} data-testid={`network-${n.network}`} />
            <span>{n.label}</span>
          </label>
        ))}
      </div>
      <p class="net-says">{TEST_NETWORKS}</p>
    </>
  );
}

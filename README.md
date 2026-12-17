# Licash

![Licash](assets/brand/banner.png)

**Bitcoin for everyday life.**

Get paid in bitcoin, pay a friend instantly or scan a Lightning invoice.
Everyday Licash payments stay off the public blockchain. You don't need
to manage channels, combine coins or deal with change.

**Keep spending money on your phone and savings in cold storage.** Say
you get paid every Friday. On Android you can set Licash to move money
to cold storage when your spending balance exceeds 1,000,000 sat, aiming
to keep 200,000 sat before fees. Each withdrawal uses a fresh address
and waits for an available swap within your fee limit. Turn on "Vary
timing and amounts" and each withdrawal waits a random 1 to 24 hours and
sends a varying amount, so it is harder to link to your paycheck. It
still withdraws at once when more than twice the threshold sits
unprotected.

[Try the Mutinynet beta](#try-it) · [Android wallet](docs/android.md) · [Paper](paper/licash.pdf)

![Licash Android beta on Mutinynet: spending balance and Lightning payment review](assets/android.png)

## Bitcoin ecash you can take back onchain

A hub issues digital cash. Swap providers connect it to Lightning,
onchain Bitcoin and other hubs. You choose how much of your balance to
protect with a Bitcoin contract. If the hub disappears, you can recover
the protected amount onchain without it. You sign a claim. The hub has
to prove you spent the money or pay.

Without a live contract, or above its limit, you trust the hub. Come
back before the renewal deadline, keep a current backup and leave
bitcoin onchain for recovery fees. [How recovery works](docs/faq.md#your-money).

No soft fork needed: built on
[Lichen](https://github.com/lichenbtc-org/lichen) contracts, enforced on
Bitcoin with BABE.

![How Licash works](assets/how-it-works.svg)

## Why Licash

- **Your exit, nobody else's.** The contract's bitcoin is locked for you
  alone, and only you can start a recovery: nobody can force you onchain.
  An old backup can claim what is still unspent. If recovery already
  started, resume it from the original wallet or a backup that includes
  that recovery. Signing a different claim can lose the entire payout.
- **Private.** The hub cannot link a note's spending to its issuance.
  Incoming coins can be swapped separately, without consolidating them
  onchain. [What the hub sees](docs/faq.md#what-does-the-hub-see) explains
  the limits, including timing and network addresses.
- **Built for a phone.** Payments are instant and almost free, and you get
  paid while offline. The phone only signs, and it can hand its contracts
  to your laptop or server.
- **Scales like the web.** Payments never touch the chain, so a hub serves
  many users from one server, and protects as many contracts as its GPUs
  can defend, renting more on demand.
- **Many hubs, one network.** Swap providers move money between hubs, to
  Lightning and onchain, atomically: nobody in the middle can take it.
  Hubs and providers announce themselves on Nostr and compete on price.

|                                     | Lightning phone wallet, single LSP                | Ark                                     | Ecash mint      | Licash                                         |
| ----------------------------------- | ------------------------------------------------- | --------------------------------------- | --------------- | ---------------------------------------------- |
| Exit to Bitcoin without the operator | Yes                                              | Yes, if you refresh in time             | No              | Yes, up to the amount you protect              |
| To stay safe you must               | Watch the chain, or trust a watchtower            | Refresh every few weeks                 | Trust the mint  | Come back before your contract ends            |
| The operator can force you onchain  | Yes, by force-closing                             | Yes, at expiry                          | No              | No                                             |
| Receive while offline               | No                                                | Yes                                     | Yes             | Yes, in a hub or onchain                       |
| The operator sees                   | Your balance, and each payment's amount, time and destination | Every transfer, its amounts and keys | Anonymous notes | Anonymous notes, not your balance, amounts or who pays whom |

Each column is a wallet you can install on a phone today. A Lightning node you run yourself keeps your balance and payments away from any LSP, but you have to run it and manage its channels and inbound liquidity.

## What it costs

A hub charges a fee to open a contract, and interest on any bitcoin it
locks up beside yours when you protect more than you put in. Each hub
sets its own prices, and the wallet shows them before you open. A recovery
on Bitcoin, if you ever need one, is paid from your own coins there.

## Try it

Licash is in public beta on Mutinynet, released from `main`
([releases](docs/releases.md)).

- **Android:** install `licash-main.apk` from the
  [`main-build` release](https://github.com/lichenbtc-org/licash/releases/tag/main-build),
  over an older app if you have it: the app offers to keep the wallet's
  coins and give up its notes ([upgrading](docs/releases.md#upgrading-from-before-value-notes)).
  On the last slide of the tour, tap "Use a test network" and pick
  Mutinynet.
- **Command line:**

  ```sh
  alias licash='docker run --rm -it -v licash:/data ghcr.io/lichenbtc-org/licash-wallet:main'
  licash init --network mutinynet
  licash discover --relay wss://relay.primal.net   # hubs announced on Nostr
  licash hub add <URL>
  ```

  More in [apps/wallet-cli](apps/wallet-cli/README.md).
- **Coins:** from the [Mutinynet faucet](https://faucet.mutinynet.com). To
  pay or get paid onchain and over Lightning from the other side, use
  [this Mutinynet web wallet](https://mutinynetdev.sgn.space/).
- **Everything locally:** `apps/e2e/run.sh` brings up a regtest network
  with hubs, swap providers (which run the Lightning node) and wallets in
  Docker.

Found a bug? [Open an issue](https://github.com/lichenbtc-org/licash/issues/new/choose).
Security problems go privately, see [SECURITY.md](SECURITY.md).

## Learn more

- [The paper](paper/licash.pdf): the protocol, its security and privacy.
- [Protocol summary](docs/protocol.md): the state machines and what each
  step checks.
- [Protocol specification](docs/spec/README.md): the bytes on the wire and
  on Bitcoin, to write your own wallet, hub or service.
- [FAQ](docs/faq.md): costs, timing, what the hub sees, what happens when a
  contract ends.
- Components: [Wallet CLI](apps/wallet-cli/README.md) ·
  [Android app](apps/mobile/android/README.md) ·
  [Desktop app](docs/desktop.md) · [Web wallet](docs/web.md) (test
  networks) ·
  [Hub](apps/hub/README.md) · [Swap provider](apps/swaps/README.md) ·
  [NWC bridge](apps/bridge/README.md) ·
  [Observatory](apps/observatory/README.md) · [Proving](docs/sp1.md) ·
  [Contracts on regtest](regtest/README.md)
- Build and test: `cargo test --locked`, and
  `cargo test --locked --manifest-path apps/Cargo.toml` for the apps.
  Run `prek install` to get the Git hooks, which run CI's fmt, lockfile,
  clippy and rustdoc checks (`scripts/check`), see [AGENTS.md](AGENTS.md).

## Community

- Telegram group: <https://t.me/+IGGbPEownwg1NjE0>

## License

MIT, see [LICENSE](LICENSE).

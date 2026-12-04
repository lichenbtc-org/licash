# Releases

Licash is in public beta on Mutinynet and signet. A beta is a tag `beta-<n>`
on a commit of `main` whose CI passed; `main` itself changes every day and
breaks formats often.

## What a beta is

Pushing the tag runs CI on it again, and once every job passes it publishes:

- the services' images, tagged `beta-<n>` as well as `sha-<commit>`:
  `ghcr.io/lichenbtc-org/licash-<image>:beta-<n>` (hub, its standby, its
  prover, wallet, swaps, observatory, bridge);
- the Android app, `licash-beta-<n>.apk` with its `SHA256SUMS`, on a
  prerelease of its own, `beta-<n>`. It is made once and never replaced, so
  every beta's app stays downloadable. Its version is `beta-<n>` (code
  `n + 1`), so it installs over the main build and over the beta before.

The rolling `main-build` prerelease and the `main` images go on as before.
No image is tagged `latest`.

## Compatibility

Within a beta nothing changes: wallets, hubs, swap providers, bridges and
observatories of one beta work together, and a deployment runs one beta's
images (`LICASH_TAG=beta-<n>`, [deploy.md](deploy.md)). A change that
breaks them, such as a store or note format, a contract's terms or graph,
or the API between them, waits for the next beta.

Across betas there is no promise. A hub of a newer beta may quote
contracts a wallet of the one before refuses, and its stores refuse an
earlier layout by name rather than migrate it ([Upgrading](hub.md#upgrading)).
Contracts opened under a beta keep their terms and program until they end.
The README names the beta the public Mutinynet hubs run.

## Cutting a beta

1. Pick a commit of `main` whose CI passed, and update the README's `Try it`
   to name `beta-<n>` (that commit's CI must pass too).
2. Tag it and push the tag:

   ```sh
   git tag -a beta-<n> -m "Licash beta <n>" <commit>
   git push origin beta-<n>
   ```

3. Once the tag's CI has published, move the public deployments to
   `LICASH_TAG=beta-<n>` (hub before standby), and say in the release's
   notes what changed for testers.

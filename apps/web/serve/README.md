# Licash web wallet server

`licash-web-serve` serves the static web wallet bundle and generates `/config.json`
with public defaults for the wallet. It supports Unix hosts.

```sh
licash-web-serve --root apps/ui/dist/web --listen 127.0.0.1:8080 \
  --network signet --hub https://hub.example --provider https://swap.example
```

`--root DIR` and `--listen ADDR` are required. The optional `--network` accepts
`mutinynet`, `signet`, or `regtest`. Repeat `--hub URL` and `--provider URL` for
multiple HTTP or HTTPS defaults. The wallet advertises these as defaults and
lets users select their own endpoints. Repeat `--relay URL` (`ws://` or
`wss://`) for Nostr relays to look for announced hubs and providers on,
listed as `relays` in `/config.json` when given. `--chain URL` names the
Esplora API the wallet reads Bitcoin from instead of its network's default
(`chain` in `/config.json`); it is trusted for the chain and must send
`access-control-allow-origin: *`. Use `--connect SRC` once per
additional CSP source, such as `http://127.0.0.1:8340` or
`ws://127.0.0.1:8080` for local testing; `connect-src` allows `https:`,
`wss:`, `http://*.onion` and `ws://*.onion` already.
`LICASH_WEB_ROOT`, `LICASH_WEB_LISTEN`, `LICASH_WEB_NETWORK`, `LICASH_WEB_CHAIN`, `LICASH_WEB_ONION`,
and `LICASH_WEB_HSTS` are environment equivalents.

Point `--root` at a dedicated, trusted bundle directory containing `index.html`.
The server accepts GET and HEAD for flat asset names. It excludes dotfiles,
symlinks, and directories. Responses use `Cache-Control: no-cache` so browsers
revalidate their copies.

Files are compressed as they go (brotli or gzip, as the client takes them). A
build can write the copies beforehand, better compressed and not recomputed:
`bun run precompress.ts DIR` writes `NAME.br` and `NAME.gz` beside each wasm,
js, css, html, json, svg and web manifest file of the bundle (the image's
Dockerfile does). A client that takes `br` (else `gzip`, by its weights in
`Accept-Encoding`) gets the copy with the file's `Content-Type`,
`Content-Encoding` and `Vary: Accept-Encoding`, and a tag of its own; any other
gets the file. A copy older than its file, or not a regular file in the bundle,
is not used, so replacing a file without making its copies again serves the
file. A request with a `Range` is answered as ever, never with a copy, and the
copies cannot be asked for by name. Do not put them in the GitHub Pages bundle:
Pages compresses its files itself and cannot serve a `.br`. Assets have ETags and Last-Modified timestamps.
Publish updates by atomically replacing individual files, or restart the server
when switching the whole directory.

The CSP limits script and worker execution to this origin, permits WebAssembly,
and blocks unlisted connection destinations. The wallet supports arbitrary HTTPS
hubs and providers, HTTP onion endpoints and `wss:` or onion relays, so those destinations remain
available to any code that runs in the wallet. Trusted Types reduces DOM injection
risk in supporting browsers. `frame-ancestors` and `X-Frame-Options` prevent
framing and clickjacking. COOP isolates the wallet from cross-origin openers,
and CORP limits cross-origin use of its assets. The other headers prevent MIME
sniffing, suppress referrer disclosure, and disable unnecessary device APIs.

For regular browsers, bind on loopback or a private network behind a TLS reverse
proxy. Preserve the server's response headers and enable `--hsts` on a dedicated
host that is ready to require HTTPS for two years. A compromised bundle or origin
can compromise the wallet. Keep the release and its hosting credentials trusted.

For Tor Browser, map the onion service to the local listener, for example with
`HiddenServicePort 80 127.0.0.1:8080`. On the public HTTPS deployment, set
`--onion http://<address>.onion` to advertise the onion service at the same path.
Hub and provider origins still need CORS permission for cross-origin browser
requests. An onion-only endpoint requires a browser with Tor access.

Build the container from the repository root with
`docker build -f apps/web/serve/Dockerfile -t licash-web-serve .`.
It serves `/srv/licash-web` on port 8080 by default.

# Design

How every Licash app looks and speaks: the Android app, the desktop app
and web wallet, the wallet CLI,
and the operators' commands and dashboards. Read this before changing what
a person sees. The apps differ in medium, not in manners.

## Principles

1. **What they care about, first.** A wallet holder cares how much they
   have, how much of it is protected, what a payment costs and when it
   arrives. An operator cares whether the service is healthy, what it
   earned and what needs them. Lead with that; everything else waits.
2. **Little text.** A screen or an output says one thing. Prefer a number,
   a word or a short phrase to a sentence; never a paragraph where a label
   does.
3. **Details on request.** Explanations sit behind an (i), a sheet, a fold
   or a flag (`--json`, advanced mode, a detail page). Nothing is
   removed: it is one tap or one flag away, never in the way.
4. **Plain words.** No ids, hashes, block heights, notes or providers
   unless asked for (advanced mode, `--json`, a detail view); ppm only
   where a percent cannot be read: a rate below 0.01% is `3 ppm`, on
   every screen (see Amounts).
   Times are spans (`about 2 hours`, `in 3 days`), not heights. Amounts
   are `12,345 sat`, digits grouped, the unit always said.
5. **Risk is never hidden.** What is not protected, what is on credit,
   what failed, what a test network's contract is worth (`Test only:
   protects nothing`), and what cannot be undone are always said, in
   words and not by color alone. Folding never hides them.
6. **One look.** The same thing looks and is named the same everywhere:
   one way to show a fact, a row, a state, a failure, a confirmation.
   Reuse the shared parts rather than restyling one screen.
7. **One obvious action.** Each screen has one main thing to do, in the
   primary color; a second, if any, is quieter beside or under it. What
   destroys is red and confirmed.
8. **Calm states.** Loading, empty and failed states are designed: a word
   for what is happening, nothing for what is empty unless it helps, and
   for a failure what failed (a title), why (a line) and what to do.
9. **A fee says what it is of.** Wherever a cost is shown, its share of
   the amount it is charged on is shown beside it: `12 sat · 0.24%` in
   the app, `10,000 + 12 sat (0.12%)` in a terminal. Two significant
   digits (`0.24%`, `1.2%`, `5%`, `12%`), ppm below 0.01% (`3 ppm`,
   `<1 ppm`), nothing for no fee (the word `None` says it). A contract's
   price is a share of what it covers, and is itemized before it is paid: the hub's
   opening fee, its interest by the year on the part it funds (and on
   hers), her reserve, hers and counted in the balance but held until the
   contract ends (said in words and its own color, never color alone),
   and her part, which is the rest of her coin and issued back to her: a
   coin is spent whole, and no change comes back from it. A fee known only as terms (`1 sat + 0.5%`, or
   `1 sat + 0.01% + 0.1 sat a note` at a hub that charges for the notes a
   payment makes) stays terms; a limit stays a limit (`Up to 21 sat ·
   0.21%`). Operator views retain their existing percentage precision
   (two decimals below 1%, otherwise one), but never round a nonzero fee
   to `0.00%`.
10. **Every tap answers.** The control tapped reacts at once, busy where
    it is or by changing the view, and cannot be tapped again while its
    work lasts. A wait says what is happening and, once it passes a few
    seconds, how long it has lasted. A sheet that starts work stays open
    on it until it ends, and shows the reason if it fails: never closed
    onto silence. Work that goes on without the owner (a contract being
    opened, a close in the background) shows where it stands on the page
    it belongs to. An outcome is seen and felt: a short haptic for done
    and another for failed, and a tick for a switch; not for every tap.
    Progress the owner waited for (a step of setting up, money in) is
    also drawn: a check in a ring (`Cheer`), once, small, beside the
    words that say it.
11. **A first run is pages, not sheets.** Setting a wallet up is one
    screen for each step with nothing else on it, so that nothing behind
    it looks like more to do. Sheets are for what is read and left.

## Amounts

One way to say an amount and a rate on every screen of the apps; the
CLI says rates and shares the same way, in its terminal form (rule 9).

- **Rates.** One formatter: a percent to two significant digits (`0.5%`,
  `1.2%`), ppm where a percent cannot be read, below 0.01% (`3 ppm`),
  never `<0.01%`. A fee's share of an amount follows it (`<1 ppm` for
  less than one). Operator views keep their own precision.
- **Fraction.** In a value slot (a `Line`, an `Entry` value, a figure,
  Home's balance) the decimals of an amount alone are drawn smaller and,
  where the slot's color is not already the quiet one, in
  `onSurfaceVariant` (4.5:1 on its background), so whole sat and their
  parts tell apart. It is still one text, read whole. An amount inside a
  sentence stays plain.
- **Compared amounts.** Amounts read against each other (the parts of a
  fee and its total, the lines of one card) all show three decimals when
  any has a fraction (`12.500`, `2.000`), so their lengths compare. A lone
  amount shows a fraction only when it has one (`89,508.5 sat`,
  `55,000 sat`). `msatGroup` says a list of them.
- **A fee's bar** is as wide as the fee alone, not the amount (its share
  of the amount is on the row). Its parts are told apart by who gets
  them, in colors that differ in light and dark: the hub (primary green),
  a swap or payout provider (violet), the Bitcoin network (amber, as
  onchain); each legend row has a swatch of its color. The blue of a
  reserve and the amber of onchain keep their meaning elsewhere.
- **A contract's money is a flow picture** (`ContractFlowPicture`, Android
  `ui/ContractFlow.kt`, web `contract-flow.tsx`): two columns of bars of one
  scale, curves between. On the left what goes in, "You send" and, once the
  hub has quoted, "The hub adds"; on the right where it goes: "To spend now"
  (primary green), "Back when it ends" (the reserve's blue), "Hub fee" (its
  fee and interest, rose, the color of a cost), "Network fee" (amber, only when something is left over)
  and "Room to receive" (the hub's violet, fed by "The hub adds"). The hub's
  reserve is not known before a contract opens, so it is never drawn; a first
  deposit shows her side only and says that interest comes off "To spend
  now". Amounts under the labels, bars never thinner than can be seen.
  A fee and a reserve are told apart by these colors wherever both are
  drawn (the fee's bar has no reserve).
- **One screen shows a contract's terms** (`Choosing`, web `ChooseSheet`),
  whatever opens it: Home, a coin's sheet, Send, the Move chooser and a
  hub's page all show the same rows, flow picture and buttons (`protect`,
  `pay-with-notes`, `cash-out-first`). What differs is only what the caller
  passes: a way to pay with notes, to decline, to cash out. A second sheet
  for "the same terms" is a bug. What follows paying with notes (the swap
  provider's fee, and Pay) is another step, `PaidSheet`, not a variant of
  the terms. Hubs no longer send fixed terms, so a quote with no range
  has no sheet: it is said to be unavailable.
- **More** under a fee lists its terms as lines that add up to the total:
  base fee, rate times amount, notes times their fee, rounding. When they
  would not add up, it is not shown.

## Words

| Say | Not |
| --- | --- |
| Balance | Notes, holdings |
| Protected, Not protected, for the state | Covered by a contract, on credit (said only inside the (i)) |
| Contract, for what protects notes: Open a contract, Close contract, Protected by contracts | Vault (said only in the tour's gold analogy), recovery contract, protection (Technical details and advanced mode aside) |
| Setting up, Confirming, Protecting / Live, Ending, Ended, Failed | Opening, funding, asserting |
| How long a contract is of use, as `N left · renew by Dec 12` while it protects, `Reserve back around Dec 12` once ending, `Renew by Dec 12.` before it opens | Protects until, Ends by itself in, Open the app before (those, with their blocks, only in advanced mode) |
| Hub, named by its host | URL, keyset, mint |
| Arrives in about 20 min | 2 blocks deep, confirmations |
| Fee, Total | Base + ppm (but `3 ppm` below 0.01%, as every rate), margin |
| Onchain, over Lightning, in Licash, for where money is or goes | On Bitcoin, On-chain, L1, LN |
| Bitcoin, for the network the app catches up with, its fees and the money itself | Onchain for those |
| Couldn't pay, Can't send onchain, Can't send yet (a contract to renew first) | Error, failed (alone) |
| Protected amount, for how much a contract covers | Size, cap |
| One block is enough | Confirmations (how deep is under Details) |
| Address, Licash address, for what a wallet is paid at | Code, payment code (the CLI and the protocol keep `code`) |
| Tokens, ecash tokens, in the tour | Claims |

Core error reasons pass through `explain()` and `plain()` (Android,
`Format.kt`): a sentence, amounts grouped, swap providers unnamed.

## Android

Jetpack Compose; the shared parts are in `ui/Parts.kt` and the colors and
type in `ui/Theme.kt`. Use them; do not restyle a screen on its own.

- **Layout.** A screen is a `TopBar` (back, title, an (i) at most), then
  its subject: a big amount (`Figures` on Home, `Heading` elsewhere), then
  `Group`s of rows, then its buttons.
- **Rows.** `Entry` for something to open or a value (a chevron when it
  opens), `Line` for a fact, `Toggle` for on or off (off, its switch is
  drawn in `onSurfaceVariant`, never a hairline gray that reads as
  disabled). A glyph on a tile
  only on a list's first page (Settings), and then on every row of it.
  A row that destroys is red text, no glyph.
- **Fees** are a `Line` with `share = share(fee, of)` (`Format.kt`), the
  share quieter after the amount, its own `tag-share`; in a sentence or
  an offer, `feeOf(fee, of)` (`12 sat · 0.24%`).
- **Group** cards of 20 dp corners; a title only when the page's title
  does not say it already.
- **Buttons.** `BigButton`: one primary (green), a quiet one in the same
  green tint, `danger` red for what cannot be undone. Small buttons are
  `FilledTonalButton`, which the theme tints the same.
- **Sheets** (`Sheet`, open whole) for what is read and left or one
  choice made: an (i)'s meaning, fees, a confirmation, a move. A screen
  for what is worked in: sending, receiving. No `AlertDialog`.
- **Explanations** behind `Info`, an (i) opening a sheet of one `Say`.
  `More` folds what few ask for, under a word.
- **Outcomes** of paying (`Outcome` in `ui/Send.kt`): a glyph in a disc
  (check, spinner, (i), warning), a title, a line, its buttons. Done,
  under way, a question and a failure all look alike.
- **States** in a glyph and a word (`Pill`, `Step`), never by color alone;
  progress as a bar or a timeline of steps.
- **Waiting.** `BigButton(busy = true)` makes a button its own wait: a
  spinner and its label, not tappable. `Waited` says the seconds. A sheet
  doing work is not `dismissable` unless the work goes on without it, and
  closes itself once the work is done.
- **Haptics** only through `Feel` (`ui/Feel.kt`): `confirm` and `reject`
  for outcomes (`Outcome` does both by itself) and a switch's tick
  (`Toggle` does it). Never on every tap, never alone: a haptic repeats
  what the screen says in words.
- **Announcing.** An outcome's title is a polite live region, so a screen
  reader says it. Not the seconds of a wait: they change too often.
- **Advanced mode** (`ui.developer`) adds the technical: blocks, notes,
  providers, ids, the light client's settings, the log. Basic mode never
  shows them.
- **One next step.** Home suggests at most one thing to do, as a card
  (`StepCard`, `ui/NextStep.kt`): a title, a line and its button. The
  rest of the screen stays the balance, its gauge and Receive and Send.
- **Pictures** are drawn in Compose (`ui/Drawings.kt`), the same shapes in
  both themes: flat in dark, outlined in light. No raster images.
- **Tests read tags.** Every view the end-to-end test reads or taps has a
  `testTag` (sheets set `testTagsAsResourceId`); change a tag only with
  `apps/e2e/tests/app.rs`.

## Desktop and web

One view (`apps/ui`, Preact and TypeScript) for the desktop app and the
web wallet, following the Android app's manners in a browser.

- **One view, told what the wallet can do.** Screens ask the core's
  capabilities (Tor, Bitcoin onchain, kept on disk, a password, swap
  providers to manage), never which shell they run in. What a wallet
  cannot do there is left out, not shown disabled.
- **The same layout and words** as Android: a top bar, the subject, groups
  of rows, then one primary button; `12,345 sat`; "Balance", "Hub",
  "Licash address". Danger in red text, asking for what is undone to be
  typed (`erase`) where nothing brings it back.
- **A warning is a `Notice`, not red text.** What she must know before
  going on (a wallet not saved, a browser that may delete it, a contract
  only watched while open) is a warning glyph in the error color, a short
  title and a line in the page's own colors, more behind an (i). Red text
  is for what failed and what destroys.
- **Say where the money lives.** A wallet not kept on disk says "Not
  saved" on Welcome and Home until it is closed. A payment handed over
  rather than delivered says so, with the text to hand over.
- **No HTML from data.** Text is set as text, never as markup: the web
  page's policy (Trusted Types) refuses anything else, and the desktop's
  view is the same code.
- **Tests read `data-testid`s**; change one only with the tests that read
  it (`apps/ui/test`, the web end-to-end test).

## Terminal

The wallet CLI (`licash-wallet`), the hub and swap services
(`licash-hub`, `licash-swaps`) and their dashboards.

- **Output is for a person by default, `--json` for a program.** Human
  output may change; JSON, payment artifacts on stdout, exit codes (75
  for pending, 1 for errors) and the texts tests pin may not without
  changing their consumers in the same commit.
- **Lead with the answer.** A command prints its result first, in a line
   or a short aligned table: `12,345 sat` before how it was reached.
- **Summary first, literally.** `balance` does not list hubs; service
  `status` does not list transactions or internal note counts. `--details`
  reveals them (swaps also accepts `--swaps N`). Pending funds, losses,
  uncounted funds and delivery failures stay visible in the summary.
  Payment delivery to a mailbox, or kept at the hub, is not receipt by
  the recipient: only their acknowledgment through the hub is. Fee
  bounds are labeled `up to`, not presented as the exact price paid.
- **Aligned key-value lines** (`label  value`), labels in plain words,
  values right where they line up; amounts grouped with their unit
  (`10,000 + 12 sat` for an amount and its fee); fees as sat and a
  percentage (`1 sat + 0.1%`), in ppm where a percent cannot be read,
  below 0.01% (`1 ppm + 0.1 sat a note`); times as spans or UTC dates
  (`2026-11-15 13:05`), heights only where they are the deadline, labeled
  `block`; ids shortened (`a1b2c3d4…`) and only where they are needed to
  act on something.
- **Errors** are `error: what failed: why` on stderr, one line, with what
  to do when known. Progress and logs go to stderr too, never mixed into
   the result.
- **Diagnostics are requested, not endured.** Wallet dependency logs are
  off unless `--log` or `RUST_LOG` is set. Interactive payments say what
  they are doing before the network wait; redirected and JSON output has
  no progress decoration. Services retain warnings and concise lifecycle
  logs; raw configuration is debug detail, recoverable relay errors do not
  flood normal output. `--log json` retains structured service logging.
- **Color** only on a terminal, never carrying meaning alone: green for
  done or healthy, yellow for attention, red for failure, dim for
  secondary detail.
- **States** in a glyph and a word: `✓` healthy or done, `!` attention,
  `✗` failing, `–` idle. What needs attention is listed first.
- **Nothing cut.** Text too long for its place wraps under itself, or
  says less as a whole (a comparison dropped, a legend without its
  totals, `+2 more`, a title ending at a word in `…`): never a word cut
   in half.
  A table that cannot fit its columns becomes wrapped, labeled records.
  Never crop a number to fit: `1,010 sat` must not become `010 sat`.
  Scrolling still moves by record; wide terminals keep aligned columns.
- **Dashboards**: the overview page first (the few numbers that matter,
  then health beside one chart, then what happened), detail on the
  following pages, each chart on one page only; one accent color, one
  style of card, chart and table; empty and stale states said in words
  or left blank; no heights in the header; the key bar always at the
  bottom, `?` for the rest.

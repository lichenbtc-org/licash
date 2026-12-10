package org.licash.wallet.ui

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import org.licash.core.ContractFit
import org.licash.core.ContractQuote
import org.licash.core.ContractRange
import org.licash.core.DepositCoin
import org.licash.core.Holding
import org.licash.core.contractCapAtLeast
import org.licash.core.contractFee
import org.licash.core.contractFit
import org.licash.core.contractMaxCap
import org.licash.core.contractPrice
import org.licash.wallet.Chosen
import org.licash.wallet.Engine
import org.licash.wallet.exitTint
import org.licash.wallet.exitWarning
import org.licash.wallet.sat
import kotlin.math.roundToLong

/** The coins of `q` a contract within its hub's range takes whole: none if none does, or it has no range. */
internal fun fitting(q: ContractQuote): List<DepositCoin> {
    val range = q.range ?: return emptyList()
    return q.coins.filter { fitOf(q, range, q.suggestedBlocks, it) != null }
}

/**
 * The protection offered for what was paid on Bitcoin ([org.licash.wallet.Ui.offer]),
 * in a sheet ([Offered]). None if no coin is taken whole by a contract
 * within its hub's range. Opened for one `coin` (`txid:vout`, from its
 * sheet) it is not unasked, so it is only closed, never declined.
 */
@Composable
internal fun OfferSheet(
    engine: Engine,
    q: ContractQuote,
    coin: String? = null,
    toHub: ((String) -> Unit)? = null,
    dismiss: () -> Unit,
) {
    if (fitting(q).isEmpty()) return
    Sheet("Open a contract with it", dismiss) { Offered(engine, q, done = dismiss, coin = coin, toHub = toHub) }
}

/**
 * The protection offered for what was paid on Bitcoin, as [Choosing], in
 * a sheet or on a page: a coin on Bitcoin added to the balance, protected,
 * once accepted, or declined so it is not offered unasked again; `done`
 * either way. `verb` names accepting it. Once accepted, `toHub` (if given)
 * is told the hub, to show its page, where the contract's progress is.
 */
@Composable
internal fun Offered(
    engine: Engine,
    q: ContractQuote,
    verb: String = "Add",
    coin: String? = null,
    toHub: ((String) -> Unit)? = null,
    done: () -> Unit,
) {
    val range = q.range ?: return
    val ui by engine.ui.collectAsState()
    var holding by remember(q.hub) { mutableStateOf<Holding?>(null) }
    LaunchedEffect(q.hub, ui.balance) {
        engine.holdings().onSuccess { all -> holding = all.find { sameHub(it.hub, q.hub) } }
    }
    Choosing(
        q,
        range,
        fitting(q),
        hubCover(q.hub, holding, ui.contracts, emptyList()),
        hub = engine.called(q.hub),
        verb = verb,
        intent = intentOf(engine.prefs.intent),
        chooseIntent = { engine.prefs.intent = it.name },
        open = { chosen, price ->
            done()
            engine.openContract(q.hub, price, chosen)
            toHub?.invoke(q.hub)
        },
        initial = coin,
        decline = if (coin != null) null else {
            {
                engine.declineOffer(q)
                done()
            }
        },
    )
}

/**
 * The contract within `range` over `blocks` that `coin` pays for whole
 * ([contractFit]), of `least` sat at least: none if none takes the coin.
 * The coin is spent whole, the price and the rest of it her part, issued
 * back to her as notes; the rest of the cap, what she asks past her part,
 * is the hub's. Of no `least`, her part only, the hub adding no more than
 * makes a cap.
 */
internal fun fitAt(q: ContractQuote, range: ContractRange, blocks: UInt, coin: DepositCoin, least: ULong = 0uL): ContractFit? =
    contractFit(range, blocks, coin.value, least, 0uL, q.dust, q.denominations, q.fundedNotes)

/**
 * What protection is for, which sizes it at first: to pay, the smallest
 * contract that takes the coin (her part only, but for the hub's least);
 * to pay and receive, twice what she puts in and holds at the hub (`halves`
 * of it, in halves); or to receive, the most the coin pays for (`halves`
 * none), the hub funding most of it. The hub funds the room beyond her
 * part, at its interest.
 */
internal enum class Intent(val label: String, val says: String, val halves: ULong?) {
    PAY("Pay", "Covers what you put in. Costs the least.", 0uL),
    BOTH("Both", "Twice what you put in, so you can receive too.", 4uL),
    RECEIVE("Receive", "As much as this coin can pay for, to receive the most.", null),
}

/**
 * What an `intent` says under its choice, of the contract it sizes: `cap`
 * sat, `funded` of it hers. To pay, when the hub's least contract (`least`
 * sat) is more than her part, said so instead of that it covers only it.
 */
internal fun intentSays(intent: Intent, cap: ULong, funded: ULong, least: ULong): String =
    if (intent == Intent.PAY && cap <= least && funded < cap) "Smallest contract here: ${sat(cap)}" else intent.says

/**
 * The intent the owner last chose, kept only once she taps one: [Intent.PAY]
 * if none, the hub funding as little as it can. Kept by an older app, `FITS`
 * (her part only) and `PAY` (room for what she put in) are both to pay now.
 */
internal fun intentOf(saved: String?): Intent = Intent.entries.find { it.name == saved } ?: Intent.PAY

/**
 * The cap asked at least of a coin of `coin` sat, with `missing` sat at its
 * hub not protected yet, for `intent`: [Intent.halves] of both, or of none
 * the `most` the coin pays for ([contractMaxCap]).
 */
internal fun intentLeast(coin: ULong, missing: ULong, intent: Intent, most: ULong): ULong =
    intent.halves?.let { (coin + missing) * it / 2uL } ?: most

/**
 * The contract offered of a coin, `fit` of a least cap (as [fitAt]), with
 * `least` sat asked: of that cap, else of the largest the hub allows for
 * the coin (`most`, [contractMaxCap]), else of her part only.
 */
internal fun fitFor(least: ULong, most: ULong, fit: (least: ULong) -> ContractFit?): ContractFit? =
    fit(least) ?: fit(minOf(least, most)) ?: fit(0uL)

/**
 * The contract offered at first of a coin of `coin` sat, with `missing`
 * sat at its hub not protected yet, for `intent` ([intentLeast], [fitFor]).
 */
internal fun intentFit(coin: ULong, missing: ULong, intent: Intent, most: ULong, fit: (least: ULong) -> ContractFit?): ContractFit? =
    fitFor(intentLeast(coin, missing, intent, most), most, fit)

/** The contract that takes `coin` whole of her part only, if one does. */
internal fun fitOf(q: ContractQuote, range: ContractRange, blocks: UInt, coin: DepositCoin): ContractFit? =
    fitAt(q, range, blocks, coin)

/**
 * The cap asked at `value` of a slider from `low` to `high`: in steps of
 * 1,000 sat but at its ends, any she likes between.
 */
internal fun capAt(value: Float, low: ULong, high: ULong): ULong {
    if (high <= low) return low
    val at = value.toDouble().coerceIn(low.toDouble(), high.toDouble())
    val rounded = (at / CAP_STEP).roundToLong().toULong() * CAP_STEP.toULong()
    return rounded.coerceIn(low, high)
}

/** The steps of [capAt], in sat. */
private const val CAP_STEP = 1_000.0

/** How many caps a slider from `low` to `high` stops at: its ends and each 1,000 sat between. */
internal fun capPositions(low: ULong, high: ULong): Int {
    if (high <= low) return 1
    val step = CAP_STEP.toULong()
    return 2 + ((high - 1uL) / step - low / step).toInt()
}

/** Whether there is a cap to choose: at least 3 positions, else the suggested one is all there is. */
internal fun capChoosable(low: ULong, high: ULong): Boolean = capPositions(low, high) >= 3

/** What to cash out to herself to protect what she holds at a hub: a coin of `coin` sat opening `cap`, `funded` of it hers. */
internal data class CashOutFirst(val cap: ULong, val coin: ULong, val funded: ULong)

/**
 * What is left at a hub of what a coin cashed out of it to protect it
 * takes, for the cash-out's own fees, from `missing` sat: a hundredth and
 * 5,000 sat, more than a provider and miners ask. What is left is covered
 * all the same: the size rounds up.
 */
internal fun cashOutRoom(missing: ULong): ULong = minOf(missing, missing / 100uL + 5_000uL)

/**
 * With no coin on Bitcoin that pays for it, the coin to cash out to herself
 * first to protect the `missing` sat at a hub not protected yet, of her
 * own: those sat but for the cash-out's fees ([cashOutRoom]), the cost and
 * reserve paid from them and the rest her part, issued back, in the
 * contract of her part (`fit` of a coin at a least cap, as [contractFit]),
 * the hub adding what makes a cap of `least` sat at least, as a coin she
 * holds is sized at first ([Intent.PAY]). The price paid from what she
 * holds, the rest is covered. At least what the smallest takes,
 * [FIXED_PART] hers; at most what the `largest` cap takes, all hers. None
 * with nothing missing, or if no contract takes it.
 */
internal fun cashOutOwn(
    least: ULong,
    largest: ULong,
    missing: ULong,
    price: (cap: ULong, funded: ULong) -> ULong,
    fit: (coin: ULong, least: ULong) -> ContractFit?,
): CashOutFirst? {
    if (missing == 0uL || largest < least) return null
    val own = missing - cashOutRoom(missing)
    // A hub's prices of the least cap past those of the largest: none.
    val low = price(least, FIXED_PART) + FIXED_PART
    val high = price(largest, largest) + largest
    if (low > high) return null
    val coin = own.coerceIn(low, high)
    return fit(coin, least)?.let { CashOutFirst(it.cap, coin, it.funded) }
}

/**
 * The coin to cash out to herself first to protect the `missing` sat at a
 * hub not protected yet, mostly of the hub's funds: one paying the price of
 * a cap of `asked` sat at least (`capAtLeast`, as [contractCapAtLeast];
 * else the `largest`) and [FIXED_PART], her part, the hub funding the rest.
 * If a contract of that cap does not take it whole (`fit` of a coin at a
 * least cap, as [contractFit]), as a hub bounding the cap by the coin
 * refuses, the `least`. None with nothing missing.
 */
internal fun cashOutAt(
    least: ULong,
    largest: ULong,
    missing: ULong,
    price: (cap: ULong, funded: ULong) -> ULong,
    capAtLeast: (sat: ULong) -> ULong?,
    asked: ULong,
    fit: (coin: ULong, least: ULong) -> ContractFit?,
): CashOutFirst? {
    if (missing == 0uL || largest < least) return null
    val wanted = capAtLeast(asked) ?: largest
    return listOf(wanted, least).distinct().firstNotNullOfOrNull { cap ->
        val coin = price(cap, FIXED_PART) + FIXED_PART
        fit(coin, cap)?.takeIf { it.cap == cap }?.let { CashOutFirst(cap, coin, it.funded) }
    }
}

/**
 * A hub's contracts over some blocks, as the core prices and fits them
 * ([termsOf]): apart, to size one without the core in tests.
 */
internal interface Terms {
    /** The contract a coin of `coin` sat pays for whole, of `least` sat at least ([contractFit]). */
    fun fit(coin: ULong, least: ULong): ContractFit?

    /** What a cap of `cap` sat costs, `funded` of it hers, the reserve with it ([contractPrice]). */
    fun price(cap: ULong, funded: ULong): ULong

    /** The smallest cap of `sat` at least ([contractCapAtLeast]). */
    fun capAtLeast(sat: ULong): ULong?

    /** The largest cap a coin of `coin` sat pays for ([contractMaxCap]). */
    fun maxCap(coin: ULong): ULong?
}

/** The [Terms] of `range` over `blocks`, as `q` quotes them. */
internal fun termsOf(q: ContractQuote, range: ContractRange, blocks: UInt): Terms = object : Terms {
    override fun fit(coin: ULong, least: ULong) =
        contractFit(range, blocks, coin, least, 0uL, q.dust, q.denominations, q.fundedNotes)

    override fun price(cap: ULong, funded: ULong) = contractPrice(range, cap, blocks, funded)
    override fun capAtLeast(sat: ULong) = contractCapAtLeast(range, sat)
    override fun maxCap(coin: ULong) = contractMaxCap(range, coin)
}

/**
 * A contract sized, and the coin paying it whole: `coin`, one held on
 * Bitcoin, or none for one of `value` sat to be bought with her balance at
 * the hub first. It covers up to `cap`, `funded` of it hers, back into her
 * balance; she may slide its cover from `low` to `high`.
 */
internal data class Sized(
    val coin: DepositCoin?,
    val value: ULong,
    val cap: ULong,
    val funded: ULong,
    val low: ULong,
    val high: ULong,
) {
    /** Paid for with her balance: a coin bought first. */
    val bought: Boolean get() = coin == null

    /**
     * What `now` at the hub is once it opens: a coin bought out of what is
     * held there, her part back. Bought with nothing missing, it renews
     * what is protected there ([sized] `renewing`): it covers that amount
     * again, in place of what protects it now, not on top of it.
     */
    fun after(now: HubCover): HubCover {
        if (!bought) return coverAfter(now, cap, funded)
        val left = now.copy(held = now.held - minOf(now.held, value))
        val renewal = now.missing == 0uL && now.covered > 0uL
        return coverAfter(if (renewal) left.copy(covered = 0uL, caps = 0uL) else left, cap, funded)
    }
}

/**
 * The contract offered, sized the same way whatever pays it, for `intent`
 * unless she `asked` a cover herself. Paid by `coin`, held on Bitcoin, if
 * one fits ([intentFit], [fitFor]). Else, if she `buys` one with her
 * balance, the `missing` sat at the hub not protected yet: the coin of
 * [cashOutOwn], all of it hers but its price, its cover sized as for a
 * coin; or, using `less` of her balance or once that fits none, the coin
 * of [cashOutAt], the price and a small part, the hub funding the rest
 * of the same cover. With nothing missing, `renewing` sat protected there
 * is what a coin bought would protect again. None if nothing pays one.
 */
internal fun sized(
    terms: Terms,
    least: ULong,
    largest: ULong,
    coin: DepositCoin?,
    missing: ULong,
    buys: Boolean,
    intent: Intent,
    asked: ULong?,
    less: Boolean,
    renewing: ULong = 0uL,
): Sized? {
    // From her part's own cover to the largest a coin of `value` pays.
    fun sized(c: DepositCoin?, value: ULong, own: ULong, fit: ContractFit): Sized {
        val most = terms.maxCap(value) ?: least
        return Sized(c, value, fit.cap, fit.funded, own, maxOf(own, minOf(most, largest)))
    }
    if (coin != null) {
        val own = terms.fit(coin.value, 0uL) ?: return null
        val most = terms.maxCap(coin.value) ?: least
        val at = { l: ULong -> terms.fit(coin.value, l) }
        val fit = asked?.let { fitFor(it, most, at) } ?: intentFit(coin.value, missing, intent, most, at)
        return fit?.let { sized(coin, coin.value, own.cap, it) }
    }
    if (!buys) return null
    // What she puts in is what the hub holds of hers not protected yet,
    // or with none, what its contracts protect now, to open again.
    val moved = if (missing > 0uL) missing else renewing
    val wanted = asked ?: intentLeast(0uL, moved, intent, largest)
    val own = cashOutOwn(least, largest, moved, terms::price, terms::fit)?.let { o ->
        val most = terms.maxCap(o.coin) ?: least
        val asks = asked ?: intentLeast(0uL, moved, intent, most)
        fitFor(asks, most) { terms.fit(o.coin, it) }?.let { sized(null, o.coin, o.cap, it) }
    }
    if (own != null && !less) return own
    // Less of hers, the same cover.
    val first = cashOutAt(least, largest, moved, terms::price, terms::capAtLeast, own?.cap ?: wanted, terms::fit)
        ?: return null
    return Sized(null, first.coin, first.cap, first.funded, least, maxOf(least, largest))
}

/** Paying for a contract with her balance refused, of a coin of `coin` sat: `why`, said under it while asked of that coin. */
internal data class Refused(val coin: ULong, val why: String)

/**
 * How long, at most, her money takes to come back onchain should the hub
 * go silent: its windows as the hub chose them, tinted from quiet past a
 * week to the error color at two, and said why past two ([exitTint],
 * [exitWarning]). A contract of any of them opens all the same.
 */
@Composable
internal fun ExitLine(blocks: UInt) {
    val colors = MaterialTheme.colorScheme
    val blockSecs = LocalBlockSeconds.current
    val tint = exitTint(blocks, blockSecs)
    Row(verticalAlignment = Alignment.CenterVertically) {
        Line(
            "If the hub goes silent",
            "recovered onchain within ${span(blocks.toLong(), blockSecs)}",
            Modifier.weight(1f),
            tag = "contract-exit",
            valueColor = lerp(colors.onSurfaceVariant, colors.error, tint),
        )
        Info("If the hub goes silent", EXIT_MEANS)
    }
    exitWarning(blocks, blockSecs)?.let {
        Text(
            it,
            modifier = Modifier.padding(bottom = 8.dp).testTag("contract-exit-warning"),
            style = MaterialTheme.typography.bodySmall,
            color = colors.error,
        )
    }
}

/** What the time to come back onchain is, behind its (i). */
internal const val EXIT_MEANS =
    "Should the hub stop answering, your wallet claims your money onchain. Each hub chooses how " +
        "long it gets to respond and prove its side: longer suits a hub that may be down a while, " +
        "shorter brings your money back sooner. This is the most it can take, counted from your claim."

/**
 * Protection of terms chosen within what its hub allows, in a sheet: see
 * [Choosing].
 */
@Composable
internal fun ChooseSheet(
    q: ContractQuote,
    range: ContractRange,
    coins: List<DepositCoin>,
    cover: HubCover,
    open: (Chosen, price: ULong) -> Unit,
    dismiss: () -> Unit,
    // The hub, as named to her ([called]).
    hub: String,
    title: String = "Protect at $hub",
    verb: String = "Protect",
    decline: (() -> Unit)? = null,
    payWithNotes: ((cap: ULong, blocks: UInt, coin: ULong) -> Unit)? = null,
    cashOut: ((ULong) -> Unit)? = null,
    intent: Intent = Intent.PAY,
    chooseIntent: (Intent) -> Unit = {},
    asking: Boolean = false,
    refused: Refused? = null,
    receiveOnchain: (() -> Unit)? = null,
) {
    Sheet(title, dismiss) {
        Choosing(
            q, range, coins, cover, open, hub, verb, decline, payWithNotes, cashOut, intent, chooseIntent,
            asking, refused, receiveOnchain = receiveOnchain,
        )
    }
}

/**
 * Protection of terms chosen within what its hub allows, as rows of the
 * column it is in, a sheet's or a page's, laid out the same whatever pays
 * it ([sized]): a coin held on Bitcoin, the smallest that fits at first, or
 * else one bought with her balance at the hub (`payWithNotes`), also to
 * open again what is protected there already. First what is protected at
 * the hub once it opens (`cover`, the hub's now, with it), then what it is
 * for, which sizes it, then what it covers, how long, what it costs and
 * the coin that pays it as a picture of where it goes ([ContractFlowPicture]), with the
 * part the hub funds. Under More, how long and how much exactly, how long
 * her money takes back should the hub go silent (in sight if long), and
 * with no coin, using less of her balance or cashing out to herself by hand
 * instead. One button pays it. Offered unasked, it can be declined. With
 * nothing to pay it, `receiveOnchain` is offered.
 */
@Composable
internal fun Choosing(
    q: ContractQuote,
    range: ContractRange,
    coins: List<DepositCoin>,
    cover: HubCover,
    open: (Chosen, price: ULong) -> Unit,
    // The hub, as named to her ([called]).
    hub: String,
    verb: String = "Protect",
    decline: (() -> Unit)? = null,
    // With no coin paying it: one paid for with her balance, of so large a cover over so many blocks, a coin of so many sat at least.
    payWithNotes: ((cap: ULong, blocks: UInt, coin: ULong) -> Unit)? = null,
    // With no coin paying it: cashing out a coin of so many sat to herself first, to pay it.
    cashOut: ((ULong) -> Unit)? = null,
    // What it is mostly for, sizing it at first, and where her choice is kept.
    intent: Intent = Intent.PAY,
    chooseIntent: (Intent) -> Unit = {},
    // Paying with her balance: asked, and refused if it was.
    asking: Boolean = false,
    refused: Refused? = null,
    // The coin (`txid:vout`) paying it at first, if she came with one in mind: the smallest that fits otherwise.
    initial: String? = null,
    // With nothing to pay it: to receive bitcoin onchain, which does.
    receiveOnchain: (() -> Unit)? = null,
) {
    val colors = MaterialTheme.colorScheme
    val download = android.text.format.Formatter.formatShortFileSize(LocalContext.current, q.download.toLong())
    val blockSecs = LocalBlockSeconds.current
    var blocks by remember(q) { mutableStateOf(q.suggestedBlocks.coerceIn(range.minBlocks, range.maxBlocks)) }
    // The coins a contract of her part takes whole, the smallest first: it
    // at first, or once the one chosen is not.
    val payers = coins.filter { fitAt(q, range, blocks, it) != null }.sortedBy { it.value }
    var chosenCoin by remember(q) { mutableStateOf(initial?.let { o -> coins.find { it.outpoint == o } }) }
    val coin = chosenCoin?.takeIf { it in payers } ?: payers.firstOrNull()
    // The cover asked, past her part the hub's at its interest: as she
    // chose it, else as her intent sizes it.
    var chosenCap by remember(q) { mutableStateOf<ULong?>(null) }
    var picked by remember(q) { mutableStateOf(intent) }
    // With no coin: as little of her balance moved as the hub lets.
    var less by remember(q) { mutableStateOf(false) }
    val terms = termsOf(q, range, blocks)
    val size = { asLess: Boolean ->
        sized(
            terms, range.minCap, range.maxCap, coin, cover.missing, payWithNotes != null, picked, chosenCap, asLess,
            cover.covered,
        )
    }
    val s = size(less)
    // Of use to her only until it is to be renewed, well before it ends.
    val protectsFor = if (blocks > q.lostBlocks) blocks - q.lostBlocks else 0u
    val warned = exitWarning(q.exitBlocks, blockSecs) != null
    if (s == null) {
        Text(
            if (coins.isEmpty()) NO_COIN else NO_FIT,
            modifier = Modifier.padding(vertical = 8.dp).testTag("contract-problem"),
            style = MaterialTheme.typography.bodyLarge,
            color = colors.onSurfaceVariant,
        )
        receiveOnchain?.let {
            TextButton(onClick = it, modifier = Modifier.testTag("receive-onchain")) { Text("Receive bitcoin onchain") }
        }
        Line("Lasts", span(protectsFor.toLong(), blockSecs), tag = "quote-for")
        if (warned) ExitLine(q.exitBlocks)
        More(modifier = Modifier.testTag("contract-more")) {
            Lasting(blocks, range, q.lostBlocks) { blocks = it }
            if (!warned) ExitLine(q.exitBlocks)
        }
        Worth(q.mock)
        decline?.let {
            Spacer(Modifier.height(8.dp))
            BigButton("Not now", Modifier.fillMaxWidth().testTag("decline-offer"), quiet = true, onClick = it)
        }
        return
    }
    // What the hub is paid: its fee and interest, then the reserve, hers.
    val price = contractPrice(range, s.cap, blocks, s.funded)
    val fee = contractFee(range, s.cap, blocks, s.funded)
    val cost = fee.cost()
    val after = s.after(cover)
    CoverBar(after, Modifier.padding(top = 4.dp, bottom = 6.dp))
    after.says?.let {
        Text(
            "At $hub then: ${it.replaceFirstChar { c -> c.lowercase() }}",
            modifier = Modifier.padding(bottom = 8.dp).testTag("contract-after"),
            style = MaterialTheme.typography.bodySmall,
            color = colors.onSurfaceVariant,
        )
    }
    // Its size, after what it costs: at first her part only; larger, by
    // what it is for or as much as she likes under More, the hub funds
    // more of it, room to be paid more at its interest.
    if (capChoosable(s.low, s.high)) {
        Text("What is it for?", modifier = Modifier.padding(top = 4.dp), style = MaterialTheme.typography.bodyLarge)
        Segmented(
            Intent.entries.map { it.label },
            picked.ordinal,
            Modifier.fillMaxWidth().padding(vertical = 8.dp).testTag("contract-intent"),
        ) {
            picked = Intent.entries[it]
            chosenCap = null
            chooseIntent(picked)
        }
        Text(
            if (chosenCap == null) intentSays(picked, s.cap, s.funded, range.minCap) else "$PROTECTED_AMOUNT chosen under More.",
            modifier = Modifier.padding(bottom = 4.dp).testTag("intent-says"),
            style = MaterialTheme.typography.bodySmall,
            color = colors.onSurfaceVariant,
        )
    }
    Line("Covers up to", sat(s.cap), tag = "quote-cap")
    Line("Lasts", span(protectsFor.toLong(), blockSecs), tag = "quote-for")
    Line("Cost", sat(cost), tag = "quote-price")
    Line(
        if (s.bought) "From your balance" else "Paid with",
        if (s.bought) sat(s.value) else "${sat(s.value)} onchain",
        tag = "contract-paid-with",
    )
    ContractFlowPicture(offerFlow(s.value, cost, range.reserve, s.funded, s.cap - s.funded))
    if (warned) ExitLine(q.exitBlocks)
    More(modifier = Modifier.testTag("contract-more")) {
        Lasting(blocks, range, q.lostBlocks) { blocks = it }
        if (capChoosable(s.low, s.high)) {
            Sliding(PROTECTED_AMOUNT, sat(s.cap), "contract-cap-value")
            Slider(
                value = s.cap.coerceIn(s.low, s.high).toFloat(),
                onValueChange = { chosenCap = capAt(it, s.low, s.high) },
                valueRange = s.low.toFloat()..s.high.toFloat(),
                modifier = Modifier.testTag("contract-cap"),
            )
        }
        // With no coin: less of her balance moved, the hub funding nearly
        // all of the same cover at its interest; or a coin cashed out by hand.
        if (s.bought) {
            Toggle("Use less of your balance", less, sub = USE_LESS) { less = it }
            cashOut?.let { out ->
                TextButton(onClick = { out(s.value) }, modifier = Modifier.testTag("cash-out-first")) {
                    Text("Cash out ${sat(s.value)} to yourself instead")
                }
            }
        }
        if (payers.size > 1) {
            Text("Paid with", modifier = Modifier.padding(top = 8.dp), style = MaterialTheme.typography.bodyLarge)
            Row(Modifier.horizontalScroll(rememberScrollState())) {
                for (c in payers) {
                    FilterChip(
                        selected = c == coin,
                        onClick = { chosenCoin = c },
                        label = { Text(sat(c.value)) },
                        modifier = Modifier.padding(end = 8.dp).testTag("contract-coin"),
                    )
                }
            }
        }
        if (!warned) ExitLine(q.exitBlocks)
        Line("Takes", "$SETUP_TAKES · $download")
    }
    val now = System.currentTimeMillis() / 1000
    Text(
        duty(day(now + protectsFor.toLong() * blockSecs.toLong(), now)),
        modifier = Modifier.padding(vertical = 8.dp).testTag("contract-duty"),
        style = MaterialTheme.typography.bodySmall,
        color = colors.onSurfaceVariant,
    )
    Worth(q.mock)
    // Paying with her balance refused for this coin: why, and what else to try.
    refused?.takeIf { s.bought && it.coin == s.value }?.let { r ->
        Text(
            "$BOUGHT_BY ${r.why}",
            modifier = Modifier.padding(vertical = 8.dp).testTag("contract-problem"),
            style = MaterialTheme.typography.bodyMedium,
            color = colors.error,
        )
        val smaller = if (less) null else size(true)?.takeIf { it.value < s.value }
        if (smaller != null) {
            TextButton(onClick = { less = true }, modifier = Modifier.testTag("contract-less")) {
                Text("Move out only ${sat(smaller.value)} instead")
            }
        } else {
            Say(RECEIVE_INSTEAD)
        }
    }
    Spacer(Modifier.height(8.dp))
    if (s.bought) {
        payWithNotes?.let { pay ->
            BigButton(
                if (asking) "Asking…" else "$verb for ${sat(cost)}",
                Modifier.fillMaxWidth().testTag("pay-with-notes"),
                busy = asking,
            ) { pay(s.cap, blocks, s.value) }
        }
    } else {
        BigButton("$verb for ${sat(cost)}", Modifier.fillMaxWidth().testTag("protect")) {
            s.coin?.let { open(Chosen(s.cap, blocks, it.outpoint), price) }
        }
    }
    decline?.let {
        Spacer(Modifier.height(8.dp))
        BigButton("Not now", Modifier.fillMaxWidth().testTag("decline-offer"), quiet = true, onClick = it)
    }
}

/** A slider's label with what it is set to beside it. */
@Composable
private fun Sliding(label: String, value: String, tag: String) {
    Row(Modifier.fillMaxWidth().padding(top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
        Text(
            value,
            modifier = Modifier.testTag(tag),
            style = MaterialTheme.typography.bodyLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/**
 * How long a contract lasts, chosen on a slider in whole days within
 * `range`, if it allows more than one, with how long it is of use (`lost`
 * blocks of it are not: it is renewed by then) and the day that ends beside it.
 */
@Composable
private fun Lasting(blocks: UInt, range: ContractRange, lost: UInt, choose: (UInt) -> Unit) {
    if (range.maxBlocks <= range.minBlocks) return
    val blockSecs = LocalBlockSeconds.current
    val protects = (if (blocks > lost) blocks - lost else 0u).toLong()
    val now = System.currentTimeMillis() / 1000
    Sliding("How long", "${span(protects, blockSecs)}, until ${day(now + protects * blockSecs.toLong(), now)}", "contract-blocks-value")
    Slider(
        value = blocks.toFloat(),
        onValueChange = { choose(blocksAt(it, range.minBlocks, range.maxBlocks, blocksPerDay(blockSecs))) },
        valueRange = range.minBlocks.toFloat()..range.maxBlocks.toFloat(),
        modifier = Modifier.testTag("contract-blocks"),
    )
}

/** What a protection's size is called where it is chosen: the most it protects. */
internal const val PROTECTED_AMOUNT = "Protected amount"

/** Using less of her balance to protect it, with no coin: under its switch. */
internal const val USE_LESS = "The same contract, moving out only the cost, the reserve and 1,000 sat. " +
    "The hub funds nearly all of it and charges interest on it, so it costs more."

/** Before why paying with her balance was refused: what it needed. */
internal const val BOUGHT_BY = "A swap provider turns your balance into the onchain coin that pays for this."

/** Said once paying with her balance is refused and nothing smaller is: what else pays. */
internal const val RECEIVE_INSTEAD = "Or receive bitcoin onchain, then protect with it."

/** Said when a hub quotes no range of terms to choose within: the wallet opens contracts of terms chosen only. */
internal const val NO_RANGE = "This hub does not let the terms of a contract be chosen, which is how this wallet opens one."

/** Why no coin pays for a contract, none held. */
internal const val NO_COIN = "A contract is paid from bitcoin you hold onchain, and there is none to pay it yet. " +
    "Receive some onchain, then open it."

/** Why no coin pays for a contract: each is spent whole, so short of the price or beyond what the largest takes. */
internal const val NO_FIT = "No contract of this hub takes a coin of yours whole: each is short of the price, " +
    "or beyond what the largest contract takes."

/** What protection asks of its owner, said before it is paid for: the day to renew by, `by`. */
internal fun duty(by: String): String = "Renew by $by."

/** The blocks at `value` of a slider from `least` to `most`, in whole days (`perDay` blocks) but at its ends. */
internal fun blocksAt(value: Float, least: UInt, most: UInt, perDay: UInt): UInt {
    val day = perDay.toLong().coerceAtLeast(1L)
    val days = (value / day).roundToLong().coerceAtLeast(0L) * day
    return days.coerceAtMost(UInt.MAX_VALUE.toLong()).toUInt().coerceIn(least, most)
}

/** Blocks in a day on a network whose blocks take `blockSecs` seconds. */
internal fun blocksPerDay(blockSecs: UInt): UInt = (86_400u / blockSecs.coerceAtLeast(1u)).coerceAtLeast(1u)

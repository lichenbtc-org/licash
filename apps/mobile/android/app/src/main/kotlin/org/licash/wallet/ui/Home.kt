package org.licash.wallet.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import org.licash.core.Activity
import org.licash.core.Holding
import org.licash.core.SendableCoin
import org.licash.wallet.Engine
import org.licash.wallet.Ui
import org.licash.wallet.behind
import org.licash.wallet.sat

/**
 * Home, at a glance: what is available in Licash, how much of it contracts
 * cover, the bitcoin held onchain beside it, and what is going on, if
 * anything; to receive and to send. The rest is a tap away: where the money
 * is behind the balance, the Onchain page behind its row, the history behind
 * Activity, or a swipe up. Of a wallet with a hub: before, it is set up
 * ([Setup]), which `setup` goes back to, with why if sent. Send, with
 * nothing to send ([canSend]), is grayed and says so there.
 */
@Composable
fun Home(
    engine: Engine,
    ui: Ui,
    receive: () -> Unit,
    send: () -> Unit,
    settings: () -> Unit,
    money: (at: String?) -> Unit,
    // A hub's page, its protection asked for at once.
    protect: (hub: String) -> Unit,
    history: () -> Unit,
    open: (Activity) -> Unit,
    setup: (why: String?) -> Unit,
) {
    // A swipe up opens the history, wherever it starts: what the middle,
    // which scrolls, leaves of one, and one over the rest.
    val up by rememberUpdatedState(history)
    // Payments waiting for this wallet to accept, if any: read from what it keeps, the hubs asked once in a while.
    val receipts = rememberReceiptFeed(engine, poll = true)
    val far = with(LocalDensity.current) { 64.dp.toPx() }
    val pull = remember(far) {
        object : NestedScrollConnection {
            var dragged = 0f

            override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset {
                if (source == NestedScrollSource.UserInput) dragged += available.y
                return Offset.Zero
            }

            override suspend fun onPreFling(available: Velocity): Velocity {
                if (dragged < -far) up()
                dragged = 0f
                return Velocity.Zero
            }
        }
    }
    Column(
        Modifier.fillMaxSize().padding(horizontal = 24.dp).nestedScroll(pull).pointerInput(far) {
            var dragged = 0f
            detectVerticalDragGestures(
                onDragStart = { dragged = 0f },
                onDragEnd = { if (dragged < -far) up() },
            ) { _, by -> dragged += by }
        },
    ) {
        Row(Modifier.fillMaxWidth().padding(top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Wordmark()
            Spacer(Modifier.width(10.dp))
            NetworkChip(ui.network)
            Connections(engine, ui)
            Spacer(Modifier.weight(1f))
            IconButton(onClick = settings) { Icon(Icons.Default.Settings, contentDescription = "Settings") }
        }
        // In the middle of what is left, scrolling on short screens and with
        // large fonts; pulled down, it looks for payments now.
        PullToLook(engine, Modifier.fillMaxWidth().weight(1f)) {
            Column(
                Modifier.fillMaxSize().verticalScroll(rememberScrollState()),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                Total(ui, open = { money(null) }, onchain = { money(ON_BITCOIN) })
                Going(ui, money, history, open)
                IncomingReview(engine, receipts)
                // One thing to do next, if any: a first vault guided.
                Suggested(engine, ui, money, protect, open) { setup(null) }
                FirstCatchUp(engine, ui)
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            BigButton("Receive", Modifier.weight(1f).testTag("receive"), onClick = receive)
            // Grayed with nothing to send, but still taking a tap: it says what is missing, where it is got.
            val able = canSend(ui)
            BigButton(
                "Send",
                Modifier.weight(1f).alpha(if (able) 1f else GRAYED).testTag("send")
                    .semantics { if (!able) stateDescription = NOTHING_TO_SEND },
            ) { if (able) send() else setup(NOTHING_TO_SEND) }
        }
        Column(
            Modifier.fillMaxWidth().padding(top = 8.dp, bottom = 8.dp).clip(RoundedCornerShape(16.dp))
                .clickable(onClick = history).padding(vertical = 8.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Icon(
                Icons.Default.KeyboardArrowUp,
                contentDescription = null,
                Modifier.size(20.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(
                "Activity",
                modifier = Modifier.testTag("activity"),
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

/** A new wallet's first catching up, while it is ([firstCatchingUp]): each step, as it goes. */
@Composable
internal fun FirstCatchUp(engine: Engine, ui: Ui) {
    if (!firstCatchingUp(ui)) return
    Spacer(Modifier.height(16.dp))
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp))
            .background(MaterialTheme.colorScheme.surfaceContainer).padding(horizontal = 16.dp, vertical = 8.dp),
    ) {
        CatchingUp(engine, ui)
        Text(
            leaveSays(notificationsOn()),
            modifier = Modifier.padding(bottom = 8.dp),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** How faint what is grayed but still taps is drawn: as what is disabled. */
private const val GRAYED = 0.38f

/**
 * What is available in Licash, or [headline] while none is, and how much of
 * it contracts cover: both open where it is. Bitcoin onchain, if any, is a row of its own, opening the
 * Onchain page.
 */
@Composable
private fun Total(ui: Ui, open: () -> Unit, onchain: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    val onlyBitcoin = protection(ui.balance).onchainOnly
    val headline = headline(ui.balance)
    val figure = headline.figure
    Row(
        Modifier.clip(RoundedCornerShape(16.dp)).clickable(onClick = open).padding(horizontal = 8.dp),
        verticalAlignment = Alignment.Bottom,
    ) {
        // Smaller once long, to stay on one line.
        val size = when {
            figure.length <= 9 -> 56
            figure.length <= 11 -> 46
            else -> 36
        }
        Text(
            withFraction(figure, 0.5.em, colors.onSurfaceVariant),
            modifier = Modifier.testTag("balance"),
            style = Figures.copy(fontSize = size.sp),
            maxLines = 1,
        )
        Text(
            " sat",
            modifier = Modifier.padding(bottom = 8.dp),
            style = MaterialTheme.typography.titleMedium,
            color = colors.onSurfaceVariant,
        )
    }
    headline.label?.let { label ->
        Text(
            label,
            modifier = Modifier.testTag("balance-label"),
            style = MaterialTheme.typography.labelLarge,
            color = colors.onSurfaceVariant,
        )
    }
    homeProtection(ui.balance, ui.opening != null)?.let { VaultGauge(it, open) }
    if (!onlyBitcoin && ui.balance.onchain > 0uL) {
        Row(
            Modifier.padding(top = 8.dp).clip(RoundedCornerShape(12.dp)).clickable(onClick = onchain)
                .padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(Glyphs.bitcoin, contentDescription = null, Modifier.size(16.dp), tint = colors.onSurfaceVariant)
            Spacer(Modifier.width(6.dp))
            Text(
                "${sat(ui.balance.onchain)} onchain",
                modifier = Modifier.testTag("onchain-balance"),
                style = MaterialTheme.typography.labelLarge,
                color = colors.onSurfaceVariant,
            )
        }
    }
}

/** What is going on, in a line: see [glance]. */
@Composable
private fun Going(ui: Ui, money: (String?) -> Unit, history: () -> Unit, open: (Activity) -> Unit) {
    val going = glance(ui, System.currentTimeMillis() / 1000) ?: return
    var why by remember { mutableStateOf<String?>(null) }
    Spacer(Modifier.height(8.dp))
    Pill(
        icon = Icons.Default.Warning,
        text = going.text,
        busy = going !is Glance.Behind,
        tag = "status",
        onClick = when (going) {
            is Glance.One -> ({ open(going.activity) })
            is Glance.Many -> history
            is Glance.Protecting -> ({ money(going.hub) })
            is Glance.Returning -> ({ money(ON_BITCOIN) })
            is Glance.Behind -> ({ why = going.reason })
        },
    )
    why?.let { Sheet("Not up to date", dismiss = { why = null }) { Say(it) } }
}

/**
 * The one step Home suggests ([nextStep]), as a card opening it: back to
 * setting up a first vault (`setup`), where it stands; its offer for
 * bitcoin arrived; that bitcoin to move in when too little for one; the
 * recovery words of a wallet made here; a vault to renew; what a hub holds
 * beyond its vaults.
 */
@Composable
private fun Suggested(engine: Engine, ui: Ui, money: (String?) -> Unit, protect: (String) -> Unit, open: (Activity) -> Unit, setup: () -> Unit) {
    var holdings by remember { mutableStateOf<List<Holding>>(emptyList()) }
    LaunchedEffect(ui.balance, ui.contracts, ui.hubs) { engine.holdings().onSuccess { holdings = it } }
    var sheet by remember { mutableStateOf<Next?>(null) }
    // The coins to move in, as its card's button asks: the chooser of where and how ([MoveCoinSheet]).
    var coins by remember { mutableStateOf<List<SendableCoin>>(emptyList()) }
    var moving by remember { mutableStateOf(false) }
    LaunchedEffect(ui.balance, ui.history) { engine.sendableCoins().onSuccess { coins = it } }
    // Before any step is looked for: once the coin moves, its card goes, and the sheet must stay to open the move.
    if (moving) {
        MoveCoinSheet(engine, ui, coins, dismiss = { moving = false }, toHub = money) {
            moving = false
            open(it)
        }
    }
    // Likewise: the words shown clear their own step (the card goes), and the sheet must stay until it is closed.
    LaunchedEffect(ui.offer == null) { if (ui.offer == null && sheet == Next.Confirm) sheet = null }
    when (sheet) {
        Next.Confirm -> ui.offer?.let { q -> OfferSheet(engine, q, toHub = money) { sheet = null } }
        Next.Backup, Next.Wordless -> Phrase(engine) { sheet = null }
        is Next.Urgent -> Sheet(EXITS_TITLE, dismiss = { sheet = null }) { ExitConsentEntry(engine, contracts = true, title = false) }
        else -> {}
    }
    val unprotected = holdings.firstNotNullOfOrNull { h ->
        val cover = hubCover(h.hub, h, ui.contracts, emptyList())
        val terms = ui.hubs.find { sameHub(it.url, h.hub) }
        Next.Protect(h.hub, cover.missing, first = !hasVault(ui.contracts)).takeIf { suggestProtecting(cover, terms, engine.prefs.unprotectedDismissed(h.hub)) }
    }
    // The guide asked for, over once its vault ended before it was said ready: then forgotten.
    val due = setupDue(ui)
    LaunchedEffect(ui.guideSince, due) { if (ui.guideSince != null && !due) engine.guide(null) }
    // What the live vaults have room for is moved to Licash, not given a contract: no offer is said for it.
    val room = liveRoom(ui.contracts, holdings)
    val offered = ui.offer != null && (ui.offerDeclined || !roomFor(ui.balance, room))
    val wordless by produceState(false) { value = engine.wordless() }
    val next = nextStep(
        ui,
        guided = due,
        onBitcoin = waiting(ui.balance, offered = offered, opening = ui.opening != null, looked = ui.offerLooked == ui.balance.onchain),
        backupDue = engine.prefs.wordsDue,
        unprotected = unprotected,
        room = room,
        wordless = wordless,
    ) ?: return
    if (next == Next.Fund) {
        val at = stage(ui)
        StepCard(setupWords(at, behind(ui)), Glyphs.vault, "setup-card", progress = openingProgress(ui, at), onClick = setup)
        return
    }
    val hub = when (next) {
        is Next.Urgent -> next.hub?.let { name(it) }.orEmpty()
        is Next.Renew -> name(next.hub)
        is Next.Protect -> name(next.hub)
        else -> ""
    }
    val words = stepWords(next, hub, LocalBlockSeconds.current) ?: return
    val (icon, tag) = when (next) {
        is Next.Urgent -> Icons.Default.Warning to "urgent"
        Next.Confirm -> Glyphs.vault to "offer"
        is Next.OnBitcoin -> Glyphs.bitcoin to "waiting"
        Next.Backup -> Glyphs.key to "backup-due"
        Next.Wordless -> Glyphs.key to "wordless"
        is Next.Renew -> Glyphs.shield to "renew"
        is Next.Protect -> Glyphs.shieldOff to "unprotected"
        is Next.Onchain -> Glyphs.bitcoin to "held-onchain"
        Next.Fund -> return
    }
    val act: () -> Unit = {
        when (next) {
            // Its coin to move, here; else its page lists what is onchain.
            is Next.OnBitcoin -> if (coins.isEmpty()) money(ON_BITCOIN) else moving = true
            // Allowed here; anything else is done on its hub's page.
            is Next.Urgent -> if (next.need == Need.CONSENT) sheet = next else money(next.hub)
            is Next.Renew -> money(next.hub)
            is Next.Protect -> protect(next.hub)
            is Next.Onchain -> money(ON_BITCOIN)
            else -> sheet = next
        }
    }
    if (asRow(next)) StepRow(words, tag, act) else StepCard(words, icon, tag, onClick = act)
}

package org.licash.wallet

import android.Manifest
import android.content.ContentResolver
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedContentTransitionScope
import androidx.compose.animation.ContentTransform
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import org.licash.core.Activity
import org.licash.core.ContractState
import org.licash.core.blockSeconds
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.licash.wallet.ui.ActivityDetails
import org.licash.wallet.ui.Bearers
import org.licash.wallet.ui.EmptyWallet
import org.licash.wallet.ui.HubRestoreSheet
import org.licash.wallet.ui.FundingStage
import org.licash.wallet.ui.History
import org.licash.wallet.ui.Home
import org.licash.wallet.ui.LocalBlockSeconds
import org.licash.wallet.ui.LocalDeveloper
import org.licash.wallet.ui.LicashTheme
import org.licash.wallet.ui.Money
import org.licash.wallet.ui.NotifyWhy
import org.licash.wallet.ui.Onboarding
import org.licash.wallet.ui.Receive
import org.licash.wallet.ui.ReceivedBanner
import org.licash.wallet.ui.Send
import org.licash.wallet.ui.Settings
import org.licash.wallet.ui.Setup
import org.licash.wallet.ui.SetupNav
import org.licash.wallet.ui.StatsScreen
import org.licash.wallet.ui.VAULT_ON
import org.licash.wallet.ui.VaultReady
import org.licash.wallet.ui.Way
import org.licash.wallet.ui.Wordmark
import org.licash.wallet.ui.guidedVault
import org.licash.wallet.ui.rememberFeel
import org.licash.wallet.ui.setupDue
import org.licash.wallet.ui.settingUp
import org.licash.wallet.ui.stage
import org.licash.wallet.ui.startsAtHome
import org.licash.wallet.ui.turnedOn

/** How long money in is said from the top, in ms. */
private const val RECEIVED_MS = 3200L

internal sealed interface Screen {
    data object Home : Screen
    /** Receiving, opened on `tab` if it is given and open: Onchain, from a hub page asking for an address. */
    data class Receive(val tab: Way? = null) : Screen

    /**
     * Sending, or with `cashOut`, a hub, paying notes there out: all of
     * them, or as much as chosen, `amount` suggested.
     */
    data class Send(
        val link: String?,
        val cashOut: String? = null,
        val from: Screen = Home,
        /** The address of this wallet's that `link` pays, if it does. */
        val own: String? = null,
        val amount: ULong? = null,
        /** Only a bearer note to take, scanned or pasted. */
        val bearerOnly: Boolean = false,
    ) : Screen
    data object Settings : Screen
    data object Hubs : Screen

    /** A bearer note waiting, opened from `from`: its code, to hand over, and taking it back. `id` is its id. */
    data class Bearers(val from: Screen, val id: String) : Screen
    data class Empty(val from: Money) : Screen

    /**
     * Where the money is, opened from `from`: all of it, or `at` one
     * place, a hub's URL or what is on Bitcoin. `direct`: opened at that place
     * from Home or setting up, so back goes to `from`, not by the balance.
     */
    data class Money(
        val from: Screen = Home,
        val at: String? = null,
        val protect: Boolean = false,
        val direct: Boolean = false,
    ) : Screen

    /** The history: what came in and went out. */
    data object History : Screen

    /** What the history came to: counts, fees and times, by period. */
    data object Stats : Screen

    /** One line of the history, opened from `from`. */
    data class Details(val activity: Activity, val from: Screen = History) : Screen

    /** A vault opened without the guide, `id`, just turned on: said once. */
    data class VaultOn(val id: String) : Screen
}

/** Whether `screen` is paying or being paid: not left unasked for a vault turned on, said there in a line. */
private fun busy(screen: Screen): Boolean = screen is Screen.Send || screen is Screen.Receive

/** The screen back goes to from `screen`. */
internal fun parent(screen: Screen): Screen = when (screen) {
    is Screen.Send -> screen.from
    is Screen.Money -> if (screen.at != null && !screen.direct) screen.copy(at = null, protect = false) else screen.from
    is Screen.Details -> screen.from
    is Screen.Bearers -> screen.from
    is Screen.Empty -> screen.from
    Screen.Stats -> Screen.History
    else -> Screen.Home
}

/** How deep in the app `screen` is: Home, a page of it, what a page opens. */
private fun depth(screen: Screen): Int = when (screen) {
    Screen.Home -> 0
    is Screen.Details, Screen.Stats, is Screen.Bearers, is Screen.Empty -> 2
    is Screen.Send -> if (screen.from is Screen.Money) 2 else 1
    else -> 1
}

/**
 * How one screen gives way to another: a fade, and a short slide the way
 * it goes, deeper from the right and back from the left. The system's
 * setting for animations scales it, or ends it.
 */
private fun AnimatedContentTransitionScope<Screen>.moving(): ContentTransform {
    val way = if (depth(targetState) >= depth(initialState)) 1 else -1
    return (fadeIn(tween(210, delayMillis = 70)) + slideInHorizontally(tween(280)) { it / 14 * way }) togetherWith
        (fadeOut(tween(70)) + slideOutHorizontally(tween(280)) { -it / 14 * way })
}

/**
 * What a tap on `event`, said from the top over `screen`, opens: its line
 * of the history, back to `screen` after; the history for money in of
 * several lines; nothing else.
 */
private fun opened(event: Event, screen: Screen): Screen? = when {
    event.activity != null -> Screen.Details(event.activity, from = screen)
    event.received != null -> Screen.History
    else -> null
}

/** Whether `event` is said from the top with a check: money in, or a line under way done. */
internal fun cheered(event: Event): Boolean = event.received != null || event.settled == true

class MainActivity : ComponentActivity() {
    /**
     * A `bitcoin:` link the app was opened with, or a payment handed over
     * in a file, not yet shown.
     */
    private var link by mutableStateOf<String?>(null)

    /** What a file opened with the app holds, if no payment: to say. */
    private var notice by mutableStateOf<String?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        take(intent)
        val engine = (application as LicashApp).engine
        setContent {
            LicashTheme { App(engine, link, { link = null }, notice) { notice = null } }
        }
    }

    override fun onStart() {
        super.onStart()
        if ((application as LicashApp).lock.asks()) startActivity(Intent(this, LockActivity::class.java))
    }

    override fun onResume() {
        super.onResume()
        // Nothing of it seen before the lock covers it.
        window.decorView.alpha = if ((application as LicashApp).lock.closed()) 0f else 1f
    }

    override fun onPause() {
        super.onPause()
        // Locked, the recent apps do not show what it held either.
        if (Build.VERSION.SDK_INT >= 33) setRecentsScreenshotEnabled(!(application as LicashApp).engine.prefs.appLock)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        take(intent)
    }

    /** What `intent` opens the app with: a link, or a file read first. */
    private fun take(intent: Intent?) {
        intent ?: return
        val file = fileOf(intent)
        if (file == null) {
            // Any app may send one: extras malformed are none.
            runCatching { linkOf(intent) }.getOrNull()?.let { link = it }
            return
        }
        lifecycleScope.launch {
            val held = withContext(Dispatchers.IO) {
                runCatching { handedAlone(contentResolver, file) }
                    .onFailure { AppLog.warn("reading a file opened", it) }
                    .getOrDefault(Handed.Other)
            }
            when (held) {
                null -> AppLog.warn("a file opened while another is read: left")
                is Handed.Payment -> link = held.json
                Handed.Backup -> notice = BACKUP_OPENED
                Handed.Other -> notice = NOT_LICASH
            }
        }
    }

    private fun linkOf(intent: Intent): String? = when (intent.action) {
        Intent.ACTION_VIEW -> intent.data?.takeIf { it.scheme != ContentResolver.SCHEME_CONTENT }?.toString()
        Intent.ACTION_SEND -> intent.getStringExtra(Intent.EXTRA_TEXT)
        else -> null
    }
}

@Composable
private fun App(engine: Engine, link: String?, linkShown: () -> Unit, notice: String?, noticeShown: () -> Unit) {
    val ui by engine.ui.collectAsStateWithLifecycle()
    var screen by remember { mutableStateOf<Screen>(Screen.Home) }
    val snackbar = remember { SnackbarHostState() }
    // Where setting the wallet up is, in Home's place while due and not left: as the wallet read at the start says.
    val nav = rememberSaveable(ui.loaded, saver = SetupNav.Saver) { SetupNav(left = ui.loaded && startsAtHome(ui)) }
    // Money in, and what was under way done, is felt, and said from the top
    // with a check, a few seconds; what failed felt too, and said in a line
    // at the bottom with the rest.
    val feel = rememberFeel()
    var arrived by remember { mutableStateOf("") }
    var arrivedIn by remember { mutableStateOf(false) }
    // What a tap on it opens: its line of the history, or the history for several.
    var arrivedOpens by remember { mutableStateOf<Screen?>(null) }
    var arrivals by remember { mutableStateOf(0) }
    var arriving by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        engine.events.collect {
            when (cheered(it)) {
                true -> {
                    // Money in on Receive is felt there, as it says it.
                    if (it.received == null || screen !is Screen.Receive) feel.confirm()
                    arrived = it.text
                    arrivedIn = it.received != null
                    arrivedOpens = opened(it, screen)
                    arrivals++
                }
                false -> {
                    if (it.settled == false) feel.reject()
                    launch { snackbar.showSnackbar(it.text) }
                }
            }
        }
    }
    LaunchedEffect(arrivals) {
        if (arrivals == 0) return@LaunchedEffect
        arriving = true
        delay(RECEIVED_MS)
        arriving = false
    }
    // A vault turned on is said at once, from wherever she is but paying
    // or being paid, where a line says it instead: the one guided to in
    // Home's place, though left for it; another on a page of its own.
    val said = { go: () -> Unit ->
        if (busy(screen)) {
            arrived = VAULT_ON
            arrivedIn = false
            arrivedOpens = null
            arrivals++
        } else {
            go()
        }
    }
    val ready = ui.guideSince != null && stage(ui) == FundingStage.READY
    LaunchedEffect(ready, nav) {
        if (!ready) return@LaunchedEffect
        nav.left = false
        said { screen = Screen.Home }
    }
    var states by remember { mutableStateOf<Map<String, ContractState>>(emptyMap()) }
    LaunchedEffect(ui.contracts) {
        val on = turnedOn(states, ui.contracts)
        states = ui.contracts.associate { it.id to it.state }
        if (on != null && guidedVault(ui, ui.guideSince)?.id != on.id) said { screen = Screen.VaultOn(on.id) }
    }
    // Back to setting up, `why` if sent: guided from now, if it was not.
    val setup = { why: String? ->
        val since = !setupDue(ui)
        if (since) engine.guide(System.currentTimeMillis() / 1000)
        nav.enter(why, passing = since)
    }
    // Asked once there is a wallet, before its first catching up, to tell of
    // it and of payments out of sight: Android asks at most twice, then no
    // more once refused.
    val context = LocalContext.current
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        AppLog.info(if (granted) "notifications allowed" else "notifications not allowed")
    }
    val watching = ui.watch != Watch.NONE
    var explaining by remember { mutableStateOf(false) }
    // Not over the first run's pages: once set up, or once something is watched, and said why before the system asks.
    val settled = ui.wallet && !setupDue(ui)
    LaunchedEffect(settled, watching) {
        val missing = Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        if ((settled || watching) && missing) {
            if (engine.prefs.notifyExplained) ask.launch(Manifest.permission.POST_NOTIFICATIONS) else explaining = true
        }
    }
    if (explaining) {
        NotifyWhy(
            allow = {
                engine.prefs.notifyExplained = true
                explaining = false
                ask.launch(Manifest.permission.POST_NOTIFICATIONS)
            },
            later = {
                engine.prefs.notifyExplained = true
                explaining = false
            },
        )
    }
    LaunchedEffect(ui.wallet) {
        if (!ui.wallet) {
            screen = Screen.Home
            nav.reset()
        }
    }
    // Said while it shows, not ended as it is marked shown.
    val saying = rememberCoroutineScope()
    LaunchedEffect(notice) {
        notice?.let {
            saying.launch { snackbar.showSnackbar(it) }
            noticeShown()
        }
    }
    LaunchedEffect(link, ui.wallet) {
        if (link != null && ui.wallet) {
            screen = Screen.Send(link)
            linkShown()
        }
    }
    BackHandler(enabled = screen != Screen.Home) { screen = parent(screen) }
    // Counts of blocks are told in the time of the wallet's network.
    CompositionLocalProvider(LocalBlockSeconds provides blockSeconds(ui.network), LocalDeveloper provides ui.developer) {
        Scaffold(
            containerColor = MaterialTheme.colorScheme.background,
            snackbarHost = { SnackbarHost(snackbar) },
        ) { padding ->
            // Test tags as resource ids, for the end-to-end tests to find.
            // Above the keyboard, as it shows: what a screen asks to type and its button in sight.
            Box(
                Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding).imePadding()
                    .semantics { testTagsAsResourceId = true },
            ) {
                when {
                    !ui.loaded -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                        Wordmark(size = 40)
                    }
                    !ui.wallet -> Onboarding(engine, ui)
                    else -> AnimatedContent(
                        targetState = screen,
                        modifier = Modifier.fillMaxSize(),
                        transitionSpec = { moving() },
                        // A page that only changes what it shows keeps its state, and does not animate.
                        contentKey = { it::class },
                        label = "screen",
                    ) { s ->
                        when (s) {
                            // A wallet not set up yet is, a screen at a time, before its Home.
                            Screen.Home -> Crossfade(settingUp(ui, nav.left), label = "setup") { guided ->
                                if (guided) {
                                    Setup(
                                        engine,
                                        ui,
                                        nav,
                                        settings = { screen = Screen.Settings },
                                        money = { screen = Screen.Money(at = it, direct = it != null) },
                                        protect = { screen = Screen.Money(at = it, protect = true, direct = true) },
                                        open = { screen = Screen.Details(it, Screen.Home) },
                                    )
                                } else {
                                    Home(
                                        engine,
                                        ui,
                                        receive = { screen = Screen.Receive() },
                                        send = { screen = Screen.Send(null) },
                                        settings = { screen = Screen.Settings },
                                        money = { screen = Screen.Money(at = it, direct = it != null) },
                                        protect = { screen = Screen.Money(at = it, protect = true, direct = true) },
                                        history = { screen = Screen.History },
                                        open = { screen = Screen.Details(it, Screen.Home) },
                                        setup = setup,
                                    )
                                }
                            }
                            Screen.History -> History(
                                engine,
                                ui,
                                open = { screen = Screen.Details(it) },
                                bearer = { screen = Screen.Bearers(Screen.History, it) },
                                stats = { screen = Screen.Stats },
                            ) { screen = Screen.Home }
                            Screen.Stats -> StatsScreen(engine, ui) { screen = Screen.History }
                            is Screen.Receive -> Receive(
                                engine,
                                open = { screen = Screen.Details(it, s) },
                                takeFile = { screen = Screen.Send(it, from = s) },
                                takeBearer = { screen = Screen.Send(null, from = s, bearerOnly = true) },
                                initial = s.tab,
                                addHub = { screen = Screen.Hubs },
                            ) { screen = Screen.Home }
                            is Screen.Send -> Send(
                                engine,
                                ui,
                                s.link,
                                s.cashOut,
                                s.own,
                                s.amount,
                                toReceive = { screen = Screen.Receive() },
                                toHub = { screen = Screen.Money(from = s.from, at = it, direct = true) },
                                progress = { screen = Screen.Details(it, s.from) },
                                bearerOnly = s.bearerOnly,
                            ) { screen = s.from }
                            Screen.Settings, Screen.Hubs -> Settings(
                                engine,
                                ui,
                                hubs = s == Screen.Hubs,
                                balance = { screen = Screen.Money(Screen.Settings) },
                                guide = {
                                    engine.guide(System.currentTimeMillis() / 1000)
                                    nav.enter()
                                },
                            ) { screen = Screen.Home }
                            is Screen.Money -> Money(
                                engine,
                                ui,
                                at = s.at,
                                protect = s.protect,
                                direct = s.direct,
                                go = { screen = s.copy(at = it, protect = false, direct = false) },
                                cashOut = { hub, amount -> screen = Screen.Send(null, hub, s, amount = amount) },
                                payOwn = { link, own -> screen = Screen.Send(link, from = s, own = own) },
                                empty = { screen = Screen.Empty(s) },
                                open = { screen = Screen.Details(it, s) },
                                receiveOnchain = { screen = Screen.Receive(Way.BITCOIN) },
                            ) { screen = s.from }
                            is Screen.Empty -> EmptyWallet(
                                engine, ui,
                                money = { screen = Screen.Money(from = s, at = it, direct = true) },
                                send = { screen = Screen.Send(null, from = s) },
                                bearer = { screen = Screen.Bearers(s, it) },
                                activity = { screen = Screen.Details(it, s) },
                                back = { screen = s.from },
                            )
                            is Screen.Details -> ActivityDetails(
                                engine,
                                ui,
                                s.activity,
                                open = { screen = Screen.Details(it, s) },
                                bearers = { id -> screen = Screen.Bearers(s, id) },
                            ) { screen = s.from }
                            is Screen.Bearers -> Bearers(engine, ui, s.id) { screen = s.from }
                            is Screen.VaultOn -> VaultReady(engine, ui, s.id) { screen = Screen.Home }
                        }
                    }
                }
                if (ui.wallet) HubRestoreSheet(engine, ui)
                // Money in not over Receive, which says it itself.
                ReceivedBanner(
                    arriving && ui.wallet && !(arrivedIn && screen is Screen.Receive),
                    arrived,
                    Modifier.align(Alignment.TopCenter),
                    onClick = arrivedOpens?.let { to ->
                        {
                            arriving = false
                            screen = to
                        }
                    },
                )
            }
        }
    }
}

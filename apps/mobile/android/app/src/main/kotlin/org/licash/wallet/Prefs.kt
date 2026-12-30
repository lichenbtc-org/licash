package org.licash.wallet

import android.content.Context
import org.licash.core.Network

/** Marks Tor's earlier default kept for a wallet made before ([Prefs.keepEarlierTor]). */
private const val TOR_OFF_BY_DEFAULT = "tor_off_by_default"

/**
 * What [Prefs.tor] is written as for a wallet of an earlier version, Tor on
 * by default then but on regtest: none once `done` (a wallet made since
 * starts with Tor off), with no wallet here, or Tor `chosen` already. A
 * wallet here that may not open keeps Tor as it had it all the same.
 */
internal fun earlierTor(done: Boolean, walletHere: Boolean, chosen: Boolean, network: Network): Boolean? =
    if (done || !walletHere || chosen) null else network != Network.REGTEST

/**
 * Whether a light client should follow a chain: a wallet is here (opened
 * or not, as on every install before this), or its network was chosen. The
 * default network of a first launch is none of that, and downloads nothing.
 */
internal fun followsChain(walletHere: Boolean, networkChosen: Boolean): Boolean = walletHere || networkChosen

/**
 * The names of the chain directories of networks other than `own`, the
 * network of an open wallet: made for one network for good, it never
 * reads another's, which only a start before the network was chosen, or
 * a wallet deleted since, left behind.
 */
internal fun strayChains(dirs: List<String>, own: String): List<String> =
    dirs.filter { it.startsWith("chain-") && it != "chain-$own" }

/** What the app keeps besides the wallet: settings, mostly for developers. */
class Prefs(context: Context) {
    private val prefs = context.getSharedPreferences("licash", Context.MODE_PRIVATE)

    /** Shows the test networks and the light client's settings. */
    var developer: Boolean
        get() = prefs.getBoolean("developer", false)
        set(on) = prefs.edit().putBoolean("developer", on).apply()

    /**
     * Tapping phones to send (Tap.kt): experimental, off unless turned on.
     * A new key: the earlier "tap_to_pay", which presented the payment code,
     * is no longer read, so its opt-in does not carry over.
     */
    var tapToSend: Boolean
        get() = prefs.getBoolean("tap_to_send", false)
        set(on) = prefs.edit().putBoolean("tap_to_send", on).apply()

    /** The network a new wallet is made for. */
    var network: Network
        get() = runCatching { Network.valueOf(prefs.getString("network", null)!!) }
            .getOrDefault(Network.BITCOIN)
        set(network) = prefs.edit().putString("network", network.name).apply()

    /**
     * Whether the network was ever chosen: by the owner, tapping a test
     * network or making or restoring a wallet. Until then [network] is only
     * the default, and nothing follows its chain.
     */
    val networkChosen: Boolean get() = prefs.contains("network")

    /** The only peers of the light client, comma separated, or none. */
    var peers: String
        get() = prefs.getString("peers", "")!!
        set(peers) = prefs.edit().putString("peers", peers.trim()).apply()

    /** The block-dn server to sync from: "default", a URL, or empty. */
    var cdn: String
        get() = prefs.getString("cdn", "default")!!
        set(cdn) = prefs.edit().putString("cdn", cdn.trim()).apply()

    /** The block explorer transactions link to: "default", a URL, or empty for none. */
    var explorer: String
        get() = prefs.getString("explorer", "default")!!
        set(url) = prefs.edit().putString("explorer", url.trim()).apply()

    /**
     * Hubs and relays reached through Tor: off unless chosen, to be quick.
     * A wallet of an earlier version, which had it on by default but on
     * regtest, keeps it as it was ([keepEarlierTor]).
     */
    var tor: Boolean
        get() = prefs.getBoolean("tor", false)
        set(on) = prefs.edit().putBoolean("tor", on).apply()

    /**
     * Run once at start, before [tor] is read: a wallet here from before Tor
     * was off by default, Tor never chosen, has its earlier default written
     * down as chosen. Then marked done whatever, so that a wallet made later
     * starts with Tor off.
     */
    fun keepEarlierTor(walletHere: Boolean) {
        val done = prefs.getBoolean(TOR_OFF_BY_DEFAULT, false)
        if (done) return
        val earlier = earlierTor(done, walletHere, chosen = prefs.contains("tor"), network = network)
        prefs.edit().apply {
            earlier?.let { putBoolean("tor", it) }
            putBoolean(TOR_OFF_BY_DEFAULT, true)
        }.commit()
    }

    /**
     * What the owner said protection is mostly for, by name, if ever said:
     * the size offered at first. None, as in a wallet of an earlier
     * version, means the size offered before there was a choice.
     */
    var intent: String?
        get() = prefs.getString("intent", null)
        set(name) = prefs.edit().putString("intent", name).apply()

    /**
     * When the guide to a vault was asked for again, in Settings, in
     * seconds since 1970: Home shows it until a vault asked for since then
     * protects, or it is hidden. Unset, as in every wallet until then: only
     * a wallet that never held notes is guided.
     */
    var guideSince: Long?
        get() = prefs.getLong("guide_since", -1L).takeIf { it >= 0 }
        set(at) = prefs.edit().putLong("guide_since", at ?: -1L).apply()

    /**
     * Whether to remind the owner to record the words. Older versions
     * dismissed this on viewing them; false does not prove a backup.
     */
    var wordsDue: Boolean
        get() = prefs.getBoolean("words_due", false)
        set(due) = prefs.edit().putBoolean("words_due", due).apply()

    /**
     * Whether the reason for notifications was said before the system asked
     * for them. Unset, as for a wallet of an earlier version, says it once
     * more: harmless, and the system asks as before.
     */
    var notifyExplained: Boolean
        get() = prefs.getBoolean("notify_explained", false)
        set(said) = prefs.edit().putBoolean("notify_explained", said).apply()

    /** Whether opening the app asks for the phone's screen lock ([AppLock]): only if turned on. */
    var appLock: Boolean
        get() = prefs.getBoolean("app_lock", false)
        set(on) = prefs.edit().putBoolean("app_lock", on).apply()

    /** The coin on Bitcoin (`txid:vout`) whose offer of protection was last declined, if any. */
    var offerDeclined: String?
        get() = prefs.getString("offer_declined", null)
        set(coin) = prefs.edit().putString("offer_declined", coin).apply()

    /**
     * How much was not protected at `hub` when the owner last dismissed the
     * suggestion to protect it or cash part out: suggested again only once
     * more is not protected.
     */
    fun unprotectedDismissed(hub: String): ULong? =
        prefs.getLong(dismissedKey(hub), -1L).takeIf { it >= 0 }?.toULong()

    fun dismissUnprotected(hub: String, amount: ULong) =
        prefs.edit().putLong(dismissedKey(hub), amount.toLong()).apply()

    private fun dismissedKey(hub: String) = "unprotected_dismissed:" + hub.trimEnd('/')

    /** The name the hub at `url` announced itself under when it was added from those found, if it was. */
    fun hubName(url: String): String? = prefs.getString(hubNameKey(url), null)

    fun nameHub(url: String, name: String) = prefs.edit().putString(hubNameKey(url), name).apply()

    private fun hubNameKey(hub: String) = "hub_name:" + hub.trimEnd('/')

    /** Whether [tor] was set rather than the default. */
    val torChosen: Boolean
        get() = prefs.contains("tor")

    /**
     * Local planning only. A missing preference never authorizes a close.
     * Stored under its name as the proof margin, so upgrades keep it.
     */
    var exitMarginDays: Int
        get() = prefs.getInt("proof_margin_days", 14).takeIf { it in 1..30 } ?: 14
        set(days) {
            require(days in 1..30)
            prefs.edit().putInt("proof_margin_days", days).apply()
        }

    /**
     * The lines of the history under way when last looked, by key: none
     * kept yet (`null`, as before the app kept them) tells of none finished.
     */
    var watched: Set<String>?
        get() = prefs.getStringSet("watched", null)?.toSet()
        set(keys) = prefs.edit().apply { if (keys == null) remove("watched") else putStringSet("watched", keys) }.apply()

    /** Whether the wallet looked for its payments up to the chain's tip once: its first catching up over. */
    var caughtUp: Boolean
        get() = prefs.getBoolean("caught_up", false)
        set(value) = prefs.edit().putBoolean("caught_up", value).apply()

    /** The exits and disputes already told of, by [ExitNotice.key]. */
    var exitsTold: Set<String>
        get() = prefs.getStringSet("exits_told", null)?.toSet().orEmpty()
        set(keys) = prefs.edit().putStringSet("exits_told", keys).apply()

    /** The payouts already warned of as their deadline neared, by key. */
    var warned: Set<String>
        get() = prefs.getStringSet("warned", null)?.toSet().orEmpty()
        set(keys) = prefs.edit().putStringSet("warned", keys).apply()

    /** When a Lightning invoice was last asked, in seconds since the epoch, if ever since kept. */
    var askedAt: Long?
        get() = prefs.getLong("asked_at", -1L).takeIf { it >= 0 }
        set(at) = prefs.edit().putLong("asked_at", at ?: -1L).apply()

    /** The folder (a document tree's URI) automatic backups go to: none if off. */
    var backupFolder: String?
        get() = prefs.getString("backup_folder", null)
        set(uri) = prefs.edit().putString("backup_folder", uri).apply()

    /** Whether the backup the phone's system keeps carries the wallet's sealed backup: on unless turned off. */
    var systemBackup: Boolean
        get() = prefs.getBoolean("system_backup", true)
        set(on) = prefs.edit().putBoolean("system_backup", on).apply()

    /** When an automatic backup was last written whole, in ms since the epoch, if ever. */
    var backupAt: Long?
        get() = prefs.getLong("backup_at", -1L).takeIf { it >= 0 }
        set(at) = prefs.edit().putLong("backup_at", at ?: -1L).apply()
}

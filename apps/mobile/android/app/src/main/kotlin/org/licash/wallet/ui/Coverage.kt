package org.licash.wallet.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import org.licash.core.Contract
import org.licash.core.ContractState
import org.licash.core.Holding
import org.licash.core.Hub
import org.licash.core.Notes
import org.licash.wallet.MSAT_PER_SAT
import org.licash.wallet.digits
import org.licash.wallet.sat

/*
 * How well each hub's notes are protected: what its contracts cover of what
 * is held there, what they leave out, and the room they have for more.
 * Pure, to be tested without a screen.
 */

/**
 * One hub's notes and their protection, in whole sat, as contracts cover
 * them: `held` there, `covered` by its contracts protecting now, and
 * `caps`, the most those could cover; `notes`, how many there are.
 */
data class HubCover(val held: ULong, val covered: ULong, val caps: ULong, val notes: ULong) {
    /** Held there and not covered: on the hub's word alone. */
    val missing: ULong get() = if (held > covered) held - covered else 0uL

    /**
     * [missing], as said: none while a contract is live (`caps` above none)
     * and protects something, and it is under [LEAST_PAYOUT], which could
     * not be claimed. Without a contract, or with nothing protected, any
     * amount is said.
     */
    val exposed: ULong get() = if (caps > 0uL && covered > 0uL && missing < LEAST_PAYOUT) 0uL else missing

    /** Something is covered and nothing is said missing: the hub page says one figure, not "X of Y". */
    val protectedAll: Boolean get() = covered > 0uL && exposed == 0uL

    /** How much more its contracts could cover, were more held there. */
    val room: ULong get() = if (caps > covered) caps - covered else 0uL

    /**
     * In a line: how much is covered, then what is missing or the room
     * left; nothing to say while nothing is held or protects.
     */
    val says: String?
        get() = when {
            held == 0uL && caps == 0uL -> null
            caps == 0uL -> "Not protected"
            exposed > 0uL && covered == 0uL -> "${sat(exposed)} not protected"
            exposed > 0uL -> "${digits(covered)} of ${sat(held)} protected, ${sat(exposed)} not"
            room > 0uL -> "All protected, room for ${sat(room)} more"
            else -> "All protected, no room for more"
        }

    /** The notes held there, in words: `3 notes`. */
    val noteWords: String get() = if (notes == 1uL) "1 note" else "${digits(notes)} notes"
}

/**
 * What `contracts` protect at `hub` of what `holding` holds there, and how
 * many of `notes` are there. In whole sat: a claim on Bitcoin pays no part
 * of one, so what is held under a sat more is left out, never said missing.
 * Contracts cover only the notes available there: what is pending is held
 * and never covered.
 */
fun hubCover(hub: String, holding: Holding?, contracts: List<Contract>, notes: List<Notes>): HubCover {
    val held = holding?.let { (it.availableMsat + it.pendingMsat) / MSAT_PER_SAT } ?: 0uL
    val available = (holding?.availableMsat ?: 0uL) / MSAT_PER_SAT
    val protecting = contracts.filter { sameHub(it.hub, hub) && it.state == ContractState.Protecting }
    val covered = (protecting.sumOf { it.coversMsat } / MSAT_PER_SAT).coerceAtMost(available)
    return HubCover(
        held = held,
        covered = covered,
        caps = protecting.sumOf { it.cap },
        notes = notes.count { sameHub(it.hub, hub) }.toULong(),
    )
}

/**
 * How much more the live contracts could cover in all, over the hubs
 * `holdings` lists: each hub's [HubCover.room], once.
 */
fun liveRoom(contracts: List<Contract>, holdings: List<Holding>): ULong =
    contracts.filter { it.state == ContractState.Protecting }
        .map { it.hub.trimEnd('/') }.distinct()
        .sumOf { hub -> hubCover(hub, holdings.find { sameHub(it.hub, hub) }, contracts, emptyList()).room }

/** `now` once a contract covering up to `cap` opens, `funded` of it hers, joining what is held. */
fun coverAfter(now: HubCover, cap: ULong, funded: ULong): HubCover {
    val held = now.held + funded
    return now.copy(held = held, covered = minOf(held, now.covered + cap), caps = now.caps + cap)
}

/**
 * The least a contract at `hub` protects, if it opens them: below that,
 * what is not protected is not worth a contract of its own.
 */
fun smallestContract(hub: Hub?): ULong? {
    val terms = hub?.contracts ?: return null
    return terms.range?.minCap ?: terms.cap
}

/**
 * Whether to suggest protecting or cashing out what `cover` leaves
 * unprotected at `hub`: once it reaches the hub's smallest contract, unless
 * the owner dismissed it at `dismissed` sat or more.
 */
fun suggestProtecting(cover: HubCover, hub: Hub?, dismissed: ULong?): Boolean {
    val smallest = smallestContract(hub) ?: return false
    return cover.exposed >= smallest && (dismissed == null || cover.exposed > dismissed)
}

/** What [suggestProtecting] says. */
fun unprotectedWords(missing: ULong, hub: String): String =
    "${sat(missing)} at ${name(hub)} is not protected. Protect it, or cash part of it out onchain."

/**
 * [HubCover] as a bar: covered, then missing, then the room left, each to
 * scale of the largest of what is held and what its contracts could cover.
 */
@Composable
fun CoverBar(cover: HubCover, modifier: Modifier = Modifier) {
    val whole = maxOf(cover.held, cover.covered + cover.room)
    if (whole == 0uL) return
    val colors = MaterialTheme.colorScheme
    Row(
        modifier.fillMaxWidth().height(6.dp).clip(RoundedCornerShape(3.dp)).background(colors.surfaceContainerHighest)
            .testTag("hub-cover-bar"),
    ) {
        for ((part, color) in listOf(
            cover.covered to colors.primary,
            cover.missing to colors.error,
            cover.room to colors.primaryContainer,
        )) {
            if (part > 0uL) {
                Box(
                    Modifier.weight(part.toFloat() / whole.toFloat()).fillMaxHeight().background(color),
                )
            }
        }
    }
}

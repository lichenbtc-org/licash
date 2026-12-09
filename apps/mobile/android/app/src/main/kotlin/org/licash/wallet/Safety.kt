package org.licash.wallet

import org.licash.core.ContractSafety

/**
 * A margin in days, as blocks: Bitcoin's 144 a day on every network, its
 * safety counted in blocks like the contracts' own. Not a wall-clock
 * promise: on Mutinynet, whose blocks come 20 times as quick, it is the
 * same blocks and so a twentieth of the time.
 */
internal fun exitMarginBlocks(days: Int): UInt {
    require(days in 1..30)
    return days.toUInt() * BLOCKS_PER_DAY
}

private const val BLOCKS_PER_DAY = 144u

/**
 * How often a forced close needs the wallet online: its signed challenge
 * window of `blocks`, of `blockSecs` each, in estimated hours.
 */
internal fun checkInHours(blocks: UInt, blockSecs: UInt): UInt =
    maxOf(1u, (blocks.toULong() * blockSecs.toULong() / 3600uL).toUInt())

/**
 * The days a recovery without its hub may take, its windows as the hub
 * chose them: a week is usual, two long, more than that very long. Every
 * one wallets take opens all the same; she weighs it before she does.
 */
internal const val EXIT_USUAL_DAYS = 7uL
internal const val EXIT_LONG_DAYS = 14uL

private const val DAY_SECONDS = 86_400uL

/**
 * How far past usual a recovery of `blocks`, `blockSecs` each, takes: 0
 * up to a week, rising to 1 at two weeks and past them. What its line is
 * tinted by, from quiet to the error color.
 */
internal fun exitTint(blocks: UInt, blockSecs: UInt): Float {
    val seconds = blocks.toULong() * blockSecs.toULong()
    val usual = EXIT_USUAL_DAYS * DAY_SECONDS
    val long = EXIT_LONG_DAYS * DAY_SECONDS
    return when {
        seconds <= usual -> 0f
        seconds >= long -> 1f
        else -> (seconds - usual).toFloat() / (long - usual).toFloat()
    }
}

/**
 * What she is told of a recovery of `blocks`, `blockSecs` each, before
 * opening a contract on it: nothing up to two weeks.
 */
internal fun exitWarning(blocks: UInt, blockSecs: UInt): String? =
    if (blocks.toULong() * blockSecs.toULong() <= EXIT_LONG_DAYS * DAY_SECONDS) {
        null
    } else {
        "This hub gives itself a long time to answer onchain. If it goes silent, your money " +
            "may take more than two weeks to come back. Choose it if you trust it to stay up, " +
            "or prefer a hub with shorter windows."
    }

/**
 * The latest day to come back and act on a contract, in words: its
 * recovery request must be confirmed by then, not just started. `dayOf`
 * says a block's day (null once reached or while the chain height is
 * unknown); only `advanced` adds the block itself.
 */
internal fun safetyStatus(safety: ContractSafety, height: Int, advanced: Boolean = false, dayOf: (UInt) -> String?): String {
    val by = safety.requestBy
    return when {
        height <= 0 -> "Not known yet"
        by == null -> "Contract too short for your margin"
        height.toUInt() > by -> "Act now"
        else -> (dayOf(by) ?: "Today") + if (advanced) " · block $by" else ""
    }
}

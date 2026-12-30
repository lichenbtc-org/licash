package org.licash.wallet

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AppLockTest {
    private var on = true
    private var secure = true
    private var now = 0L
    private val lock = AppLock({ on }, { secure }, { now })

    @Test
    fun it_asks_as_the_app_starts_until_the_owner_opens_it() {
        assertTrue(lock.asks())
        // Left without unlocking, however shortly: still closed.
        lock.left()
        now += 1
        assertTrue(lock.asks())
        lock.opened()
        assertFalse(lock.closed())
        assertFalse(lock.asks())
    }

    @Test
    fun it_asks_again_only_after_a_while_out_of_sight() {
        lock.opened()
        lock.left()
        now += LOCK_REST_MS - 1
        assertFalse(lock.asks())
        // In sight since, however long: not asked.
        now += LOCK_REST_MS * 10
        assertFalse(lock.asks())
        lock.left()
        now += LOCK_REST_MS
        assertTrue(lock.asks())
        assertTrue(lock.closed())
    }

    @Test
    fun off_or_on_a_phone_without_a_screen_lock_it_never_asks() {
        on = false
        assertFalse(lock.asks())
        on = true
        secure = false
        assertFalse(lock.asks())
        // One set later is asked for.
        secure = true
        assertTrue(lock.asks())
    }
}

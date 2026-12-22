package org.licash.wallet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.Activity
import org.licash.core.Kind
import org.licash.core.PayQuote
import org.licash.core.State

class ReceiptsTest {
    private val both = ReceiptHub("https://hub.example", invoices = true, signatures = true)
    private val none = ReceiptHub("https://other.example", invoices = false, signatures = false)

    @Test
    fun requests_are_the_json_the_core_reads() {
        assertEquals("""{"action":"hubs"}""", ReceiptRequest.hubs())
        assertEquals("""{"action":"inspect","text":"a\"b\\c\nd"}""", ReceiptRequest.inspect("a\"b\\c\nd"))
        assertEquals(
            """{"action":"invoice","url":"https://hub.example","amount_msat":1500,"description":"two\tcoffees"}""",
            ReceiptRequest.invoice("https://hub.example", 1500uL, "two\tcoffees"),
        )
        val sent = parseJson(ReceiptRequest.send("https://hub.example", "licash1abc", 7uL, "é\u0001")) as Map<*, *>
        assertEquals("send", sent["action"])
        assertEquals(7L, sent["amount_msat"])
        assertEquals("é\u0001", sent["description"])
    }

    @Test
    fun json_reads_what_the_core_says_and_nothing_else() {
        val x = parseJson(""" {"a": [1, -2, 3.5, true, false, null, "\u00e9\n"], "b": {}, "c": []} """) as Map<*, *>
        assertEquals(listOf(1L, -2L, 3.5, true, false, null, "é\n"), x["a"])
        assertEquals(emptyMap<String, Any?>(), x["b"])
        assertEquals(emptyList<Any?>(), x["c"])
        for (bad in listOf("", "{", "[1,]", "{\"a\"}", "\"x", "nul", "{} {}", "tru", "\"\\q\"", "\"\\u12\"")) {
            val e = assertThrows(IllegalStateException::class.java) { parseJson(bad) }
            assertEquals(UNEXPECTED_RECEIPT, e.message)
        }
    }

    @Test
    fun an_invoice_to_pay_and_a_payment_to_accept_are_read_with_what_they_acknowledge() {
        val invoice = ReceiptAnswer.inspect(
            """{"kind":"invoice","amount_msat":2000,"description":"order 7","expiry":900,"url":"https://hub.example","id":null,"attribution":"invoice"}""",
        ) as ReceiptRead.Terms
        assertTrue(invoice.terms.invoice)
        assertNull(invoice.terms.id)
        assertEquals(Attribution.INVOICE, invoice.terms.attribution)
        val offer = ReceiptAnswer.inspect(
            """{"kind":"offer","amount_msat":2000,"description":"","expiry":900,"url":"https://hub.example","id":"ab","attribution":"offer"}""",
        ) as ReceiptRead.Terms
        assertFalse(offer.terms.invoice)
        assertEquals("ab", offer.terms.id)
        assertEquals(Attribution.OFFER, offer.terms.attribution)
    }

    @Test
    fun a_receipt_is_read_as_a_proof_with_its_recipient_and_nothing_to_pay() {
        val proof = ReceiptAnswer.inspect(
            """{"kind":"proof","amount_msat":5,"description":"d","expiry":10,"url":"https://hub.example","id":"ab","attribution":"offer","recipient":"02ff"}""",
        ) as ReceiptRead.Proof
        assertEquals("02ff", proof.proof.recipient)
        assertEquals(Attribution.OFFER, proof.proof.attribution)
        assertThrows(IllegalStateException::class.java) {
            ReceiptAnswer.inspect(
                """{"kind":"proof","amount_msat":5,"description":"d","expiry":10,"url":"u","id":"ab","attribution":"offer","recipient":""}""",
            )
        }
    }

    @Test
    fun an_answer_of_the_wrong_shape_is_refused_not_half_read() {
        val wrong = listOf(
            """{"kind":"offer","amount_msat":-1,"description":"","expiry":1,"url":"u","attribution":"offer"}""",
            """{"kind":"offer","amount_msat":1.5,"description":"","expiry":1,"url":"u","attribution":"offer"}""",
            """{"kind":"other","amount_msat":1,"description":"","expiry":1,"url":"u","attribution":"offer"}""",
            """{"kind":"offer","amount_msat":1,"description":"","expiry":1,"url":"u","attribution":"both"}""",
            """{"kind":"offer","amount_msat":1,"description":"","expiry":1,"url":"u","id":3,"attribution":"offer"}""",
            "[]",
        )
        for (answer in wrong) assertThrows(IllegalStateException::class.java) { ReceiptAnswer.inspect(answer) }
        assertThrows(IllegalStateException::class.java) { ReceiptAnswer.handover("""{"text":"","id":"a","expiry":1,"delivered":true}""") }
        assertThrows(IllegalStateException::class.java) { ReceiptAnswer.handover("""{"text":"t","id":"a","expiry":1}""") }
        assertThrows(IllegalStateException::class.java) { ReceiptAnswer.invoice("""{"text":"t"}""") }
        assertThrows(IllegalStateException::class.java) { ReceiptAnswer.accepted("""{}""") }
        assertThrows(IllegalStateException::class.java) { ReceiptAnswer.hubs("""{"url":"u"}""") }
    }

    @Test
    fun hubs_handovers_and_lines_are_read() {
        val hubs = ReceiptAnswer.hubs("""[{"url":"https://hub.example","invoices":true,"signatures":false}]""")
        assertEquals(listOf(ReceiptHub("https://hub.example", invoices = true, signatures = false)), hubs)
        assertEquals(ReceiptIssued("lcinv1", 40uL), ReceiptAnswer.invoice("""{"text":"lcinv1","expiry":40}"""))
        assertEquals(ReceiptHandover("t", "id", 9uL, false), ReceiptAnswer.handover("""{"text":"t","id":"id","expiry":9,"delivered":false}"""))
        assertEquals("id", ReceiptAnswer.accepted("""{"id":"id"}"""))
        val lines = ReceiptAnswer.lines(
            """[{"text":"t","id":"a","incoming":true,"amount_msat":1,"description":"d","expiry":2,"state":"pending","attribution":"offer"},
               {"text":"u","id":"b","incoming":false,"amount_msat":1,"description":"d","expiry":2,"state":"paid","attribution":"invoice","receipt":"licash-proof:x"},
               {"text":"v","id":"c","incoming":false,"amount_msat":1,"description":"d","expiry":2,"state":"paid","attribution":"invoice","receipt":""}]""",
        )
        assertNull(lines[0].receipt)
        assertEquals("licash-proof:x", lines[1].receipt)
        assertNull(lines[2].receipt)
    }

    @Test
    fun an_invoice_is_asked_only_of_a_hub_that_issues_them_with_an_amount_and_words() {
        assertEquals(Checked.No(NO_INVOICE_HUB), invoiceRequest(none, 1000, "x"))
        assertEquals(Checked.No(NO_INVOICE_HUB), invoiceRequest(null, 1000, "x"))
        assertEquals(Checked.No(NEEDS_AMOUNT), invoiceRequest(both, null, "x"))
        assertEquals(Checked.No(NEEDS_AMOUNT), invoiceRequest(both, 0, "x"))
        assertEquals(Checked.No(NEEDS_DESCRIPTION), invoiceRequest(both, 1000, "   "))
        val tooLong = Checked.No("Use plain text up to $MAX_DESCRIPTION UTF-8 bytes.")
        assertEquals(tooLong, invoiceRequest(both, 1000, "x".repeat(MAX_DESCRIPTION + 1)))
        assertTrue(invoiceRequest(both, 1000, "x".repeat(MAX_DESCRIPTION)) is Checked.Ok)
        assertTrue(invoiceRequest(both, 1000, "é".repeat(MAX_DESCRIPTION / 2)) is Checked.Ok)
        assertEquals(tooLong, invoiceRequest(both, 1000, "é".repeat(MAX_DESCRIPTION / 2 + 1)))
        assertEquals(tooLong, invoiceRequest(both, 1000, "a\u0007b"))
        assertEquals(tooLong, invoiceRequest(both, 1000, "a\nb"))
        assertEquals(tooLong, sendRequest(both, "licash1abc", 1000, "a\u0000b"))
        val ok = invoiceRequest(both, 1000, "  order 7 ") as Checked.Ok
        assertEquals(ReceiptRequest.invoice(both.url, 1000uL, "order 7"), ok.request)
    }

    @Test
    fun a_send_is_to_a_licash_code_at_a_hub_that_holds_for_a_signature_never_a_plain_payment() {
        val code = "licash1qqqqqqqq"
        assertEquals(Checked.No(NO_SIGNATURE_HUB), sendRequest(none, code, 1000, "x"))
        assertEquals(Checked.No(NOT_A_LICASH_CODE), sendRequest(both, "bc1qxyz", 1000, "x"))
        assertEquals(Checked.No(NEEDS_AMOUNT), sendRequest(both, code, null, "x"))
        val ok = sendRequest(both, "  licash:$code?amount=1 ", 1000, "x") as Checked.Ok
        assertEquals("licash:$code?amount=1", ok.code)
        assertTrue(ok.request.contains("\"action\":\"send\""))
        assertTrue(isLicashCode("TLICASH1ABC"))
        assertFalse(isLicashCode("lnbc1abc"))
    }

    @Test
    fun an_expiry_is_said_as_time_and_never_as_a_block_unless_the_height_is_unknown() {
        assertEquals("in 24 h", untilWords(1_144uL, 1_000, 600u))
        assertEquals("in 60 min", untilWords(1_006uL, 1_000, 600u))
        assertEquals("in 2 h", untilWords(1_012uL, 1_000, 600u))
        assertEquals("in 45 min", untilWords(1_004uL, 1_000, 675u))
        assertEquals("in 1 min", untilWords(1_001uL, 1_000, 20u))
        assertEquals("in 48 h", untilWords(1_287uL, 1_000, 600u))
        assertEquals("in 2 days", untilWords(1_288uL, 1_000, 600u))
        assertEquals("in 3 days", untilWords(1_432uL, 1_000, 600u))
        assertEquals("Expired", untilWords(1_000uL, 1_000, 600u))
        assertEquals("Expired", untilWords(900uL, 1_000, 600u))
        assertEquals("at block 1,144", untilWords(1_144uL, 0, 600u))
        assertEquals("23 h left", leftWords(1_138uL, 1_000, 600u))
        assertEquals("45 min left", leftWords(1_004uL, 1_000, 675u))
        assertNull(leftWords(1_000uL, 1_000, 600u))
        assertEquals("until block 1,144", leftWords(1_144uL, 0, 600u))
        assertEquals("Expires in 24 h", expiresWords("in 24 h"))
        assertEquals("Expires at block 9", expiresWords("at block 9"))
        assertEquals("Expired", expiresWords("Expired"))
    }

    @Test
    fun a_payment_not_ready_to_accept_says_the_cores_reason_or_a_short_line() {
        assertEquals("Waiting for your wallet to check the chain.", notReadyWords("Waiting for your wallet to check the chain."))
        assertEquals("Waiting.", notReadyWords("  Waiting.  "))
        assertEquals(NOT_READY_SAYS, notReadyWords(null))
        assertEquals(NOT_READY_SAYS, notReadyWords(""))
        assertEquals(NOT_READY_SAYS, notReadyWords("   "))
        assertTrue(notSaid(null))
        assertTrue(notSaid("unknown"))
        assertFalse(notSaid("pending"))
        assertFalse(notSaid("paid"))
        for (words in listOf(NOT_READY_SAYS, lineStateWords(waiting("a", state = "unknown")))) {
            assertFalse(words.lowercase().contains("unknown"))
            assertFalse(words.lowercase().contains("known"))
        }
    }

    @Test
    fun an_expiry_is_read_at_the_wallets_own_height_else_at_what_its_hub_said() {
        assertEquals(0, heightAt(0, null))
        assertEquals(500, heightAt(500, null))
        assertEquals(700, heightAt(0, 700uL))
        assertEquals(500, heightAt(500, 700uL))
        assertEquals(500, heightAt(500, 400uL))
        assertEquals(Int.MAX_VALUE, heightAt(0, ULong.MAX_VALUE))
    }

    @Test
    fun a_hub_ahead_makes_no_expiry_nearer_than_the_wallets_own_height_says_nor_another_hubs() {
        val said = mapOf("honest" to 100uL, "ahead" to 3_100uL)
        val own = org.licash.wallet.ui.Expiry(100, said, 600u)
        assertEquals("in 21 days", own.until(3_117uL, "ahead"))
        assertEquals("in 21 days", own.refund(3_117uL, "ahead"))
        assertEquals("21 days left", own.left(3_117uL, "ahead"))
        val none = org.licash.wallet.ui.Expiry(0, said, 600u)
        assertEquals("in 8 h", none.until(150uL, "honest"))
        assertEquals("in 8 h, by the hub's count", none.refund(150uL, "honest"))
        assertEquals("Expired", none.until(150uL, "ahead"))
        assertEquals("at block 150", none.until(150uL, "unheard"))
        assertEquals("at block 150", none.until(150uL, null))
    }

    @Test
    fun a_height_in_a_receipt_answer_is_optional_and_a_malformed_one_is_left_out() {
        val hubs = ReceiptAnswer.hubs(
            """[{"url":"a","invoices":true,"signatures":false,"height":812},{"url":"b","invoices":false,"signatures":true,"height":null},
               {"url":"c","invoices":false,"signatures":true},{"url":"d","invoices":false,"signatures":true,"height":"high"},
               {"url":"e","invoices":false,"signatures":true,"height":-3}]""",
        )
        assertEquals(listOf<ULong?>(812uL, null, null, null, null), hubs.map { it.height })
        assertEquals(
            ReceiptPreview(5uL, 105uL, 77uL, 100uL, "u", 900uL),
            ReceiptAnswer.preview("""{"fee_msat":5,"locked_msat":105,"expiry":77,"amount_msat":100,"url":"u","height":900}"""),
        )
        assertEquals(ReceiptIssued("lcinv1", 40uL, 31uL), ReceiptAnswer.invoice("""{"text":"lcinv1","expiry":40,"height":31}"""))
        assertNull(ReceiptAnswer.invoice("""{"text":"lcinv1","expiry":40,"height":null}""").height)
        val offer = ReceiptAnswer.inspect(
            """{"kind":"offer","amount_msat":1,"description":"","expiry":9,"url":"u","id":"ab","attribution":"offer","height":8}""",
        )
        assertEquals(8uL, offer.height)
        val proof = ReceiptAnswer.inspect(
            """{"kind":"proof","amount_msat":5,"description":"d","expiry":10,"url":"u","id":"ab","attribution":"offer","recipient":"02ff","height":6}""",
        )
        assertEquals(6uL, proof.height)
        val old = ReceiptAnswer.inspect(
            """{"kind":"offer","amount_msat":1,"description":"","expiry":9,"url":"u","id":"ab","attribution":"offer"}""",
        )
        assertNull(old.height)
    }

    @Test
    fun the_feed_keeps_the_last_height_said_of_each_hub_and_forgets_it_with_the_wallet() {
        val feed = org.licash.wallet.ui.ReceiptFeed()
        feed.see("a", null)
        assertTrue(feed.said.isEmpty())
        feed.see("a", 700uL)
        feed.see("b", 9_000uL)
        feed.see("a", 650uL)
        feed.see("a", null)
        assertEquals(mapOf("a" to 650uL, "b" to 9_000uL), feed.said)
        feed.clear()
        assertTrue(feed.said.isEmpty())
    }

    @Test
    fun a_one_time_identity_is_asked_only_when_chosen() {
        assertEquals(
            """{"action":"invoice","url":"https://hub.example","amount_msat":1500,"description":"tea","one_time":true}""",
            ReceiptRequest.invoice("https://hub.example", 1500uL, "tea", oneTime = true),
        )
        val plain = invoiceRequest(both, 1000, "tea") as Checked.Ok
        assertFalse(plain.request.contains("one_time"))
        val once = invoiceRequest(both, 1000, "tea", oneTime = true) as Checked.Ok
        assertEquals(ReceiptRequest.invoice(both.url, 1000uL, "tea", oneTime = true), once.request)
        assertEquals("""{"action":"invoices"}""", ReceiptRequest.invoices())
    }

    @Test
    fun the_invoices_issued_are_read_whole_or_not_at_all() {
        val read = ReceiptAnswer.invoices(
            """[{"id":"a","text":"licash-receipt:x","amount_msat":2000,"description":"tea","expiry":900,"url":"https://hub.example","state":"open","paid":null,"one_time":true},
               {"id":"b","text":null,"amount_msat":5,"description":null,"expiry":10,"url":null,"state":"paid","paid":"lock","one_time":false}]""",
        )
        assertEquals(IssuedInvoice("a", "licash-receipt:x", 2_000uL, "tea", 900uL, "https://hub.example", "open", null, true), read[0])
        assertEquals(IssuedInvoice("b", null, 5uL, null, 10uL, null, "paid", "lock", false), read[1])
        assertEquals(emptyList<IssuedInvoice>(), ReceiptAnswer.invoices("[]"))
        for (bad in listOf(
            """[{"id":"a","text":null,"amount_msat":1,"description":null,"expiry":1,"url":null,"state":"gone","paid":null,"one_time":false}]""",
            """[{"id":"a","text":null,"amount_msat":-1,"description":null,"expiry":1,"url":null,"state":"open","paid":null,"one_time":false}]""",
            """[{"id":"a","text":null,"amount_msat":1,"description":null,"expiry":1,"url":null,"state":"open","paid":null}]""",
            """{"id":"a"}""",
        )) {
            assertThrows(IllegalStateException::class.java) { ReceiptAnswer.invoices(bad) }
        }
    }

    @Test
    fun a_receipt_row_says_what_is_to_be_done_or_where_it_stands_in_a_few_words() {
        fun line(state: String, incoming: Boolean, receipt: String? = null) =
            ReceiptLine("t", "a", incoming, 1uL, "d", 2uL, state, Attribution.OFFER, receipt)
        assertEquals("Accept", receiptNote(line("pending", true), "in 5 hours"))
        assertEquals("Awaiting acceptance", receiptNote(line("pending", false), "in 5 hours"))
        assertEquals("Receipt", receiptNote(line("paid", false, "licash-proof:x"), ""))
        assertEquals("Paid", receiptNote(line("paid", false), ""))
        assertEquals("Not accepted", receiptNote(line("duplicate", true), "in 5 hours"))
        assertEquals("Not accepted · refund in 5 hours", receiptNote(line("duplicate", false), "in 5 hours"))
        assertEquals("Not accepted", receiptNote(line("duplicate", false), "Expired"))
        assertEquals("Expired", receiptNote(line("expired", false), "Expired"))
        assertEquals("Offer to accept", receiptTitle(line("pending", true).copy(description = "Offer to accept")))
        assertEquals("Payment offer", receiptTitle(line("pending", true).copy(description = "")))
        assertEquals("Signed payment", receiptTitle(line("pending", false).copy(description = "")))
    }

    @Test
    fun why_a_receipt_cannot_be_required_is_a_few_words() {
        assertEquals("Not for a code with a reference", notOfferedWords("order 7", null))
        assertEquals("Not for a code with a reference", notOfferedWords(null, quote(reference = "order 7")))
        assertEquals("Not when funds move between hubs", notOfferedWords(null, quote(swapFrom = "https://provider.example")))
        assertEquals("Not offered by this hub", notOfferedWords(null, quote()))
        assertEquals("Not offered by this hub", notOfferedWords(null, null))
    }

    @Test
    fun invoices_open_come_after_what_waits_and_expired_ones_last_and_never_a_paid_one() {
        fun invoice(id: String, state: String) =
            IssuedInvoice(id, "t", 1uL, null, 9uL, null, state, null, false)
        val invoices = listOf(invoice("old", "expired"), invoice("new", "open"), invoice("done", "paid"))
        val history = listOf(activity("h1", 500))
        val lines = listOf(waiting("open"), waiting("late", state = "paid", at = 100))
        fun order() = mergedActivity(history, history, lines, pending = false, invoices = invoices).map {
            when (it) {
                is Merged.Plain -> it.activity.id
                is Merged.Only -> it.line.id
                is Merged.Invoice -> "invoice ${it.invoice.id}"
            }
        }
        assertEquals(listOf("open", "invoice new", "h1", "late", "invoice old"), order())
        assertEquals(listOf("open", "invoice new"), mergedActivity(history, emptyList(), lines, true, invoices).map { it.line?.id ?: "invoice new" })
        assertEquals(listOf("invoice new"), invoicesShown(invoices, pendingOnly = true).map { "invoice ${it.id}" })
        assertEquals(listOf("old", "new"), invoicesShown(invoices, pendingOnly = false).map { it.id })
    }

    @Test
    fun lines_wait_for_acceptance_first_and_only_incoming_pending_ones_are_accepted() {
        fun line(id: String, incoming: Boolean, state: String, receipt: String? = null) =
            ReceiptLine("t$id", id, incoming, 1uL, "d", 2uL, state, Attribution.OFFER, receipt)
        val all = listOf(
            line("done", true, "paid", "r1"),
            line("mine", false, "pending"),
            line("open", true, "pending"),
            line("late", true, "expired"),
            line("open2", true, "pending"),
        )
        assertEquals(listOf("open", "open2", "mine", "done", "late"), ordered(all).map { it.id })
        assertTrue(canAccept(all[2]))
        assertFalse(canAccept(all[1]))
        assertFalse(canAccept(all[3]))
        assertTrue(canShareOffer(all[1]))
        assertFalse(canShareOffer(all[2]))
        assertFalse(canShareOffer(line("sent", false, "paid")))
        assertEquals("Order reference", proofIdLabel(Attribution.INVOICE))
        assertEquals("Lock", proofIdLabel(Attribution.OFFER))
        assertEquals("r1", receiptsExport(all))
        assertNull(receiptsExport(all.drop(1)))
        assertEquals("Waiting for you to accept", stateWords("pending", true))
        assertEquals("Waiting for the recipient", stateWords("pending", false))
        assertEquals("unknown", stateWords("unknown", true))
    }

    @Test
    fun a_pasted_text_is_trimmed_and_a_whole_file_is_not_a_receipt() {
        assertEquals("abc", pastedReceipt("  abc\n"))
        assertNull(pastedReceipt("  "))
        assertNull(pastedReceipt("x".repeat(20_001)))
        assertTrue(fitsQr("x".repeat(QR_LIMIT)))
        assertFalse(fitsQr("x".repeat(QR_LIMIT + 1)))
    }

    private fun waiting(id: String, incoming: Boolean = true, state: String = "pending", at: Long? = null, stale: Boolean = false) =
        ReceiptLine("t$id", id, incoming, 1uL, "d", 2uL, state, Attribution.OFFER, null, at = at, stale = stale)

    private fun activity(id: String, at: Long?, state: State = State.DONE) =
        Activity(id = id, kind = Kind.RECEIVED, state = state, amountMsat = 1uL, feeMsat = 0uL, detail = "hub", at = at)

    @Test
    fun preview_and_sync_requests_are_the_json_the_core_reads() {
        assertEquals("""{"action":"preview","text":"licash-receipt:x"}""", ReceiptRequest.preview("licash-receipt:x"))
        assertEquals(
            """{"action":"preview","url":"https://hub.example","code":"licash1abc","amount_msat":2500,"description":"tea"}""",
            ReceiptRequest.preview("https://hub.example", "licash1abc", 2500uL, "tea"),
        )
        assertEquals("""{"action":"local"}""", ReceiptRequest.local())
        assertEquals("""{"action":"sync"}""", ReceiptRequest.sync())
        assertEquals("""{"action":"sync","accept":true}""", ReceiptRequest.sync(accept = true))
        assertEquals("""{"action":"list"}""", ReceiptRequest.list())
    }

    @Test
    fun pay_and_send_are_held_to_what_was_previewed() {
        val p = ReceiptPreview(feeMsat = 10uL, lockedMsat = 2_010uL, expiry = 900uL, amountMsat = 2_000uL, url = "https://hub.example")
        assertEquals(
            """{"action":"pay","text":"t","max_fee_msat":10,"max_locked_msat":2010,"expiry":900}""",
            ReceiptRequest.pay("t", p),
        )
        val sent = parseJson(ReceiptRequest.send("https://hub.example", "licash1abc", 2_000uL, "tea", p)) as Map<*, *>
        assertEquals(10L, sent["max_fee_msat"])
        assertEquals(2_010L, sent["max_locked_msat"])
        assertEquals(900L, sent["expiry"])
        assertEquals("""{"action":"pay","text":"t"}""", ReceiptRequest.pay("t"))
        assertEquals(2_010uL, totalMsat(p))
    }

    @Test
    fun a_preview_is_read_whole_or_not_at_all() {
        val p = ReceiptAnswer.preview("""{"fee_msat":5,"locked_msat":105,"expiry":77,"amount_msat":100,"url":"https://hub.example"}""")
        assertEquals(ReceiptPreview(5uL, 105uL, 77uL, 100uL, "https://hub.example"), p)
        val e = assertThrows(IllegalStateException::class.java) { ReceiptAnswer.preview("""{"fee_msat":5,"expiry":77,"amount_msat":100,"url":"u"}""") }
        assertEquals(UNEXPECTED_RECEIPT, e.message)
    }

    @Test
    fun an_offer_carries_its_state_and_protection_and_an_old_answer_has_neither() {
        val offer = ReceiptAnswer.inspect(
            """{"kind":"offer","amount_msat":2000,"description":"","expiry":900,"url":"https://hub.example","id":"ab","attribution":"offer","state":"unknown","protection":"Not covered"}""",
        ) as ReceiptRead.Terms
        assertEquals("unknown", offer.terms.state)
        assertEquals("Not covered", offer.terms.protection)
        assertFalse(acceptable(offer.terms))
        assertEquals(NOT_READY_SAYS, notAcceptable(offer.terms))
        val pending = offer.terms.copy(state = "pending")
        assertTrue(acceptable(pending))
        assertFalse(acceptable(pending.copy(invoice = true)))
        assertFalse(acceptable(pending.copy(state = null)))
        val old = ReceiptAnswer.inspect(
            """{"kind":"offer","amount_msat":1,"description":"","expiry":9,"url":"u","id":"ab","attribution":"offer"}""",
        ) as ReceiptRead.Terms
        assertNull(old.terms.state)
        assertNull(old.terms.protection)
        assertThrows(IllegalStateException::class.java) {
            ReceiptAnswer.inspect("""{"kind":"offer","amount_msat":1,"description":"","expiry":9,"url":"u","id":"ab","attribution":"offer","state":3}""")
        }
    }

    @Test
    fun lines_carry_their_url_fee_time_staleness_and_delivery() {
        val line = ReceiptAnswer.lines(
            """[{"text":"t","id":"a","incoming":false,"amount_msat":1,"description":"d","expiry":2,"state":"duplicate","attribution":"offer",
               "url":"https://hub.example","fee_msat":7,"at":1700000000,"stale":true,"delivered":true}]""",
        ).single()
        assertEquals("https://hub.example", line.url)
        assertEquals(7uL, line.feeMsat)
        assertEquals(1_700_000_000L, line.at)
        assertTrue(line.stale)
        assertTrue(line.delivered)
        val bare = ReceiptAnswer.lines(
            """[{"text":"t","id":"a","incoming":true,"amount_msat":1,"description":"d","expiry":2,"state":"pending","attribution":"offer","at":null}]""",
        ).single()
        assertNull(bare.at)
        assertFalse(bare.stale)
        assertFalse(bare.delivered)
        assertEquals(0uL, bare.feeMsat)
        assertThrows(IllegalStateException::class.java) {
            ReceiptAnswer.lines("""[{"text":"t","id":"a","incoming":true,"amount_msat":1,"description":"d","expiry":2,"state":"pending","attribution":"offer","stale":"yes"}]""")
        }
    }

    @Test
    fun the_states_the_core_may_say_each_have_words() {
        assertEquals("Returning", lineStateWords(waiting("a", state = "refunding")))
        assertEquals("Failed", lineStateWords(waiting("a", state = "failed")))
        assertEquals("Already paid once", lineStateWords(waiting("a", state = "duplicate")))
        assertEquals("Checking…", lineStateWords(waiting("a", state = "unknown", stale = true)))
        assertEquals("Waiting", lineStateWords(waiting("a", state = "unknown")))
        assertEquals("Paid to you", lineStateWords(waiting("a", state = "paid")))
    }

    @Test
    fun a_stale_or_unknown_incoming_line_is_asked_again_before_any_action() {
        val stale = waiting("a", stale = true)
        val unknown = waiting("b", state = "unknown")
        assertTrue(needsInspect(stale))
        assertTrue(needsInspect(unknown))
        assertFalse(needsInspect(waiting("c")))
        assertFalse(needsInspect(waiting("d", incoming = false, state = "unknown", stale = true)))
        assertFalse(canAccept(stale))
        assertFalse(canAccept(unknown))
        val terms = ReceiptTerms(false, 1uL, "d", 2uL, "u", "a", Attribution.OFFER, state = "pending")
        assertTrue(canAccept(inspected(stale, terms)))
        assertFalse(canAccept(inspected(stale, terms.copy(state = "paid"))))
        assertTrue(needsInspect(inspected(unknown, terms.copy(state = "unknown"))))
        assertTrue(reviewable(stale))
        assertTrue(reviewable(unknown))
        assertFalse(reviewable(waiting("e", state = "paid")))
        assertFalse(reviewable(waiting("f", incoming = false)))
    }

    @Test
    fun a_receipt_text_is_told_from_a_code_to_pay() {
        assertTrue(isReceiptText("  licash-receipt:{}\n"))
        assertTrue(isReceiptText("licash-proof:ab:licash-receipt:{}"))
        for (prefix in listOf("licashreceipt1", "tlicashreceipt1", "licashproof1", "tlicashproof1")) {
            val uri = "licash:${prefix}xyz"
            assertTrue(isReceiptText(" $uri "))
            assertTrue(isReceiptText(prefix.uppercase() + "XYZ"))
            assertTrue(isReceiptText(receiptQr(uri)))
            assertEquals(uri.uppercase(), receiptQr(uri))
        }
        assertEquals("licash-receipt:Mixed", receiptQr("licash-receipt:Mixed"))
        assertFalse(isReceiptText("licash:tlicashbearer1xyz"))
        assertFalse(isReceiptText("licash1abc"))
        assertFalse(isReceiptText("lnbc1abc"))
        assertFalse(isReceiptText("not licash-receipt:"))
    }

    private fun quote(hub: String = "https://hub.example/", swapFrom: String? = null, trusted: Boolean = true, reference: String? = null) =
        PayQuote(hub, 1uL, 0uL, swapFrom, 0uL, 0uL, trusted, reference, null)

    @Test
    fun a_receipt_is_asked_of_the_hub_that_would_pay_and_holds_signatures_only() {
        val signs = ReceiptHub("https://hub.example", invoices = false, signatures = true)
        val plain = ReceiptHub("https://hub.example", invoices = true, signatures = false)
        val other = ReceiptHub("https://other.example", invoices = true, signatures = true)
        assertEquals(signs, receiptHub(quote(), listOf(other, signs)))
        assertNull(receiptHub(quote(), listOf(plain, other)))
        assertNull(receiptHub(quote(hub = "https://third.example"), listOf(signs, other.copy(url = "https://x.example"))))
        assertNull(receiptHub(quote(swapFrom = "https://provider.example"), listOf(signs)))
        assertNull(receiptHub(quote(trusted = false), listOf(signs)))
        assertNull(receiptHub(quote(reference = "order 7"), listOf(signs)))
        assertNull(receiptHub(quote(), emptyList()))
    }

    @Test
    fun a_receipt_is_never_offered_on_a_visit_a_reference_a_cash_out_or_a_bearer_note() {
        assertTrue(receiptAllowed(visit = false, reference = null, cashOut = false, bearerOnly = false))
        assertFalse(receiptAllowed(visit = true, reference = null, cashOut = false, bearerOnly = false))
        assertFalse(receiptAllowed(visit = false, reference = "ref", cashOut = false, bearerOnly = false))
        assertFalse(receiptAllowed(visit = false, reference = null, cashOut = true, bearerOnly = false))
        assertFalse(receiptAllowed(visit = false, reference = null, cashOut = false, bearerOnly = true))
    }

    @Test
    fun a_signed_description_is_plain_text_that_fits() {
        assertEquals(NEEDS_DESCRIPTION, signedWhy("   "))
        assertNull(signedWhy(" two coffees "))
        assertNotNull(signedWhy("x".repeat(MAX_DESCRIPTION + 1)))
        assertNotNull(signedWhy("a\u0001b"))
        assertNull(signedWhy("é".repeat(MAX_DESCRIPTION / 2)))
        assertNotNull(signedWhy("é".repeat(MAX_DESCRIPTION / 2 + 1)))
    }

    @Test
    fun the_sync_gate_asks_once_in_a_while_unless_asked_by_hand() {
        val gate = SyncGate(1_000)
        assertTrue(gate.take(10_000))
        assertFalse(gate.take(10_500))
        assertTrue(gate.take(10_500, force = true))
        assertFalse(gate.take(11_000))
        assertTrue(gate.take(11_500))
    }

    @Test
    fun a_receipt_of_a_line_already_in_activity_joins_it_and_is_not_a_second_line() {
        val history = listOf(activity("AB12", 300), activity("other", 100))
        val lines = listOf(waiting("ab12", state = "paid", at = 300), waiting("new", at = 200, state = "paid"))
        val merged = mergedActivity(history, history, lines, pending = false)
        assertEquals(3, merged.size)
        val joined = merged[0] as Merged.Plain
        assertEquals("ab12", joined.line?.id)
        assertEquals(listOf("AB12", "new", "other"), merged.map { (it as? Merged.Plain)?.activity?.id ?: it.line!!.id })
        assertNull((merged[2] as Merged.Plain).line)
    }

    @Test
    fun a_line_joins_its_activity_even_while_a_filter_hides_it() {
        val all = listOf(activity("a", 300), activity("b", 100, State.PENDING))
        val visible = all.filter { it.state == State.PENDING }
        val merged = mergedActivity(all, visible, listOf(waiting("a", state = "paid", at = 300)), pending = true)
        assertEquals(listOf("b"), merged.map { (it as Merged.Plain).activity.id })
    }

    @Test
    fun lines_waiting_come_first_then_the_rest_by_time_and_the_untimed_last() {
        val history = listOf(activity("h1", 500), activity("h2", 100))
        val lines = listOf(
            waiting("old", state = "paid", at = 50),
            waiting("mid", state = "paid", at = 300),
            waiting("untimed", state = "paid"),
            waiting("mine", incoming = false),
            waiting("open"),
        )
        val order = mergedActivity(history, history, lines, pending = false).map { (it as? Merged.Plain)?.activity?.id ?: it.line!!.id }
        assertEquals(listOf("open", "mine", "h1", "mid", "h2", "old", "untimed"), order)
    }

    @Test
    fun pending_shows_only_what_waits() {
        val lines = listOf(waiting("a", state = "paid", at = 5), waiting("b"), waiting("c", state = "refunding"), waiting("d", state = "expired"))
        val shown = mergedActivity(emptyList(), emptyList(), lines, pending = true).map { it.line!!.id }
        assertEquals(listOf("b", "c"), shown)
    }

    @Test
    fun the_same_receipt_twice_is_one_line() {
        val lines = listOf(waiting("a"), waiting("A"))
        assertEquals(1, mergedActivity(emptyList(), emptyList(), lines, pending = false).size)
    }

    @Test
    fun a_paid_incoming_offer_with_no_protection_is_read_with_none_and_cannot_be_accepted() {
        val paid = ReceiptAnswer.inspect(
            """{"kind":"offer","amount_msat":2000,"description":"d","expiry":900,"url":"https://hub.example","id":"ab","attribution":"offer","state":"paid","protection":""}""",
        ) as ReceiptRead.Terms
        assertEquals("paid", paid.terms.state)
        assertNull(paid.terms.protection)
        assertFalse(acceptable(paid.terms))
        assertEquals("Already accepted and paid.", notAcceptable(paid.terms))
        val duplicate = ReceiptAnswer.inspect(
            """{"kind":"offer","amount_msat":1,"description":"","expiry":9,"url":"u","id":"ab","attribution":"invoice","state":"duplicate","protection":"Another payment was already accepted for this invoice."}""",
        ) as ReceiptRead.Terms
        assertEquals("Another payment was already accepted for this invoice.", duplicate.terms.protection)
        assertFalse(acceptable(duplicate.terms))
    }

    @Test
    fun an_incoming_line_the_core_cannot_check_offline_reads_as_unknown_and_old() {
        val line = ReceiptAnswer.lines(
            """[{"kind":"offer","amount_msat":2000,"description":"d","expiry":900,"state":"unknown","id":"ab","stale":true,"fee_msat":0,"at":null,
               "url":"https://hub.example","delivered":false,"text":"t","incoming":true,"attribution":"offer"},
              {"kind":"offer","amount_msat":2000,"description":"d","expiry":900,"state":"paid","id":"cd","stale":false,"fee_msat":0,"at":1700000000,
               "url":"https://hub.example","delivered":false,"text":"u","incoming":true,"attribution":"invoice"}]""",
        )
        assertEquals("unknown", line[0].state)
        assertTrue(line[0].stale)
        assertNull(line[0].at)
        assertNull(line[0].receipt)
        assertTrue(needsInspect(line[0]))
        assertFalse(canAccept(line[0]))
        assertEquals("paid", line[1].state)
        assertEquals(1_700_000_000L, line[1].at)
        assertFalse(needsInspect(line[1]))
        assertFalse(reviewable(line[1]))
    }

    @Test
    fun what_a_check_found_is_not_lost_when_only_old_state_is_read_again() {
        val checked = waiting("a")
        val before = listOf(checked, waiting("b", state = "paid"))
        val old = waiting("a", state = "unknown", stale = true)
        assertEquals(listOf(checked), keepChecked(before, listOf(old)))
        val settled = waiting("a", state = "paid")
        assertEquals(listOf(settled), keepChecked(before, listOf(settled)))
        assertEquals(listOf(old), keepChecked(null, listOf(old)))
        assertEquals(listOf(old), keepChecked(listOf(waiting("a", state = "unknown", stale = true)), listOf(old)))
        assertEquals(listOf(old), keepChecked(before, listOf(old.copy(text = "other"))).map { it.copy(text = old.text) })
        val fresh = waiting("new", state = "unknown", stale = true)
        assertEquals(listOf(fresh), keepChecked(before, listOf(fresh)))
    }

    @Test
    fun an_invoice_is_paid_once_as_the_web_wallet_says() {
        assertEquals(
            "Pay this invoice only once. The recipient\u2019s wallet accepts one payment, but the same secret can unlock every " +
                "payment to this invoice. A refund is not guaranteed.",
            INVOICE_ONCE_SAYS,
        )
    }

    @Test
    fun receipts_are_asked_again_often_enough_to_show_but_not_in_a_loop() {
        assertTrue(RECEIPT_ENTRY_GAP_MS in 5_000L..60_000L)
        assertTrue(RECEIPT_POLL_MS >= RECEIPT_ENTRY_GAP_MS)
        val gate = SyncGate(RECEIPT_ENTRY_GAP_MS)
        assertTrue(gate.take(0))
        assertFalse(gate.take(RECEIPT_ENTRY_GAP_MS - 1))
        assertTrue(gate.take(RECEIPT_POLL_MS))
    }
}

package org.licash.wallet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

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
    fun the_risk_is_said_before_the_tap_that_takes_it() {
        val send = capacityRisk(ReceiptAct.SEND, 2_000uL, "https://hub.example:8443", 123uL)
        assertTrue(send.contains("locks 2 sat at hub.example:8443"))
        assertTrue(send.contains("Block 123 passes"))
        assertTrue(capacityRisk(ReceiptAct.PAY, 2_000uL, "https://hub.example", null).contains("it expires"))
        val accept = capacityRisk(ReceiptAct.ACCEPT, 2_000uL, "https://hub.example", 5uL)
        assertTrue(accept.contains("reveals your signature to hub.example"))
        assertTrue(accept.contains("Without a contract you trust hub.example for the entire payment"))
        assertTrue(accept.contains("more than your contracts protect"))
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
}

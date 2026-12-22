package com.orthiclabs.rightkit.android.items

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ItemIndexTest {
    private fun card(title: String, holder: String, last: String) =
        JSONObject()
            .put("record_id", "card-1")
            .put("title", title)
            .put("cardholder", holder)
            .put("last_four", last)
            // The engine never lists a card number; a stray one must not reach the search text.
            .put("number", "4111111111111111")

    private fun address(title: String, vararg lines: String) =
        JSONObject()
            .put("record_id", "addr-1")
            .put("address_id", "a-1")
            .put("title", title)
            .put("lines", JSONArray(lines.toList()))

    @Test
    fun parseReadsCardsAndAddresses() {
        val answer = JSONObject()
            .put("cards", JSONArray().put(card("Travel", "Ada Lovelace", "4242")))
            .put("addresses", JSONArray().put(address("Home", "1 Main St", "Springfield")))
        val rows = ItemIndex.parse(answer)
        assertEquals(2, rows.size)
        assertEquals(RowKind.CARD, rows[0].kind)
        assertEquals("Travel", rows[0].title)
        assertEquals(RowKind.ADDRESS, rows[1].kind)
        assertEquals(listOf("1 Main St", "Springfield"), rows[1].lines)
    }

    @Test
    fun parseSkipsMembersOfAnUnknownShape() {
        val answer = JSONObject().put(
            "cards",
            JSONArray().put("not an object").put(card("Travel", "Ada", "4242")),
        )
        val rows = ItemIndex.parse(answer)
        assertEquals(1, rows.size)
        assertEquals("Travel", rows[0].title)
    }

    @Test
    fun parseOfAnEmptyAnswerIsEmpty() {
        assertTrue(ItemIndex.parse(JSONObject()).isEmpty())
    }

    @Test
    fun cardSearchTextHoldsNoCardNumber() {
        val row = ItemIndex.parse(JSONObject().put("cards", JSONArray().put(card("Travel", "Ada", "4242")))).single()
        assertFalse(row.searchText.contains("4111"))
        assertTrue(row.searchText.contains("4242"))
    }

    @Test
    fun searchNeedsEveryTermToMatch() {
        val rows = ItemIndex.parse(
            JSONObject()
                .put("cards", JSONArray().put(card("Travel", "Ada Lovelace", "4242")))
                .put("addresses", JSONArray().put(address("Home", "1 Main St"))),
        )
        assertEquals(1, ItemIndex.search(rows, "ada travel").size)
        assertEquals(0, ItemIndex.search(rows, "ada home").size)
    }

    @Test
    fun searchIgnoresCase() {
        val rows = ItemIndex.parse(JSONObject().put("cards", JSONArray().put(card("Travel", "Ada", "4242"))))
        assertEquals(1, ItemIndex.search(rows, "TRAVEL").size)
    }

    @Test
    fun emptyOrBlankQueryKeepsEveryRow() {
        val rows = ItemIndex.parse(
            JSONObject().put("cards", JSONArray().put(card("Travel", "Ada", "4242")).put(card("Fuel", "Ben", "1111"))),
        )
        assertEquals(2, ItemIndex.search(rows, "").size)
        assertEquals(2, ItemIndex.search(rows, "   ").size)
    }
}

package com.orthiclabs.rightkit.android.autofill

import android.text.InputType
import android.view.View
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class FormParserTest {
    @Test
    fun anHttpsDomainIsTheOrigin() {
        val page = pageOriginOf("example.com", "https") as PageOrigin.Https
        assertEquals("https://example.com", page.origin)
    }

    @Test
    fun aDomainUnderHttpIsRefused() {
        assertEquals(PageOrigin.Refused, pageOriginOf("example.com", "http"))
    }

    @Test
    fun aDomainWithNoSchemeIsRefused() {
        assertEquals(PageOrigin.Refused, pageOriginOf("example.com", null))
    }

    @Test
    fun aDomainUnderAnUnknownSchemeIsRefused() {
        assertEquals(PageOrigin.Refused, pageOriginOf("example.com", "ftp"))
    }

    @Test
    fun noDomainMeansNoPage() {
        assertEquals(PageOrigin.None, pageOriginOf(null, null))
        assertEquals(PageOrigin.None, pageOriginOf("", "https"))
    }

    @Test
    fun aPasswordHintMakesAPasswordField() {
        assertTrue(isPasswordField(listOf(View.AUTOFILL_HINT_PASSWORD), 0, null, null))
    }

    @Test
    fun aPasswordInputTypeMakesAPasswordField() {
        val type = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
        assertTrue(isPasswordField(null, type, null, null))
    }

    @Test
    fun aVisiblePasswordInputTypeMakesAPasswordField() {
        val type = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
        assertTrue(isPasswordField(null, type, null, null))
    }

    @Test
    fun aNumericPasswordInputTypeMakesAPasswordField() {
        val type = InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_VARIATION_PASSWORD
        assertTrue(isPasswordField(null, type, null, null))
    }

    @Test
    fun anHtmlPasswordInputMakesAPasswordField() {
        assertTrue(isPasswordField(null, 0, "INPUT", listOf("type" to "Password")))
    }

    @Test
    fun anHtmlNonInputWithTypePasswordIsNotAPasswordField() {
        assertFalse(isPasswordField(null, 0, "div", listOf("type" to "password")))
    }

    @Test
    fun aPlainTextFieldIsNotAPasswordField() {
        val type = InputType.TYPE_CLASS_TEXT
        assertFalse(isPasswordField(null, type, "input", listOf("type" to "text")))
    }

    @Test
    fun aFieldWithNoFactsIsNotAPasswordField() {
        assertFalse(isPasswordField(null, 0, null, null))
        assertFalse(isPasswordField(emptyList(), 0, null, emptyList()))
    }
}

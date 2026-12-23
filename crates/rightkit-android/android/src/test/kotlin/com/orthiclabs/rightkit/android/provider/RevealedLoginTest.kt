package com.orthiclabs.rightkit.android.provider

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class RevealedLoginTest {
    @Test
    fun bothValuesOfASuccessfulAnswerAreRead() {
        val login = RevealedLogin.of(NativeCall.of("""{"ok":true,"username":"u","password":"p"}"""))
        assertEquals("u", login?.username)
        assertEquals("p", login?.password)
    }

    @Test
    fun aRefusalOrAMissingValueRevealsNothing() {
        assertNull(RevealedLogin.of(NativeCall.of("""{"ok":false,"username":"u","password":"p"}""")))
        assertNull(RevealedLogin.of(NativeCall.of("""{"ok":true,"username":"u"}""")))
        assertNull(RevealedLogin.of(NativeCall.of("""{"ok":true,"password":"p","username":null}""")))
        assertNull(RevealedLogin.of(NativeCall.of(null)))
    }
}

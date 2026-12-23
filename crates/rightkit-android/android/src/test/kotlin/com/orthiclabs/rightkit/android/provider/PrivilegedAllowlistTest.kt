package com.orthiclabs.rightkit.android.provider

import java.io.ByteArrayInputStream
import java.io.FileNotFoundException
import org.junit.Assert.assertEquals
import org.junit.Test

class PrivilegedAllowlistTest {
    @Test
    fun theAssetTextIsReturned() {
        val text = """{"apps":[{"type":"android"}]}"""
        assertEquals(text, PrivilegedAllowlist.read { ByteArrayInputStream(text.toByteArray()) })
    }

    @Test
    fun anUnreadableAssetTrustsNoBrowser() {
        assertEquals(PrivilegedAllowlist.EMPTY, PrivilegedAllowlist.read { throw FileNotFoundException("missing") })
    }
}

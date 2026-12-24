package com.orthiclabs.rightkit.android.unlock

import android.view.WindowManager
import org.junit.Assert.assertEquals
import org.junit.Test

class ScreenProtectionTest {
    @Test
    fun aProtectedWindowGetsTheSecureFlag() {
        val added = mutableListOf<Int>()
        ScreenProtection.protect { added.add(it) }
        assertEquals(listOf(WindowManager.LayoutParams.FLAG_SECURE), added)
    }
}

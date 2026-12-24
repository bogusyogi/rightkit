package com.orthiclabs.rightkit.android.mesh

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class MeshRulesTest {
    @Test
    fun knownAndUnknownHarnessesAreNamed() {
        assertEquals(listOf("Claude", "Codex", "Muse", "Aider"), listOf("claude", "codex", "muse", "aider").map { ChatHarness.of(it).displayName })
    }

    @Test
    fun aReceiptIsNamedByItsWireWord() {
        assertEquals("Delivered", SendReceipt.Delivered.displayName)
        assertEquals("Unsupported", SendReceipt.Unsupported.displayName)
    }

    @Test
    fun aBlankPairingCodeIsNoCode() {
        assertNull(PairingInput.code(""))
        assertNull(PairingInput.code(" \n\t"))
        assertEquals("pulse://pair", PairingInput.code("  pulse://pair\n"))
    }

    @Test
    fun anEmptyChatListSaysWhy() {
        val peer = ChatPeer("p", "Desk", PeerPlatform.Mac, true)
        assertEquals(ChatsEmptyReason.NoPeers, MeshState().chatsEmptyReason)
        assertEquals(ChatsEmptyReason.NoChats, MeshState(peers = listOf(peer)).chatsEmptyReason)
        assertEquals(ChatsEmptyReason.Failed("lost"), MeshState(error = "lost").chatsEmptyReason)
        assertEquals(ChatsEmptyReason.Failed("lost"), MeshState(peers = listOf(peer), error = "lost").chatsEmptyReason)
    }
}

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
    fun chatsOfAnUnpairedComputerAreNotListed() {
        val desk = ChatPeer("p", "Desk", PeerPlatform.Mac, false)
        val gone = ChatPeer("g", "Gone", PeerPlatform.Windows, true)
        fun chat(id: String, peer: ChatPeer, at: Long) = ChatSummary(id, peer, id, ChatHarness.of("codex"), at, false)
        val listed = listedChats(
            listOf(chat("old", desk, 1), chat("lost", gone, 3), chat("new", desk, 2)),
            listOf(desk.copy(online = true)),
        )
        assertEquals(listOf("new", "old"), listed.map { it.id })
        assertEquals(listOf(true, true), listed.map { it.peer.online })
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

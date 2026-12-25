package com.orthiclabs.rightkit.android.mesh

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Test

class ChatThreadSendTest {
    /** A computer that takes every message, and lets the person type while it does. */
    private class Computer(private val meanwhile: () -> Unit) : MeshClient {
        override val notice: String? = null
        override val resumeFailure: String? = null
        override suspend fun deviceId(): String? = null
        override suspend fun beginPairing(qr: String): PairingStep = error("not paired here")
        override suspend fun completePairing(id: String, code: String): ChatPeer = error("not paired here")
        override suspend fun cancelPairing(id: String) {}
        override suspend fun peers(): List<ChatPeer> = emptyList()
        override suspend fun unpair(peer: ChatPeer) {}
        override suspend fun chats(peer: ChatPeer): List<ChatSummary> = emptyList()
        override suspend fun messages(peer: ChatPeer, chat: String, limit: Int): List<ChatMessage> = emptyList()
        override suspend fun send(peer: ChatPeer, chat: String, text: String): SendReceipt {
            meanwhile()
            return SendReceipt.Delivered
        }
    }

    private val chat = ChatSummary(
        "chat", ChatPeer("peer", "Desk", PeerPlatform.entries.first(), true), "Plan",
        ChatHarness.entries.first(), 0, false,
    )

    private fun draftAfterSending(typed: String?): String {
        lateinit var thread: ChatThread
        thread = ChatThread(Computer { typed?.let(thread::edit) }, "not sent") {}
        thread.edit("first")
        runBlocking { thread.send(chat, this) }
        return thread.state.draft
    }

    @Test
    fun textTypedWhileAMessageIsSentIsKept() {
        assertEquals("first and more", draftAfterSending("first and more"))
    }

    @Test
    fun theSentTextIsCleared() {
        assertEquals("", draftAfterSending(null))
    }
}

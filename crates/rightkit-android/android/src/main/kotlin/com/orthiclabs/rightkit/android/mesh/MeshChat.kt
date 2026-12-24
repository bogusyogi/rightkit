package com.orthiclabs.rightkit.android.mesh

/** The agent that owns a chat, named by the computer's `kind` word. The host words it. */
public data class ChatHarness(public val kind: String) {
    /** The harness's own name. A kind this build does not know is shown with its first letter raised. */
    public val displayName: String
        get() = when (kind) {
            "claude" -> "Claude"
            "codex" -> "Codex"
            "muse" -> "Muse"
            else -> kind.replaceFirstChar { it.uppercase() }
        }

    public companion object {
        public val Claude: ChatHarness = ChatHarness("claude")
        public val Codex: ChatHarness = ChatHarness("codex")
        public val Muse: ChatHarness = ChatHarness("muse")

        public fun of(kind: String): ChatHarness = ChatHarness(kind.lowercase().ifEmpty { "claude" })
    }
}
/** The kind of computer a peer is. The host words it. */
public enum class PeerPlatform { Mac, Windows }

/** A paired computer as a chat screen shows it. */
public data class ChatPeer(public val id: String, public val name: String, public val platform: PeerPlatform, public val online: Boolean)

public data class ChatSummary(
    public val id: String,
    public val peer: ChatPeer,
    public val title: String,
    public val harness: ChatHarness,
    public val lastActivityMs: Long,
    public val busy: Boolean,
) {
    public val key: String get() = "${peer.id}|$id"
}

public data class ChatMessage(public val id: String, public val fromMe: Boolean, public val text: String, public val dateMs: Long)

public enum class SendReceipt(public val wire: String) {
    Delivered("delivered"), Sent("sent"), Queued("queued"), Held("held"),
    Refused("refused"), Unsupported("unsupported"), Unknown("unknown");

    public val didNotArrive: Boolean get() = this == Refused || this == Unsupported

    /** The wire word with its first letter raised. */
    public val displayName: String get() = wire.replaceFirstChar { it.uppercase() }

    public companion object {
        public fun of(wire: String): SendReceipt = entries.firstOrNull { it.wire == wire } ?: Unknown
    }
}

public data class PairingStep(public val id: String, public val hostName: String, public val fingerprint: String)

public class ChatException(public val code: String, public override val message: String, public val retryable: Boolean = false) :
    Exception(message)

/** What [MeshModel] needs from the host's paired computers. Failures are [ChatException]. */
public interface MeshClient {
    public val notice: String?
    public val resumeFailure: String?

    public suspend fun deviceId(): String?
    public suspend fun beginPairing(qr: String): PairingStep
    public suspend fun completePairing(id: String, code: String): ChatPeer
    public suspend fun cancelPairing(id: String)
    public suspend fun peers(): List<ChatPeer>
    public suspend fun unpair(peer: ChatPeer)
    public suspend fun chats(peer: ChatPeer): List<ChatSummary>
    public suspend fun messages(peer: ChatPeer, chat: String, limit: Int): List<ChatMessage>
    public suspend fun send(peer: ChatPeer, chat: String, text: String): SendReceipt
}

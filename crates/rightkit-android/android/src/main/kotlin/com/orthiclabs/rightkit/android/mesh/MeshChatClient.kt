package com.orthiclabs.rightkit.android.mesh

import android.content.Context
import java.io.File

/** The names, paths and keys the host passes to [MeshChatClient]. They decide whether an existing pairing is read. */
public data class MeshChatConfiguration(
    public val stateDirectory: File,
    public val relayUrl: String?,
    public val deviceName: String,
    public val pairingAlpn: String,
    public val phoneAlpn: String,
    public val uriSchemes: List<String>,
    public val nativeLibraryName: String,
    public val seedAlias: String,
    public val seedFileName: String,
    public val clientMessagePrefix: String,
)

/**
 * The texts [MeshChatClient] shows the user. [resumeLost] is given the reason a pairing the computer had
 * approved could not be resumed. [notice] is shown when the native library is not part of the build.
 */
public data class MeshChatWording(
    public val mesh: MeshWording,
    public val notPaired: String,
    public val malformedAnswer: String,
    public val refused: String,
    public val resumeLost: (String) -> String,
    public val notice: String,
)

/** The [MeshClient] of the computers this phone is paired with, over [MeshLink] and [MeshPhoneClient]. */
public class MeshChatClient(
    context: Context,
    configuration: MeshChatConfiguration,
    wording: MeshChatWording,
) : MeshClient {
    private val link = MeshLink(
        context = context,
        stateDirectory = configuration.stateDirectory,
        relayUrl = configuration.relayUrl,
        deviceName = configuration.deviceName,
        pairingAlpn = configuration.pairingAlpn,
        uriSchemes = configuration.uriSchemes,
        nativeLibraryName = configuration.nativeLibraryName,
        seedAlias = configuration.seedAlias,
        seedFileName = configuration.seedFileName,
        wording = wording.mesh,
    )

    @Volatile
    override var resumeFailure: String? = null
        private set

    private val phone = MeshPhoneClient(
        link = link,
        phoneAlpn = configuration.phoneAlpn,
        notPairedMessage = wording.notPaired,
        malformedAnswerMessage = wording.malformedAnswer,
        refusedMessage = wording.refused,
        clientMessagePrefix = configuration.clientMessagePrefix,
        onResumeError = { resumeFailure = wording.resumeLost(it.message) },
    )

    override val notice: String? =
        if (MeshLink.nativeAvailable(configuration.nativeLibraryName)) null else wording.notice

    override suspend fun deviceId(): String? = try { link.deviceId() } catch (_: MeshLinkException) { null }

    override suspend fun beginPairing(qr: String): PairingStep = mapped {
        resumeFailure = null
        val prompt = link.beginPairing(qr)
        PairingStep(prompt.id, prompt.hostName, prompt.fingerprint)
    }

    override suspend fun completePairing(id: String, code: String): ChatPeer = mapped {
        val paired = link.completePairing(id, code)
        phone.markReachable(paired.id, true)
        chatPeer(paired, true)
    }

    override suspend fun cancelPairing(id: String): Unit = link.cancelPairing(id)

    override suspend fun peers(): List<ChatPeer> {
        val list = try { pairedPeers() } catch (_: MeshLinkException) { emptyList() }
        return list.map { chatPeer(it, phone.isReachable(it.id) ?: false) }
    }

    override suspend fun unpair(peer: ChatPeer) {
        val found = runCatching { pairedPeers().firstOrNull { it.id == peer.id } }.getOrNull() ?: return
        runCatching { link.unpair(found) }
        phone.forget(peer.id)
    }

    override suspend fun chats(peer: ChatPeer): List<ChatSummary> = mapped {
        phone.chats(peer.id).map { row ->
            ChatSummary(
                id = row.chat,
                peer = peer,
                title = row.name.ifEmpty { row.chat },
                harness = ChatHarness.of(row.kind),
                lastActivityMs = row.updatedMs,
                busy = row.busy,
            )
        }
    }

    override suspend fun messages(peer: ChatPeer, chat: String, limit: Int): List<ChatMessage> = mapped {
        phone.turns(peer.id, chat, limit).map { turn ->
            ChatMessage(id = turn.id, fromMe = turn.fromUser, text = turn.text, dateMs = turn.dateMs)
        }
    }

    override suspend fun send(peer: ChatPeer, chat: String, text: String): SendReceipt = mapped {
        SendReceipt.of(phone.send(peer.id, chat, text))
    }

    private suspend fun pairedPeers(): List<Peer> = phone.peerList().peers

    private suspend fun <T> mapped(work: suspend () -> T): T = try {
        work()
    } catch (e: MeshLinkException) {
        throw ChatException(e.code, e.message, e.retryable)
    }

    private fun chatPeer(p: Peer, online: Boolean) = ChatPeer(
        id = p.id,
        name = p.name,
        platform = if (p.platform.lowercase() == "windows") PeerPlatform.Windows else PeerPlatform.Mac,
        online = online,
    )
}

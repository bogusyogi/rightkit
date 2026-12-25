package com.orthiclabs.rightkit.android.mesh

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** Why a chat list is empty. The host words each case. */
public sealed interface ChatsEmptyReason {
    public data class Failed(public val message: String) : ChatsEmptyReason
    public data object NoPeers : ChatsEmptyReason
    public data object NoChats : ChatsEmptyReason
}

/** A pasted or scanned pairing code. */
public object PairingInput {
    /** The code without surrounding space, or null when nothing is left to pair with. */
    public fun code(input: String): String? = input.trim().ifEmpty { null }
}

/** What the computers and chats screens show. */
public data class MeshState(
    public val peers: List<ChatPeer> = emptyList(),
    public val chats: List<ChatSummary> = emptyList(),
    public val error: String? = null,
    public val resumeFailure: String? = null,
    public val pairing: PairingStep? = null,
    public val refreshing: Boolean = false,
) {
    /** The chats of computers of one kind; every chat when [platform] is null. */
    public fun chatsOn(platform: PeerPlatform?): List<ChatSummary> =
        chats.filter { platform == null || it.peer.platform == platform }

    /** What an empty chat list says: the failure first, then that no computer is paired. */
    public val chatsEmptyReason: ChatsEmptyReason
        get() = when {
            error != null -> ChatsEmptyReason.Failed(error)
            peers.isEmpty() -> ChatsEmptyReason.NoPeers
            else -> ChatsEmptyReason.NoChats
        }

    /** The listed chat whose [ChatSummary.key] is [key]. */
    public fun chat(key: String?): ChatSummary? = key?.let { wanted -> chats.firstOrNull { it.key == wanted } }
}

/** The number a computer shows to confirm a pairing: eight digits. */
public object PairingNumber {
    private const val LENGTH = 8

    public fun clean(input: String): String = input.filter(Char::isDigit).take(LENGTH)

    public fun isComplete(number: String): Boolean = number.length == LENGTH
}

/** The chats of computers still in [peers], each under its computer as it is now, newest first. */
internal fun listedChats(chats: List<ChatSummary>, peers: List<ChatPeer>): List<ChatSummary> =
    chats.mapNotNull { chat -> peers.firstOrNull { it.id == chat.peer.id }?.let { chat.copy(peer = it) } }
        .sortedByDescending { it.lastActivityMs }

/** Peers, chats and pairing over a [MeshClient]. */
public class MeshModel(public val client: MeshClient) : ViewModel() {
    private val mutable = MutableStateFlow(MeshState())
    public val state: StateFlow<MeshState> = mutable.asStateFlow()

    public fun reloadPeers() {
        viewModelScope.launch {
            val peers = client.peers()
            mutable.update { it.copy(peers = peers, resumeFailure = client.resumeFailure) }
        }
    }

    private var refreshJob: Job? = null

    /** Asks every computer at once and lists each answer as it comes. A later call replaces a running one. */
    public fun refresh() {
        refreshJob?.cancel()
        refreshJob = viewModelScope.launch {
            mutable.update { it.copy(refreshing = true) }
            val peers = client.peers()
            ensureActive()
            mutable.update { it.copy(peers = peers, chats = listedChats(it.chats, peers)) }
            var failure: String? = null
            coroutineScope {
                for (peer in peers) launch {
                    val answer = try {
                        client.chats(peer)
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        failure = e.message
                        emptyList()
                    }
                    ensureActive()
                    mutable.update { state ->
                        state.copy(chats = listedChats(state.chats.filter { it.peer.id != peer.id } + answer, peers))
                    }
                }
            }
            val fresh = client.peers()
            ensureActive()
            mutable.update {
                it.copy(
                    peers = fresh,
                    chats = listedChats(it.chats, fresh),
                    error = failure ?: if (it.pairing != null) it.error else null,
                    resumeFailure = client.resumeFailure,
                    refreshing = false,
                )
            }
        }
    }

    public fun pair(code: String) {
        val trimmed = PairingInput.code(code) ?: return
        viewModelScope.launch {
            try {
                mutable.value.pairing?.let { client.cancelPairing(it.id) }
                val step = client.beginPairing(trimmed)
                mutable.update { it.copy(pairing = step, error = null, resumeFailure = client.resumeFailure) }
            } catch (e: Exception) {
                mutable.update { it.copy(error = e.message, resumeFailure = client.resumeFailure) }
            }
        }
    }

    /** Pairs from an opened link when it starts with [prefix]; any other link is ignored. */
    public fun openLink(uri: String?, prefix: String) {
        if (uri != null && uri.startsWith(prefix)) pair(uri)
    }

    public fun completePairing(code: String) {
        val step = mutable.value.pairing ?: return
        viewModelScope.launch {
            try {
                client.completePairing(step.id, code)
                mutable.update { it.copy(pairing = null, error = null) }
                refresh()
            } catch (e: Exception) {
                mutable.update { it.copy(pairing = null, error = e.message) }
            }
        }
    }

    public fun cancelPairing() {
        val step = mutable.value.pairing ?: return
        mutable.update { it.copy(pairing = null) }
        viewModelScope.launch { client.cancelPairing(step.id) }
    }

    public fun unpair(peer: ChatPeer) {
        viewModelScope.launch {
            client.unpair(peer)
            refresh()
        }
    }
}

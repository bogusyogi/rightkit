package com.orthiclabs.rightkit.android.mesh

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** What the computers and chats screens show. */
public data class MeshState(
    public val peers: List<ChatPeer> = emptyList(),
    public val chats: List<ChatSummary> = emptyList(),
    public val error: String? = null,
    public val resumeFailure: String? = null,
    public val pairing: PairingStep? = null,
    public val refreshing: Boolean = false,
)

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

    public fun refresh() {
        viewModelScope.launch {
            mutable.update { it.copy(refreshing = true) }
            val peers = client.peers()
            mutable.update { it.copy(peers = peers) }
            val all = mutableListOf<ChatSummary>()
            var failure: String? = null
            for (peer in peers) {
                try { all += client.chats(peer) } catch (e: Exception) { failure = e.message }
            }
            val fresh = client.peers()
            mutable.update {
                it.copy(
                    peers = fresh,
                    chats = all.sortedByDescending { chat -> chat.lastActivityMs }
                        .map { chat -> chat.copy(peer = fresh.firstOrNull { p -> p.id == chat.peer.id } ?: chat.peer) },
                    error = failure ?: if (it.pairing != null) it.error else null,
                    resumeFailure = client.resumeFailure,
                    refreshing = false,
                )
            }
        }
    }

    public fun pair(code: String) {
        val trimmed = code.trim()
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

package com.orthiclabs.rightkit.android.agent

/** Wording the list shows or sends to the daemon. */
data class SessionListMessages(
    val unreachable: String,
    val readOnly: (reason: String?) -> String,
    val notStarted: String,
    val newSessionTitle: String,
)

data class SessionListState(
    val sessions: List<SessionSummary> = emptyList(),
    val offline: Boolean = false,
    val loading: Boolean = true,
    val message: String? = null,
    val workspace: String = "",
) {
    val canCreate: Boolean get() = workspace.isNotBlank() && !loading
}

/** One computer's session list: loading, the offline fallback and starting a session. */
class SessionListModel(
    private val client: DaemonClient,
    private val cache: OfflineCache,
    private val computerId: String,
    private val messages: SessionListMessages,
) : StateHolder<SessionListState>(SessionListState()) {

    fun load() {
        update { it.copy(loading = true) }
        Background.run(
            work = { loadSessionListing(client, cache, computerId) },
            done = { result ->
                update { it.copy(loading = false) }
                result.onSuccess { listing ->
                    val message = listing.failure?.let { error ->
                        if (listing.sessions.isEmpty()) {
                            error.message ?: messages.unreachable
                        } else {
                            messages.readOnly(error.message)
                        }
                    }
                    update { it.copy(sessions = listing.sessions, offline = listing.offline, message = message) }
                }
            },
        )
    }

    fun setWorkspace(workspace: String) = update { it.copy(workspace = workspace) }

    fun create(onCreated: (sessionId: String) -> Unit) {
        val root = state.workspace.trim()
        Background.run(
            work = { client.createSession(root, messages.newSessionTitle) },
            done = { result ->
                result.fold(
                    onSuccess = onCreated,
                    onFailure = { error -> update { it.copy(message = error.message ?: messages.notStarted) } },
                )
            },
        )
    }
}

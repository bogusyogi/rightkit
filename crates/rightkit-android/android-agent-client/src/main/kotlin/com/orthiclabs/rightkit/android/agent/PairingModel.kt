package com.orthiclabs.rightkit.android.agent

/** Wording for a pairing failure. */
data class PairingMessages(
    val tokenNotSaved: String,
    val unreachable: String,
)

data class PairingState(
    val address: String = "",
    val token: String = "",
    val label: String = "",
    val busy: Boolean = false,
    val message: String? = null,
) {
    val unencryptedRemote: Boolean get() = DaemonConfig.isUnencryptedRemote(address)

    val canPair: Boolean get() = !busy && address.isNotBlank() && token.isNotBlank()

    /** Leaves the token out. */
    override fun toString(): String = "PairingState(address=$address, label=$label, busy=$busy, message=$message)"
}

/** The manual pairing form: check that the daemon answers, then save. */
class PairingModel(
    private val pairing: PairingStore,
    private val client: (DaemonConfig) -> DaemonClient,
    private val messages: PairingMessages,
) : StateHolder<PairingState>(PairingState()) {

    fun setAddress(address: String) = update { it.copy(address = address) }

    fun setToken(token: String) = update { it.copy(token = token) }

    fun setLabel(label: String) = update { it.copy(label = label) }

    fun pair(onPaired: (DaemonConfig) -> Unit) {
        update { it.copy(busy = true, message = null) }
        val config = DaemonConfig.of(state.address, state.token, state.label)
        Background.run(
            work = {
                if (!pairing.pair(client(config), config)) error(messages.tokenNotSaved)
                config
            },
            done = { result ->
                update { it.copy(busy = false) }
                result.fold(
                    onSuccess = onPaired,
                    onFailure = { error -> update { it.copy(message = error.message ?: messages.unreachable) } },
                )
            },
        )
    }
}

package com.orthiclabs.rightkit.android.agent

sealed interface AgentScreen {
    data object Modes : AgentScreen
    data object ThisPhone : AgentScreen
    data object Pairing : AgentScreen
    data object Sessions : AgentScreen
    data class Session(val sessionId: String, val readOnly: Boolean) : AgentScreen
}

data class AgentNavigationState(
    val paired: DaemonConfig?,
    val screen: AgentScreen = AgentScreen.Modes,
) {
    val canGoBack: Boolean get() = screen != AgentScreen.Modes
}

/** Which screen is shown and which computer is paired. */
class AgentNavigation(private val pairing: PairingStore) :
    StateHolder<AgentNavigationState>(AgentNavigationState(pairing.load())) {

    /** A session returns to the list; every other screen returns to the mode choice. */
    fun back() = show(if (state.screen is AgentScreen.Session) AgentScreen.Sessions else AgentScreen.Modes)

    fun openModes() = show(AgentScreen.Modes)

    fun openThisPhone() = show(AgentScreen.ThisPhone)

    /** Pairing comes first when no computer is paired. */
    fun openComputer() = show(if (state.paired == null) AgentScreen.Pairing else AgentScreen.Sessions)

    fun openSessions() = show(AgentScreen.Sessions)

    fun openSession(sessionId: String, readOnly: Boolean) = show(AgentScreen.Session(sessionId, readOnly))

    fun paired(config: DaemonConfig) = update { it.copy(paired = config, screen = AgentScreen.Sessions) }

    fun forget() {
        pairing.clear()
        update { it.copy(paired = null, screen = AgentScreen.Modes) }
    }

    private fun show(screen: AgentScreen) = update { it.copy(screen = screen) }
}

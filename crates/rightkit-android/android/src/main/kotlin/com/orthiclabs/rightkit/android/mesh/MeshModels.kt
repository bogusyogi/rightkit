package com.orthiclabs.rightkit.android.mesh

public data class Peer(
    public val id: String,
    public val endpointId: String,
    public val name: String,
    public val platform: String,
    public val relayUrl: String?,
    public val pairedAtMs: Long,
)

public data class PeerList(public val peers: List<Peer>, public val resumeError: MeshLinkException?)

public data class PairingPrompt(
    public val id: String,
    public val hostName: String,
    public val hostDeviceId: String,
    public val hostPlatform: String,
    public val fingerprint: String,
    public val expiresAtMs: Long,
)

public enum class PeerState(public val wire: String) {
    Connecting("connecting"), Direct("direct"), Relayed("relayed"), Offline("offline");

    public companion object {
        public fun of(wire: String?): PeerState = entries.firstOrNull { it.wire == wire } ?: Offline
    }
}

public class MeshLinkException(
    public val code: String,
    override val message: String,
    public val retryable: Boolean = false,
) : Exception(message)

/**
 * The user-facing texts the mesh layer reports. The host supplies every one; RightKit ships none.
 * [invalidPairing]: a scanned text that is not a pairing code. [nativeUnavailable]: the native library is not
 * part of the build. [libraryReturnedNothing]: the library returned no result. [libraryFailed]: the library
 * reported a failure without a message. [seedNotStored]: the sealed identity seed could not be written.
 */
public data class MeshWording(
    public val invalidPairing: String,
    public val nativeUnavailable: String,
    public val libraryReturnedNothing: String,
    public val libraryFailed: String,
    public val seedNotStored: String,
)

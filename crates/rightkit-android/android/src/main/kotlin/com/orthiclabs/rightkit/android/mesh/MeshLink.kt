package com.orthiclabs.rightkit.android.mesh

import android.content.Context
import android.os.Build
import android.provider.Settings
import java.io.File
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONObject

/**
 * The device's mesh identity, pairing, peer list and streams over the native mesh library.
 *
 * The host passes what is its own: [stateDirectory], [relayUrl], [deviceName], the pairing ALPN and
 * URI schemes, the native library name [nativeLibraryName], the keystore key name [seedAlias], the file
 * name of the sealed seed [seedFileName], and every text it reports ([wording]).
 */
public class MeshLink(
    context: Context,
    private val stateDirectory: File,
    private val relayUrl: String?,
    private val deviceName: String,
    private val pairingAlpn: String,
    private val uriSchemes: List<String> = emptyList(),
    nativeLibraryName: String,
    seedAlias: String,
    seedFileName: String,
    wording: MeshWording,
) {
    private val native = NativeMesh(nativeLibraryName, wording)
    private val invalidPairingMessage = wording.invalidPairing
    private val seeds = SeedStore(context.applicationContext, seedFileName, seedAlias, wording.seedNotStored)
    private val startLock = Mutex()
    @Volatile private var started = false
    @Volatile private var ownDeviceId: String? = null

    public companion object {
        public const val MAX_BODY_BYTES: Int = 262_144

        /** True when the native library named [libraryName] can be loaded in this build. */
        public fun nativeAvailable(libraryName: String): Boolean = NativeMesh.loadLibrary(libraryName) != null
    }

    private suspend fun ensureStarted() {
        if (started) return
        startLock.withLock {
            if (started) return
            withContext(Dispatchers.IO) {
                stateDirectory.mkdirs()
                val seed = seeds.loadOrCreate()
                try {
                    ownDeviceId = native.start(
                        stateDirectory.absolutePath, relayUrl, deviceName, seed, pairingAlpn
                    ).optString("deviceId").takeIf { it.isNotEmpty() }
                } finally {
                    seed.fill(0)
                }
            }
            started = true
        }
    }

    private suspend fun <T> io(work: () -> T): T {
        ensureStarted()
        return withContext(Dispatchers.IO) { work() }
    }

    public suspend fun deviceId(): String? {
        ensureStarted()
        return ownDeviceId
    }

    public suspend fun beginPairing(uri: String): PairingPrompt {
        val scheme = uri.substringBefore("://", "").lowercase()
        if (scheme.isEmpty() || (scheme != "meshlink" && scheme !in uriSchemes.map { it.lowercase() })) {
            throw MeshLinkException("invalid_uri", invalidPairingMessage)
        }
        val j = io { native.pairBegin(uri) }
        return PairingPrompt(
            id = j.getString("pairingId"),
            hostName = j.optString("hostName"),
            hostDeviceId = j.optString("hostDeviceId"),
            hostPlatform = j.optString("hostPlatform"),
            fingerprint = j.optString("fingerprint"),
            expiresAtMs = j.optLong("expiresAtMs"),
        )
    }

    public suspend fun completePairing(id: String, code: String): Peer =
        peer(io { native.pairCode(id, code) }.getJSONObject("peer"))

    public suspend fun cancelPairing(id: String) {
        runCatching { io { native.pairCancel(id) } }
    }

    public suspend fun peerList(): PeerList {
        val reply = io { native.peers() }
        val array = reply.getJSONArray("peers")
        return PeerList(
            peers = List(array.length()) { peer(array.getJSONObject(it)) },
            resumeError = reply.optJSONObject("resumeError")?.let {
                MeshLinkException(it.getString("code"), it.getString("message"))
            },
        )
    }

    public suspend fun unpair(peer: Peer) {
        io { native.unpair(peer.id) }
    }

    public suspend fun request(peer: Peer, alpn: String, body: ByteArray, timeoutSecs: Int = 30): ByteArray =
        io { native.request(peer.id, alpn, body, timeoutSecs).body }

    public fun stream(
        peer: Peer,
        alpn: String,
        reconnect: Boolean = true,
        open: suspend () -> ByteArray,
    ): Flow<ByteArray> = flow {
        var backoff = 1_000L
        while (true) {
            var id = -1L
            try {
                val first = open()
                id = io { native.streamOpen(peer.id, alpn, first) }.getLong("streamId")
                backoff = 1_000L
                loop@ while (true) {
                    val r = withContext(Dispatchers.IO) { native.streamNext(id, 1_000) }
                    when (r.json.optString("event")) {
                        "frame" -> emit(r.body)
                        "end" -> { id = -1L; break@loop }
                        else -> Unit
                    }
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: MeshLinkException) {
                id = -1L
                if (!e.retryable || !reconnect) throw e
            } finally {
                if (id >= 0) withContext(NonCancellable + Dispatchers.IO) { runCatching { native.streamClose(id) } }
            }
            if (!reconnect) return@flow
            delay(backoff)
            backoff = (backoff * 2).coerceAtMost(30_000L)
        }
    }

    public fun peerState(peer: Peer): Flow<PeerState> = flow {
        while (true) {
            val state = try {
                PeerState.of(io { native.peerState(peer.id) }.optString("state"))
            } catch (e: MeshLinkException) {
                PeerState.Offline
            }
            emit(state)
            delay(3_000)
        }
    }.distinctUntilChanged().flowOn(Dispatchers.IO)

    public suspend fun stop() {
        if (!started) return
        withContext(Dispatchers.IO) { runCatching { native.stop() } }
        started = false
    }

    private fun peer(j: JSONObject) = Peer(
        id = j.getString("deviceId"),
        endpointId = j.optString("endpointId"),
        name = j.optString("name"),
        platform = j.optString("platform"),
        relayUrl = j.optString("relay").takeIf { it.isNotEmpty() && it != "null" },
        pairedAtMs = j.optLong("pairedAtMs"),
    )
}

/** The device name a mesh peer shows: the system's device name, else the model. */
public object MeshDevice {
    public fun displayName(context: Context): String =
        Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)
            ?.takeIf { it.isNotBlank() } ?: Build.MODEL

    /** The installed version name of the host app; empty when it cannot be read. */
    public fun appVersion(context: Context): String =
        runCatching { context.packageManager.getPackageInfo(context.packageName, 0).versionName }.getOrNull() ?: ""
}

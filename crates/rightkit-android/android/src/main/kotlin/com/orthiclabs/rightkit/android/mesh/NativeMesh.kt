package com.orthiclabs.rightkit.android.mesh

import com.sun.jna.Library
import com.sun.jna.Native
import com.sun.jna.Pointer
import com.sun.jna.ptr.LongByReference
import com.sun.jna.ptr.PointerByReference
import org.json.JSONObject

@Suppress("FunctionName", "LocalVariableName")
internal interface RkMesh : Library {
    fun rkmesh_start(stateDir: String, relay: String?, deviceName: String, seed32: ByteArray, pairAlpn: String): Pointer?
    fun rkmesh_pair_begin(uri: String): Pointer?
    fun rkmesh_pair_code(pairingId: String, code: String): Pointer?
    fun rkmesh_pair_cancel(pairingId: String): Pointer?
    fun rkmesh_peers(): Pointer?
    fun rkmesh_request(
        peer: String, alpn: String, body: ByteArray, bodyLen: Long, timeoutSecs: Int,
        outBody: PointerByReference, outLen: LongByReference,
    ): Pointer?
    fun rkmesh_stream_open(peer: String, alpn: String, body: ByteArray, bodyLen: Long): Pointer?
    fun rkmesh_stream_next(streamId: Long, timeoutMs: Int, outBody: PointerByReference, outLen: LongByReference): Pointer?
    fun rkmesh_stream_close(streamId: Long): Pointer?
    fun rkmesh_peer_state(peer: String): Pointer?
    fun rkmesh_unpair(peer: String): Pointer?
    fun rkmesh_stop(): Pointer?
    fun rkmesh_free_string(s: Pointer)
    fun rkmesh_free_bytes(p: Pointer, len: Long)
}

internal class Reply(val json: JSONObject, val body: ByteArray)

/**
 * The JNA binding of the mesh C interface. [libraryName] is the native library the host ships
 * (without the `lib` prefix and `.so` suffix); [wording] supplies the texts a call reports.
 */
internal class NativeMesh(libraryName: String, private val wording: MeshWording) {
    private val lib: RkMesh? = loadLibrary(libraryName)

    val available: Boolean get() = lib != null

    private fun ffi(): RkMesh = lib ?: throw MeshLinkException("native_unavailable", wording.nativeUnavailable)

    private fun parse(ptr: Pointer?, ffi: RkMesh): JSONObject {
        if (ptr == null) throw MeshLinkException("internal", wording.libraryReturnedNothing)
        val text = try { ptr.getString(0, "UTF-8") } finally { ffi.rkmesh_free_string(ptr) }
        val json = JSONObject(text)
        if (!json.optBoolean("ok", false)) {
            throw MeshLinkException(
                json.optString("code", "internal"),
                json.optString("message", wording.libraryFailed),
                json.optBoolean("retryable", false),
            )
        }
        return json
    }

    private fun take(out: PointerByReference, len: LongByReference, ffi: RkMesh): ByteArray {
        val p = out.value ?: return ByteArray(0)
        val n = len.value
        return try { p.getByteArray(0, n.toInt()) } finally { ffi.rkmesh_free_bytes(p, n) }
    }

    fun start(stateDir: String, relay: String?, name: String, seed: ByteArray, pairAlpn: String): JSONObject {
        val f = ffi()
        return parse(f.rkmesh_start(stateDir, relay, name, seed, pairAlpn), f)
    }

    fun pairBegin(uri: String): JSONObject = ffi().let { parse(it.rkmesh_pair_begin(uri), it) }
    fun pairCode(id: String, code: String): JSONObject = ffi().let { parse(it.rkmesh_pair_code(id, code), it) }
    fun pairCancel(id: String): JSONObject = ffi().let { parse(it.rkmesh_pair_cancel(id), it) }
    fun peers(): JSONObject = ffi().let { parse(it.rkmesh_peers(), it) }
    fun unpair(peer: String): JSONObject = ffi().let { parse(it.rkmesh_unpair(peer), it) }
    fun peerState(peer: String): JSONObject = ffi().let { parse(it.rkmesh_peer_state(peer), it) }
    fun stop(): JSONObject = ffi().let { parse(it.rkmesh_stop(), it) }
    fun streamClose(id: Long): JSONObject = ffi().let { parse(it.rkmesh_stream_close(id), it) }

    fun request(peer: String, alpn: String, body: ByteArray, timeoutSecs: Int): Reply {
        val f = ffi()
        val out = PointerByReference()
        val len = LongByReference()
        val json = parse(f.rkmesh_request(peer, alpn, body, body.size.toLong(), timeoutSecs, out, len), f)
        return Reply(json, take(out, len, f))
    }

    fun streamOpen(peer: String, alpn: String, body: ByteArray): JSONObject {
        val f = ffi()
        return parse(f.rkmesh_stream_open(peer, alpn, body, body.size.toLong()), f)
    }

    fun streamNext(id: Long, timeoutMs: Int): Reply {
        val f = ffi()
        val out = PointerByReference()
        val len = LongByReference()
        val json = parse(f.rkmesh_stream_next(id, timeoutMs, out, len), f)
        return Reply(json, take(out, len, f))
    }

    companion object {
        /** The bound library named [libraryName], or null when it cannot be loaded in this build. */
        fun loadLibrary(libraryName: String): RkMesh? = try {
            Native.load(libraryName, RkMesh::class.java)
        } catch (_: Throwable) {
            null
        }
    }
}

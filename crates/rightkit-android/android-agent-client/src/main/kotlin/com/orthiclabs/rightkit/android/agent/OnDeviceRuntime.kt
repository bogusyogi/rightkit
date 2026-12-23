package com.orthiclabs.rightkit.android.agent

import org.json.JSONArray
import org.json.JSONObject

/** The mobile runtime's native calls. The host implements this over its own JNI declarations. */
interface NativeRuntime {
    val isLoaded: Boolean
    val loadError: String?

    fun runtimeNew(configJson: String): String
    fun runtimeFree(handle: Long)
    fun runtimeSubmit(handle: Long, text: String): Int
    fun runtimeInterrupt(handle: Long)
    fun runtimeDrainEvents(handle: Long): String?
    fun runtimePendingApprovals(handle: Long): String?
    fun runtimeResolveApproval(handle: Long, toolCallId: String, approved: Boolean): Int
    fun runtimeResolveQuestion(handle: Long, questionId: String, answersJson: String): Int
    fun runtimeResolvePlan(handle: Long, planId: String, approved: Boolean): Int
    fun runtimeLastError(handle: Long): String?
}

class OnDeviceRuntime private constructor(
    private val native: NativeRuntime,
    private var handle: Long,
) : AutoCloseable {

    companion object {
        fun start(native: NativeRuntime, configJson: String): Result<OnDeviceRuntime> {
            if (!native.isLoaded) {
                return Result.failure(IllegalStateException(native.loadError ?: "engine not loaded"))
            }
            val reply = JSONObject(native.runtimeNew(configJson))
            return if (reply.has("handle")) {
                Result.success(OnDeviceRuntime(native, reply.getLong("handle")))
            } else {
                Result.failure(IllegalStateException(reply.optString("error", "the runtime did not start")))
            }
        }
    }

    val isOpen: Boolean get() = handle != 0L

    fun submit(text: String): Int = guarded { native.runtimeSubmit(handle, text) }

    fun interrupt() = guarded { native.runtimeInterrupt(handle) }

    fun drainEvents(): JSONArray = JSONArray(native.runtimeDrainEvents(handle).orEmpty().ifEmpty { "[]" })

    fun pendingApprovals(): JSONArray = JSONArray(native.runtimePendingApprovals(handle).orEmpty().ifEmpty { "[]" })

    fun resolveApproval(toolCallId: String, approved: Boolean): Int =
        guarded { native.runtimeResolveApproval(handle, toolCallId, approved) }

    fun resolveQuestion(questionId: String, answersJson: String): Int =
        guarded { native.runtimeResolveQuestion(handle, questionId, answersJson) }

    fun resolvePlan(planId: String, approved: Boolean): Int =
        guarded { native.runtimeResolvePlan(handle, planId, approved) }

    fun lastError(): String? = guarded { native.runtimeLastError(handle) }

    override fun close() {
        if (handle != 0L) {
            native.runtimeFree(handle)
            handle = 0L
        }
    }

    private inline fun <T> guarded(call: () -> T): T {
        check(isOpen) { "the on-device runtime is closed" }
        return call()
    }
}

package com.orthiclabs.rightkit.android.dictation

import android.content.Context
import java.io.File

/**
 * The calls a dictation needs from a speech engine. A host adapts its generated UniFFI object
 * (`DictationCore` of rightkit-dictation-ffi, feature `session`) to this.
 */
interface DictationEngine {
    fun isModelLoaded(): Boolean
    fun loadModel(path: String)
    fun sessionStart()
    fun pushPcm(samples: List<Short>)

    /** The transcript text of the finished session. Blocking. */
    fun sessionFinish(): String
}

/** Holds the one engine of a process, created on first use, and loads its model on demand. */
class DictationEngineHolder(
    val modelDir: File,
    private val missingModelMessage: (File) -> String,
    private val create: () -> DictationEngine,
) {
    private var engine: DictationEngine? = null

    @Synchronized
    fun get(): DictationEngine = engine ?: create().also { engine = it }

    /** Blocking and heavy on the first call. */
    @Synchronized
    fun ensureModel(): DictationEngine {
        val e = get()
        if (!e.isModelLoaded()) {
            check(modelDir.isDirectory) { missingModelMessage(modelDir) }
            e.loadModel(modelDir.absolutePath)
        }
        return e
    }
}

/**
 * The one [DictationEngineHolder] of a process, shared by everything that dictates. Keep one
 * instance in a top-level `object`. The model lives at [modelSubdirectory] under `filesDir`.
 */
class ProcessDictationEngine(
    private val modelSubdirectory: String,
    private val missingModelMessage: (File) -> String,
    private val create: (filesDir: String, nativeLibraryDir: String) -> DictationEngine,
) {
    private var holder: DictationEngineHolder? = null

    fun holder(context: Context): DictationEngineHolder {
        val app = context.applicationContext
        return holder(app.filesDir, app.applicationInfo.nativeLibraryDir)
    }

    @Synchronized
    fun holder(filesDir: File, nativeLibraryDir: String): DictationEngineHolder =
        holder ?: DictationEngineHolder(File(filesDir, modelSubdirectory), missingModelMessage) {
            create(filesDir.absolutePath, nativeLibraryDir)
        }.also { holder = it }
}

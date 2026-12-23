package com.orthiclabs.rightkit.android.agent

data class DaemonConfig(
    val base: String,
    val token: String,
    val label: String,
    val targetKind: TargetKind = TargetKind.COMPUTER,
) {
    /** The names are stored by [PairingStore]; the host supplies what it shows for each. */
    enum class TargetKind { COMPUTER, CLOUD }

    val usesTls: Boolean get() = base.startsWith("https://", ignoreCase = true)

    companion object {
        fun of(base: String, token: String, label: String = "", targetKind: TargetKind = TargetKind.COMPUTER): DaemonConfig {
            val normalized = base.trim().trimEnd('/')
            val trimmedLabel = label.trim()
            return DaemonConfig(
                base = normalized,
                token = token.trim(),
                label = trimmedLabel.ifEmpty { hostLabel(normalized) },
                targetKind = targetKind,
            )
        }

        /** A plain http address that names somewhere other than this device. */
        fun isUnencryptedRemote(address: String): Boolean =
            address.trim().startsWith("http://", ignoreCase = true) &&
                !address.contains("localhost", ignoreCase = true)

        private fun hostLabel(base: String): String =
            base.substringAfter("://").substringBefore('/').substringBefore(':')
    }
}

import Foundation

/// The defaults keys of a transcript ledger. They are the host's persisted format.
public struct TranscriptLedgerKeys: Sendable {
    public var cloudScope: String
    public var tombstones: String
    public var aliases: String
    public var pendingCloudDeletionIDs: String
    public var mutationEpoch: String
    public var latestTranscript: String
    public var latestRawTranscript: String
    public var latestSessionID: String
    public var latestRecordID: String
    public var recentRawTranscripts: String
    public var recentRecords: String
    public var selectedPolishMode: String
    public var advancedCleanupEnabled: String
    public var aiPolishEnabled: String

    public init(
        cloudScope: String,
        tombstones: String,
        aliases: String,
        pendingCloudDeletionIDs: String,
        mutationEpoch: String,
        latestTranscript: String,
        latestRawTranscript: String,
        latestSessionID: String,
        latestRecordID: String,
        recentRawTranscripts: String,
        recentRecords: String,
        selectedPolishMode: String,
        advancedCleanupEnabled: String,
        aiPolishEnabled: String
    ) {
        self.cloudScope = cloudScope
        self.tombstones = tombstones
        self.aliases = aliases
        self.pendingCloudDeletionIDs = pendingCloudDeletionIDs
        self.mutationEpoch = mutationEpoch
        self.latestTranscript = latestTranscript
        self.latestRawTranscript = latestRawTranscript
        self.latestSessionID = latestSessionID
        self.latestRecordID = latestRecordID
        self.recentRawTranscripts = recentRawTranscripts
        self.recentRecords = recentRecords
        self.selectedPolishMode = selectedPolishMode
        self.advancedCleanupEnabled = advancedCleanupEnabled
        self.aiPolishEnabled = aiPolishEnabled
    }
}

public struct TranscriptLedgerConfiguration: Sendable {
    public var appGroup: String
    public var lockName: String
    public var keys: TranscriptLedgerKeys
    public var maxRecentTranscripts: Int
    /// `(raw, modeName, defaults)` to display text.
    public var polish: @Sendable (String, String, UserDefaults?) -> String
    public var trace: @Sendable (String, [String: Any]) -> Void
    /// Names the host in the system log when the App Group cannot be opened. Nil: nothing is logged.
    public var logName: String?

    public init(
        appGroup: String,
        lockName: String,
        keys: TranscriptLedgerKeys,
        maxRecentTranscripts: Int,
        polish: @escaping @Sendable (String, String, UserDefaults?) -> String,
        trace: @escaping @Sendable (String, [String: Any]) -> Void = { _, _ in },
        logName: String? = nil
    ) {
        self.appGroup = appGroup
        self.lockName = lockName
        self.keys = keys
        self.maxRecentTranscripts = maxRecentTranscripts
        self.polish = polish
        self.trace = trace
        self.logName = logName
    }
}

/// Recent transcripts in App Group defaults, shared by the app and its extensions: latest-text cache,
/// deletion tombstones, cloud record aliases and pending cloud deletions, per cloud account scope.
public struct TranscriptLedger: @unchecked Sendable {
    public let defaults: UserDefaults?
    public let configuration: TranscriptLedgerConfiguration
    public let isAvailable: Bool

    public init(defaults: UserDefaults?, configuration: TranscriptLedgerConfiguration) {
        self.defaults = defaults
        self.configuration = configuration
        isAvailable = defaults != nil
        if defaults == nil, let logName = configuration.logName {
            NSLog(
                "[%@] shared_store_app_group_unavailable app_group=%@ process=%@",
                logName,
                configuration.appGroup,
                ProcessInfo.processInfo.processName
            )
        }
    }

    public var cloudSyncScope: String? {
        guard let value = defaults?.string(forKey: configuration.keys.cloudScope)?
            .trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty else {
            return nil
        }
        return value
    }

    @discardableResult
    public func activateCloudScope(_ scope: String) -> Bool {
        let normalized = scope.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !normalized.isEmpty else { return false }
        return withExclusiveTranscriptLock {
            guard let defaults = synchronizeForTranscriptMutation() else {
                configuration.trace("cloud_scope_activate_failed", ["stage": "defaults_refresh"])
                return false
            }
            defaults.set(normalized, forKey: configuration.keys.cloudScope)
            let synchronized = defaults.synchronize()
            let persisted = cloudSyncScope == normalized
            if !persisted {
                configuration.trace("cloud_scope_activate_failed", [
                    "stage": "scope_readback", "synchronized": synchronized,
                    "scope_present": cloudSyncScope != nil,
                ])
            }
            return persisted
        } ?? false
    }

    @discardableResult
    public func deactivateCloudScope(ifMatches expected: String?) -> Bool {
        guard let expected = expected?.trimmingCharacters(in: .whitespacesAndNewlines), !expected.isEmpty else {
            return false
        }
        return withExclusiveTranscriptLock {
            guard let defaults = synchronizeForTranscriptMutation(), cloudSyncScope == expected else {
                return false
            }
            defaults.removeObject(forKey: configuration.keys.cloudScope)
            defaults.synchronize()
            return cloudSyncScope == nil
        } ?? false
    }

    private func ledgerKey(_ base: String) -> String {
        guard let scope = cloudSyncScope else { return base }
        return "\(base).scope.\(scope)"
    }

    private var transcriptTombstonesStorageKey: String {
        ledgerKey(configuration.keys.tombstones)
    }

    private var transcriptAliasesStorageKey: String {
        ledgerKey(configuration.keys.aliases)
    }

    private var pendingCloudDeletionIDsStorageKey: String {
        ledgerKey(configuration.keys.pendingCloudDeletionIDs)
    }

    /// Runs `body` under the App Group's cross-process lock; `nil` when the lock is unavailable.
    public func withExclusiveTranscriptLock<T>(_ body: () -> T) -> T? {
        let group = AppGroupConfiguration(
            groupID: configuration.appGroup,
            lockName: configuration.lockName,
            defaultsOverride: defaults
        )
        let result = AppGroupFileLock.withExclusiveLock(group, body)
        if result == nil {
            configuration.trace("shared_store_lock_failed", ["error": "lock_unavailable"])
        }
        return result
    }

    private func synchronizeForTranscriptMutation() -> UserDefaults? {
        guard let defaults else {
            configuration.trace("shared_store_refresh_failed", ["reason": "defaults_unavailable"])
            return nil
        }
        if !defaults.synchronize() {
            configuration.trace("shared_store_refresh_failed", ["reason": "synchronize_false"])
        }
        return defaults
    }

    /// False when a stored deletion ledger cannot be decoded; it reads as empty, so writing
    /// would replace every earlier entry.
    private var deletionLedgerIsReadable: Bool {
        let readable = isAbsentOrDecodes([String: TranscriptTombstone].self, forKey: transcriptTombstonesStorageKey)
            && isAbsentOrDecodes([String: [String]].self, forKey: transcriptAliasesStorageKey)
        if !readable { configuration.trace("shared_store_ledger_write_blocked", [:]) }
        return readable
    }

    private func isAbsentOrDecodes<T: Decodable>(_ type: T.Type, forKey key: String) -> Bool {
        guard let stored = defaults?.object(forKey: key) else { return true }
        guard let data = stored as? Data else { return false }
        return (try? JSONDecoder().decode(type, from: data)) != nil
    }

    public var transcriptTombstones: [UUID: TranscriptTombstone] {
        tombstones(forKey: transcriptTombstonesStorageKey)
    }

    public var legacyLocalDeletionIDs: Set<UUID> {
        Set(tombstones(forKey: configuration.keys.tombstones).keys)
    }

    private func tombstones(forKey key: String) -> [UUID: TranscriptTombstone] {
        guard let data = defaults?.data(forKey: key) else { return [:] }
        guard let values = try? JSONDecoder().decode([String: TranscriptTombstone].self, from: data) else {
            configuration.trace("shared_store_tombstones_decode_failed", ["bytes": data.count])
            return [:]
        }
        return values.reduce(into: [UUID: TranscriptTombstone]()) { result, pair in
            guard let id = UUID(uuidString: pair.key), pair.value.id == id else { return }
            result[id] = pair.value
        }
    }

    public var transcriptMutationEpoch: UInt64 {
        if let value = defaults?.object(forKey: configuration.keys.mutationEpoch) as? NSNumber {
            return value.uint64Value
        }
        return 0
    }

    public var transcriptAliases: [UUID: Set<String>] {
        guard let data = defaults?.data(forKey: transcriptAliasesStorageKey) else { return [:] }
        guard let values = try? JSONDecoder().decode([String: [String]].self, from: data) else {
            configuration.trace("shared_store_aliases_decode_failed", ["bytes": data.count])
            return [:]
        }
        return values.reduce(into: [UUID: Set<String>]()) { result, pair in
            guard let id = UUID(uuidString: pair.key) else { return }
            result[id] = Set(pair.value)
        }
    }

    public func knownTranscriptAliases(for id: UUID) -> Set<String> {
        Set(transcriptAliases[id] ?? []).union(transcriptTombstones[id]?.remoteRecordNames ?? [])
    }

    public func isTranscriptDeleted(_ id: UUID) -> Bool {
        transcriptTombstones[id] != nil || legacyLocalDeletionIDs.contains(id)
    }

    public var pendingCloudDeletionIDs: Set<UUID> {
        Set((defaults?.stringArray(forKey: pendingCloudDeletionIDsStorageKey) ?? []).compactMap(UUID.init(uuidString:)))
    }

    @discardableResult
    public func markTranscriptsDeleted(
        _ ids: Set<UUID>,
        aliases: [UUID: Set<String>] = [:],
        deletedAt: Date = Date()
    ) -> Int {
        guard !ids.isEmpty else { return 0 }
        return withExclusiveTranscriptLock {
            markTranscriptsDeletedLocked(ids, aliases: aliases, deletedAt: deletedAt)
        } ?? 0
    }

    private func markTranscriptsDeletedLocked(
        _ ids: Set<UUID>,
        aliases: [UUID: Set<String>],
        deletedAt: Date
    ) -> Int {
        guard synchronizeForTranscriptMutation() != nil, deletionLedgerIsReadable else { return 0 }
        var values = transcriptTombstones
        let oldEpoch = transcriptMutationEpoch
        let oldLatest = latestTranscriptRecordID
        var records = recentTranscriptRecords
        records.removeAll { ids.contains($0.id) }
        for id in ids {
            let prior = values[id]
            let names = knownTranscriptAliases(for: id)
                .union(prior?.remoteRecordNames ?? [])
                .union(aliases[id] ?? [])
            values[id] = TranscriptTombstone(
                id: id,
                deletedAt: max(prior?.deletedAt ?? .distantPast, deletedAt),
                remoteRecordNames: names.sorted()
            )
        }
        persistTombstones(values)
        guard mergeTranscriptAliasesLocked(ids.reduce(into: [UUID: Set<String>]()) { result, id in
            result[id] = aliases[id] ?? []
        }) else { return 0 }
        var pending = pendingCloudDeletionIDs
        pending.formUnion(ids)
        defaults?.set(pending.map(\.uuidString).sorted(), forKey: pendingCloudDeletionIDsStorageKey)
        persist(records: records)
        if oldLatest.map(ids.contains) ?? false || records.isEmpty {
            refreshLatestCache(from: records.first)
        }
        bumpTranscriptMutationEpoch()
        defaults?.synchronize()
        let persisted = ids.allSatisfy { transcriptTombstones[$0] != nil } &&
            ids.isSubset(of: pendingCloudDeletionIDs) &&
            recentTranscriptRecords.allSatisfy { !ids.contains($0.id) } &&
            transcriptMutationEpoch == oldEpoch &+ 1
        guard persisted else { return 0 }
        return ids.count
    }

    @discardableResult
    public func acknowledgeCloudDeletions(_ ids: Set<UUID>) -> Bool {
        guard !ids.isEmpty else { return true }
        return withExclusiveTranscriptLock {
            acknowledgeCloudDeletionsLocked(ids)
        } ?? false
    }

    private func acknowledgeCloudDeletionsLocked(_ ids: Set<UUID>) -> Bool {
        guard let defaults = synchronizeForTranscriptMutation() else { return false }
        var pending = pendingCloudDeletionIDs
        pending.subtract(ids)
        defaults.set(pending.map(\.uuidString).sorted(), forKey: pendingCloudDeletionIDsStorageKey)
        defaults.synchronize()
        return ids.isDisjoint(with: pendingCloudDeletionIDs)
    }

    @discardableResult
    public func applyCloudTranscriptDeletions(
        _ ids: Set<UUID>,
        aliases: [UUID: Set<String>] = [:],
        deletedAt: Date = Date()
    ) -> Int {
        guard !ids.isEmpty else { return 0 }
        return withExclusiveTranscriptLock {
            let persisted = markTranscriptsDeletedLocked(ids, aliases: aliases, deletedAt: deletedAt)
            guard persisted == ids.count else { return persisted }
            guard acknowledgeCloudDeletionsLocked(ids) else { return 0 }
            return persisted
        } ?? 0
    }

    @discardableResult
    public func mergeTranscriptAliases(_ aliases: [UUID: Set<String>]) -> Bool {
        guard !aliases.isEmpty else { return true }
        return withExclusiveTranscriptLock {
            mergeTranscriptAliasesLocked(aliases)
        } ?? false
    }

    private func mergeTranscriptAliasesLocked(_ aliases: [UUID: Set<String>]) -> Bool {
        guard let defaults = synchronizeForTranscriptMutation(), deletionLedgerIsReadable else { return false }
        var known = transcriptAliases
        var values = transcriptTombstones
        var aliasesChanged = false
        var tombstonesChanged = false
        var tombstonedIDsWithNewAliases = Set<UUID>()
        for (id, names) in aliases {
            let mergedKnown = Set(known[id] ?? []).union(names)
            if mergedKnown != known[id] {
                known[id] = mergedKnown
                aliasesChanged = true
            }
            guard var tombstone = values[id] else { continue }
            let merged = Set(tombstone.remoteRecordNames).union(names).sorted()
            guard merged != tombstone.remoteRecordNames else { continue }
            tombstone.remoteRecordNames = merged
            values[id] = tombstone
            tombstonesChanged = true
            tombstonedIDsWithNewAliases.insert(id)
        }
        if aliasesChanged { persistAliases(known) }
        if tombstonesChanged { persistTombstones(values) }
        if !tombstonedIDsWithNewAliases.isEmpty {
            var pending = pendingCloudDeletionIDs
            pending.formUnion(tombstonedIDsWithNewAliases)
            defaults.set(pending.map { $0.uuidString }.sorted(), forKey: pendingCloudDeletionIDsStorageKey)
        }
        defaults.synchronize()
        let aliasesPersisted = aliases.allSatisfy { pair in
            let id = pair.key
            let names = pair.value
            guard names.isSubset(of: transcriptAliases[id] ?? []) else { return false }
            guard let tombstone = transcriptTombstones[id] else { return true }
            return names.isSubset(of: Set(tombstone.remoteRecordNames))
        }
        let pendingPersisted = tombstonedIDsWithNewAliases.isSubset(of: pendingCloudDeletionIDs)
        return aliasesPersisted && pendingPersisted
    }

    public func isTranscriptMutationEpochCurrent(_ epoch: UInt64) -> Bool {
        transcriptMutationEpoch == epoch
    }

    private func bumpTranscriptMutationEpoch() {
        defaults?.set(transcriptMutationEpoch &+ 1, forKey: configuration.keys.mutationEpoch)
    }

    private func persistTombstones(_ values: [UUID: TranscriptTombstone]) {
        let encoded = values.reduce(into: [String: TranscriptTombstone]()) {
            $0[$1.key.uuidString] = $1.value
        }
        if let data = try? JSONEncoder().encode(encoded) {
            defaults?.set(data, forKey: transcriptTombstonesStorageKey)
        }
    }

    private func persistAliases(_ values: [UUID: Set<String>]) {
        let encoded = values.reduce(into: [String: [String]]()) {
            $0[$1.key.uuidString] = $1.value.sorted()
        }
        if let data = try? JSONEncoder().encode(encoded) {
            defaults?.set(data, forKey: transcriptAliasesStorageKey)
        }
    }

    public var latestTranscript: String {
        if let id = latestTranscriptRecordID, isTranscriptDeleted(id) { return "" }
        return defaults?.string(forKey: configuration.keys.latestTranscript) ?? ""
    }

    public var latestTranscriptDogfoodSessionID: String {
        if let id = latestTranscriptRecordID, isTranscriptDeleted(id) { return "" }
        return defaults?.string(forKey: configuration.keys.latestSessionID) ?? ""
    }

    public var latestTranscriptRecordID: UUID? {
        if let value = defaults?.string(forKey: configuration.keys.latestRecordID),
           let id = UUID(uuidString: value) {
            return id
        }
        return recentTranscriptRecords.first?.id
    }

    public var recentTranscripts: [String] {
        return recentTranscriptRecords.map { polish($0.rawText, mode: selectedPolishModeName) }
    }

    public var displayTranscripts: [String] {
        displayTranscriptRecords.map(\.text)
    }

    public var displayTranscriptRecords: [DisplayTranscript] {
        let mode = selectedPolishModeName
        let records = recentTranscriptRecords
        var transcripts = records.map {
            DisplayTranscript(
                id: $0.id,
                text: polish($0.rawText, mode: mode),
                createdAt: $0.createdAt,
                dogfoodSessionID: $0.dogfoodSessionID,
                engine: $0.engine
            )
        }
        let latest = latestTranscript
        guard !latest.isEmpty, let index = latestRecordIndex(in: records) else { return transcripts }
        transcripts[index] = DisplayTranscript(
            id: transcripts[index].id,
            text: latest,
            createdAt: transcripts[index].createdAt,
            dogfoodSessionID: transcripts[index].dogfoodSessionID ?? latestTranscriptDogfoodSessionID,
            engine: transcripts[index].engine
        )
        return transcripts
    }

    /// The record the latest-text cache was saved with. It is not the newest one when a late
    /// recording (a watch transfer) carries its older start time. A ledger with no stored
    /// record id falls back to the newest record.
    private func latestRecordIndex(in records: [TranscriptLedgerRecord]) -> Int? {
        if let value = defaults?.string(forKey: configuration.keys.latestRecordID),
           let id = UUID(uuidString: value) {
            return records.firstIndex { $0.id == id }
        }
        return records.isEmpty ? nil : 0
    }

    public func displayTranscriptRecord(id: UUID) -> DisplayTranscript? {
        let records = recentTranscriptRecords
        guard let index = records.firstIndex(where: { $0.id == id }) else { return nil }
        let record = records[index]
        let latest = latestTranscript
        if index == latestRecordIndex(in: records), !latest.isEmpty {
            return DisplayTranscript(
                id: record.id,
                text: latest,
                createdAt: record.createdAt,
                dogfoodSessionID: record.dogfoodSessionID ?? latestTranscriptDogfoodSessionID,
                engine: record.engine
            )
        }
        return DisplayTranscript(
            id: record.id,
            text: polish(record.rawText, mode: selectedPolishModeName),
            createdAt: record.createdAt,
            dogfoodSessionID: record.dogfoodSessionID,
            engine: record.engine
        )
    }

    public var recentTranscriptItems: [DisplayTranscript] {
        recentTranscriptRecords.map {
            DisplayTranscript(
                id: $0.id,
                text: $0.rawText,
                createdAt: $0.createdAt,
                dogfoodSessionID: $0.dogfoodSessionID,
                engine: $0.engine
            )
        }
    }

    @discardableResult
    public func replaceTranscript(id: UUID, newRawText: String) -> Bool {
        let trimmed = newRawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        return withExclusiveTranscriptLock {
            replaceTranscriptLocked(id: id, newRawText: trimmed)
        } ?? false
    }

    private func replaceTranscriptLocked(id: UUID, newRawText: String) -> Bool {
        guard let defaults = synchronizeForTranscriptMutation(), !isTranscriptDeleted(id) else { return false }
        var records = recentTranscriptRecords
        guard let index = records.firstIndex(where: { $0.id == id }) else { return false }
        let isLatest = index == latestRecordIndex(in: records)
        records[index] = TranscriptLedgerRecord(
            id: id,
            rawText: newRawText,
            createdAt: records[index].createdAt,
            dogfoodSessionID: records[index].dogfoodSessionID,
            engine: records[index].engine
        )
        persist(records: records)
        if isLatest {
            let polished = polish(newRawText, mode: selectedPolishModeName)
            defaults.set(newRawText, forKey: configuration.keys.latestRawTranscript)
            defaults.set(polished, forKey: configuration.keys.latestTranscript)
            defaults.set(id.uuidString, forKey: configuration.keys.latestRecordID)
            if let sessionID = records[index].dogfoodSessionID, !sessionID.isEmpty {
                defaults.set(sessionID, forKey: configuration.keys.latestSessionID)
            } else {
                defaults.removeObject(forKey: configuration.keys.latestSessionID)
            }
        }
        defaults.synchronize()
        guard recentTranscriptRecords.contains(where: { $0.id == id && $0.rawText == newRawText }) else {
            return false
        }
        guard !isLatest || latestTranscriptRecordID == id else { return false }
        return true
    }

    @discardableResult
    public func removeTranscript(id: UUID) -> Bool {
        markTranscriptsDeleted([id]) == 1
    }

    private func persist(records: [TranscriptLedgerRecord]) {
        let deleted = Set(transcriptTombstones.keys).union(legacyLocalDeletionIDs)
        let filteredRecords = records.filter { !deleted.contains($0.id) }
        if let data = try? JSONEncoder().encode(filteredRecords) {
            defaults?.set(data, forKey: configuration.keys.recentRecords)
        }
        defaults?.set(
            filteredRecords.map(\.rawText),
            forKey: configuration.keys.recentRawTranscripts
        )
    }

    /// `raw` and `command` are explicit choices; otherwise the cleanup switch picks `polish` or `clean`.
    public var selectedPolishModeName: String {
        let value = defaults?.string(forKey: configuration.keys.selectedPolishMode) ?? ""
        if value == "raw" || value == "command" {
            return value
        }
        return advancedCleanupEnabled ? "polish" : "clean"
    }

    private func polish(_ raw: String, mode: String) -> String {
        configuration.polish(raw, mode, defaults)
    }

    @discardableResult
    public func savePolishMode(named mode: String) -> Bool {
        withExclusiveTranscriptLock {
            savePolishModeLocked(mode)
        } ?? false
    }

    private func savePolishModeLocked(_ mode: String) -> Bool {
        guard let defaults = synchronizeForTranscriptMutation() else { return false }
        defaults.set(mode, forKey: configuration.keys.selectedPolishMode)
        switch mode {
        case "clean":
            defaults.set(false, forKey: configuration.keys.advancedCleanupEnabled)
        case "polish":
            defaults.set(true, forKey: configuration.keys.advancedCleanupEnabled)
        default:
            break
        }
        let raw = defaults.string(forKey: configuration.keys.latestRawTranscript)
        if let raw {
            defaults.set(
                polish(raw, mode: mode),
                forKey: configuration.keys.latestTranscript
            )
        }
        defaults.synchronize()
        guard defaults.string(forKey: configuration.keys.selectedPolishMode) == mode else { return false }
        guard let raw else { return true }
        return defaults.string(forKey: configuration.keys.latestTranscript) ==
            polish(raw, mode: mode)
    }

    public var advancedCleanupEnabled: Bool {
        guard defaults?.object(forKey: configuration.keys.advancedCleanupEnabled) != nil else {
            return true
        }
        return defaults?.bool(forKey: configuration.keys.advancedCleanupEnabled) ?? true
    }

    public var aiPolishEnabled: Bool {
        defaults?.bool(forKey: configuration.keys.aiPolishEnabled) ?? false
    }

    @discardableResult
    public func saveAdvancedCleanupEnabled(_ enabled: Bool) -> Bool {
        withExclusiveTranscriptLock {
            saveAdvancedCleanupEnabledLocked(enabled)
        } ?? false
    }

    private func saveAdvancedCleanupEnabledLocked(_ enabled: Bool) -> Bool {
        guard let defaults = synchronizeForTranscriptMutation() else { return false }
        defaults.set(enabled, forKey: configuration.keys.advancedCleanupEnabled)
        defaults.set(
            enabled ? "polish" : "clean",
            forKey: configuration.keys.selectedPolishMode
        )
        let raw = defaults.string(forKey: configuration.keys.latestRawTranscript)
        let mode = enabled ? "polish" : "clean"
        if let raw {
            defaults.set(
                polish(raw, mode: mode),
                forKey: configuration.keys.latestTranscript
            )
        }
        defaults.synchronize()
        guard defaults.bool(forKey: configuration.keys.advancedCleanupEnabled) == enabled else { return false }
        guard let raw else { return true }
        return defaults.string(forKey: configuration.keys.latestTranscript) ==
            polish(raw, mode: mode)
    }

    public func saveAIPolishEnabled(_ enabled: Bool) {
        defaults?.set(enabled, forKey: configuration.keys.aiPolishEnabled)
    }

    @discardableResult
    public func saveLatestTranscript(_ rawText: String, modeName: String) -> Bool {
        let polishedText = polish(rawText, mode: modeName)
        return saveLatestTranscript(rawText, polishedText: polishedText)
    }

    @discardableResult
    public func saveLatestTranscript(
        _ rawText: String,
        polishedText: String,
        dogfoodSessionID: String? = nil,
        engine: TranscriptEngineTag? = nil,
        createdAt: Date = Date()
    ) -> Bool {
        withExclusiveTranscriptLock {
            saveLatestTranscriptLocked(
                rawText,
                polishedText: polishedText,
                dogfoodSessionID: dogfoodSessionID,
                engine: engine,
                createdAt: createdAt
            )
        } ?? false
    }

    private func saveLatestTranscriptLocked(
        _ rawText: String,
        polishedText: String,
        dogfoodSessionID: String?,
        engine: TranscriptEngineTag?,
        createdAt: Date
    ) -> Bool {
        guard let defaults = synchronizeForTranscriptMutation() else { return false }
        let finalText = polishedText.trimmingCharacters(in: .whitespacesAndNewlines)
        let latestText = finalText.isEmpty ? rawText : finalText
        defaults.set(rawText, forKey: configuration.keys.latestRawTranscript)
        defaults.set(latestText, forKey: configuration.keys.latestTranscript)
        let cleanedSessionID = dogfoodSessionID?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let cleanedSessionID, !cleanedSessionID.isEmpty {
            defaults.set(cleanedSessionID, forKey: configuration.keys.latestSessionID)
        } else {
            defaults.removeObject(forKey: configuration.keys.latestSessionID)
        }
        let savedID = saveRecentRawTranscriptLocked(
            rawText,
            dogfoodSessionID: cleanedSessionID,
            engine: engine,
            createdAt: createdAt
        )
        if let savedID {
            defaults.set(savedID.uuidString, forKey: configuration.keys.latestRecordID)
        }
        defaults.synchronize()
        let storedRawText = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard defaults.string(forKey: configuration.keys.latestRawTranscript) == rawText,
              defaults.string(forKey: configuration.keys.latestTranscript) == latestText,
              let savedID,
              latestTranscriptRecordID == savedID,
              recentTranscriptRecords.contains(where: { $0.id == savedID && $0.rawText == storedRawText }) else {
            return false
        }
        if let cleanedSessionID, !cleanedSessionID.isEmpty {
            return defaults.string(forKey: configuration.keys.latestSessionID) == cleanedSessionID
        }
        return defaults.string(forKey: configuration.keys.latestSessionID) == nil
    }

    @discardableResult
    public func clearTranscripts() -> Bool {
        withExclusiveTranscriptLock {
            clearTranscriptsLocked()
        } ?? false
    }

    private func clearTranscriptsLocked() -> Bool {
        guard let defaults = synchronizeForTranscriptMutation() else { return false }
        clearLatestCache()
        defaults.removeObject(forKey: configuration.keys.recentRawTranscripts)
        defaults.removeObject(forKey: configuration.keys.recentRecords)
        defaults.synchronize()
        return defaults.object(forKey: configuration.keys.latestRawTranscript) == nil &&
            defaults.object(forKey: configuration.keys.latestTranscript) == nil &&
            defaults.object(forKey: configuration.keys.latestRecordID) == nil &&
            defaults.object(forKey: configuration.keys.recentRawTranscripts) == nil &&
            defaults.object(forKey: configuration.keys.recentRecords) == nil
    }

    private func refreshLatestCache(from record: TranscriptLedgerRecord?) {
        guard let record else {
            clearLatestCache()
            return
        }
        let polished = polish(record.rawText, mode: selectedPolishModeName)
        defaults?.set(record.rawText, forKey: configuration.keys.latestRawTranscript)
        defaults?.set(polished, forKey: configuration.keys.latestTranscript)
        defaults?.set(record.id.uuidString, forKey: configuration.keys.latestRecordID)
        if let sessionID = record.dogfoodSessionID, !sessionID.isEmpty {
            defaults?.set(sessionID, forKey: configuration.keys.latestSessionID)
        } else {
            defaults?.removeObject(forKey: configuration.keys.latestSessionID)
        }
    }

    private func clearLatestCache() {
        defaults?.removeObject(forKey: configuration.keys.latestRawTranscript)
        defaults?.removeObject(forKey: configuration.keys.latestTranscript)
        defaults?.removeObject(forKey: configuration.keys.latestSessionID)
        defaults?.removeObject(forKey: configuration.keys.latestRecordID)
    }

    private var recentRawTranscripts: [String] {
        defaults?.stringArray(forKey: configuration.keys.recentRawTranscripts) ?? []
    }

    private var recentTranscriptRecords: [TranscriptLedgerRecord] {
        let records: [TranscriptLedgerRecord]
        if let data = defaults?.data(forKey: configuration.keys.recentRecords),
           let decoded = try? JSONDecoder().decode([TranscriptLedgerRecord].self, from: data) {
            records = decoded
        } else {
            records = recentRawTranscripts.enumerated().map { index, rawText in
                TranscriptLedgerRecord(
                    rawText: rawText,
                    createdAt: Date().addingTimeInterval(TimeInterval(-index)),
                    dogfoodSessionID: nil
                )
            }
        }

        var byID: [UUID: TranscriptLedgerRecord] = [:]
        for record in records {
            guard let current = byID[record.id] else {
                byID[record.id] = record
                continue
            }
            if record.createdAt > current.createdAt ||
               (record.createdAt == current.createdAt && record.rawText > current.rawText) {
                byID[record.id] = record
            }
        }
        let deleted = Set(transcriptTombstones.keys).union(legacyLocalDeletionIDs)
        return byID.values.filter { !deleted.contains($0.id) }.sorted {
            if $0.createdAt != $1.createdAt { return $0.createdAt > $1.createdAt }
            return $0.id.uuidString > $1.id.uuidString
        }
    }

    private func saveRecentRawTranscriptLocked(
        _ rawText: String,
        dogfoodSessionID: String?,
        engine: TranscriptEngineTag?,
        createdAt: Date
    ) -> UUID? {
        let text = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return nil }

        var records = recentTranscriptRecords
        records.removeAll { $0.rawText == text }
        let record = TranscriptLedgerRecord(
                rawText: text,
                createdAt: createdAt,
                dogfoodSessionID: dogfoodSessionID,
                engine: engine
            )
        records.insert(record, at: 0)
        records = Array(records.prefix(configuration.maxRecentTranscripts))
        persist(records: records)
        return records.contains(where: { $0.id == record.id }) ? record.id : nil
    }
}

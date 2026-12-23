import Foundation

/// UserDefaults for a test. macOS keeps every suite in the real Preferences folder, so the suites
/// made here are removed when the test process ends.
enum ScratchDefaults {
    private static let lock = NSLock()
    nonisolated(unsafe) private static var names: [String] = []
    private static let atEnd: Int32 = atexit { ScratchDefaults.removeAll() }

    static func make(_ prefix: String) -> UserDefaults {
        let name = "\(prefix)-\(UUID().uuidString)"
        _ = atEnd
        lock.withLock { names.append(name) }
        return UserDefaults(suiteName: name)!
    }

    private static func removeAll() {
        lock.withLock {
            for name in names { UserDefaults.standard.removePersistentDomain(forName: name) }
        }
        UserDefaults.standard.synchronize()
    }
}

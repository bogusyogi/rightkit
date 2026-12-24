#if canImport(CoreText)
import CoreText
import Foundation

/// Process-scope registration of font files an app ships in its bundle. Registration is idempotent
/// per file name, so a host may call it from several launch paths.
public enum RightKitFonts {
    private static let registered = RegisteredNames()

    private final class RegisteredNames: @unchecked Sendable {
        private let lock = NSLock()
        private var names = Set<String>()

        /// True the first time `name` is claimed.
        func claim(_ name: String) -> Bool {
            lock.lock()
            defer { lock.unlock() }
            return names.insert(name).inserted
        }
    }

    /// Registers each file in `names` (for example `"Body-400.ttf"`) with `CTFontManager` for this
    /// process. Each name is looked up in `<bundle resources>/fonts`, then in every `additionalRoots`
    /// directory in order (a development checkout, say), and the first match wins. A name that is not
    /// found is skipped and tried again on the next call; a name already registered is not registered
    /// twice.
    public static func register(names: [String], in bundle: Bundle, additionalRoots: [URL] = []) {
        var roots: [URL] = []
        if let resources = bundle.resourceURL {
            roots.append(resources.appendingPathComponent("fonts", isDirectory: true))
        }
        roots.append(contentsOf: additionalRoots)
        let fileManager = FileManager.default
        for name in names {
            guard let url = roots.lazy.map({ $0.appendingPathComponent(name) })
                .first(where: { fileManager.fileExists(atPath: $0.path) }) else { continue }
            guard registered.claim(name) else { continue }
            CTFontManagerRegisterFontsForURL(url as CFURL, .process, nil)
        }
    }

    /// As ``register(names:in:additionalRoots:)``, with the extra roots given as paths from the working
    /// directory, which is where a development run finds the checkout's fonts.
    public static func register(names: [String], in bundle: Bundle, workingDirectoryRoots: [String]) {
        let cwd = URL(fileURLWithPath: FileManager.default.currentDirectoryPath, isDirectory: true)
        register(names: names, in: bundle, additionalRoots: workingDirectoryRoots.map {
            cwd.appendingPathComponent($0, isDirectory: true)
        })
    }
}

/// Registers bundled font files from their data and remembers each one's PostScript name.
public final class RightKitGraphicsFontRegistry: @unchecked Sendable {
    private let lock = NSLock()
    private var registered = false
    private var names: [String: String] = [:]

    public init() {}

    /// Runs once per registry; a missing or unreadable file is skipped.
    public func register(resources: [String], withExtension fileExtension: String, in bundle: Bundle) {
        lock.lock()
        defer { lock.unlock() }
        guard !registered else { return }

        for resource in resources {
            guard let url = bundle.url(forResource: resource, withExtension: fileExtension),
                  let decoded = try? Data(contentsOf: url),
                  let provider = CGDataProvider(data: decoded as CFData),
                  let font = CGFont(provider)
            else { continue }

            var error: Unmanaged<CFError>?
            let didRegister = CTFontManagerRegisterGraphicsFont(font, &error)
            let alreadyRegistered = error
                .map { CFErrorGetCode($0.takeRetainedValue()) == CTFontManagerError.alreadyRegistered.rawValue }
                ?? false
            if didRegister || alreadyRegistered {
                names[resource] = font.postScriptName as String?
            }
        }
        registered = true
    }

    public func name(for resource: String) -> String? {
        lock.lock()
        defer { lock.unlock() }
        return names[resource]
    }
}
#endif

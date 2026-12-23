import Foundation

public extension AppGroupConfiguration {
    /// The app's data folder `name`: under `override`, else the shared container, else Application Support.
    func dataDirectory(named name: String, override: URL? = nil) -> URL {
        let base = override
            ?? containerURL
            ?? FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        return base.appendingPathComponent(name, isDirectory: true)
    }
}

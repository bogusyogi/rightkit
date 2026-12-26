import Foundation

/// Version facts of an app its store updates.
public enum StoreAppVersion {
    /// The bundle's marketing version, or 0.0.0.
    public static func current(bundle: Bundle = .main) -> String {
        bundle.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.0.0"
    }

    /// The store page for the numeric app id under `infoKey`; nil when the id is absent or not numeric.
    public static func appStoreURL(infoKey: String, bundle: Bundle = .main) -> URL? {
        guard let id = bundle.object(forInfoDictionaryKey: infoKey) as? String,
              !id.isEmpty, id.allSatisfy(\.isNumber)
        else { return nil }
        return URL(string: "https://apps.apple.com/app/id" + id)
    }

    public static func isNewer(_ latest: String, than current: String) -> Bool {
        ReleaseChangelog.compareVersions(current, latest) == .orderedAscending
    }
}

extension StoreAppVersion {
    /// An update is offered only when there is a store page to open and it holds a newer version.
    public static func offersUpdate(storeURL: URL?, current: String, latest: String) -> Bool {
        storeURL != nil && isNewer(latest, than: current)
    }
}

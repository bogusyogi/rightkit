import Foundation

extension RightSuiteAPI {
    /// The https origin of an app's licence host; nil for an app that has declared none.
    public static func licenseSite(_ app: String) -> URL? {
        licenseHosts[app].flatMap { URL(string: "https://\($0)") }
    }

    /// The licences API root on an app's licence host: `https://<host>/v1/licenses`.
    public static func licensesURL(_ app: String) -> URL? {
        licenseSite(app)?.appendingPathComponent("v1/licenses")
    }
}

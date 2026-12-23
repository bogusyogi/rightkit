import Foundation

/// One app's icon bytes, as the engine sends them in a data URL. The host draws it.
@MainActor
public final class AppIcon {
    public let data: Data

    private init(data: Data) {
        self.data = data
    }

    public static func decode(dataURL: String) -> AppIcon? {
        guard let comma = dataURL.firstIndex(of: ",") else { return nil }
        let encoded = String(dataURL[dataURL.index(after: comma)...])
        guard let data = Data(base64Encoded: encoded), !data.isEmpty else { return nil }
        return AppIcon(data: data)
    }
}

#if os(macOS)
import Foundation

private let soundKeysInfo = CodingUserInfoKey(rawValue: "rightkit.pill.sound-keys")

private struct SoundKey: CodingKey {
    let stringValue: String
    var intValue: Int? { nil }
    init(stringValue: String) { self.stringValue = stringValue }
    init?(intValue: Int) { nil }
}

private struct StoredSoundSettings: Decodable {
    let enabled: Bool?
    let volume: Double?

    init(from decoder: any Decoder) throws {
        guard let soundKeysInfo, let keys = decoder.userInfo[soundKeysInfo] as? [String], keys.count == 2 else {
            throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "missing key names"))
        }
        let container = try decoder.container(keyedBy: SoundKey.self)
        enabled = try container.decodeIfPresent(Bool.self, forKey: SoundKey(stringValue: keys[0]))
        volume = try container.decodeIfPresent(Double.self, forKey: SoundKey(stringValue: keys[1]))
    }
}

extension RightKitPillSoundSettings {
    /// Reads two keys of a JSON settings object under the user's Application Support directory.
    /// Sounds are on only when `enabledKey` is true. nil when the file cannot be opened or read, or
    /// does not decode (a wrong type under either key included). Reads at most `maxBytes`.
    public static func load(
        applicationSupportDirectory: String, fileName: String, maxBytes: Int,
        enabledKey: String, volumeKey: String
    ) -> RightKitPillSoundSettings? {
        guard let applicationSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first,
              let handle = FileHandle(forReadingAtPath: applicationSupport
                .appendingPathComponent(applicationSupportDirectory, isDirectory: true)
                .appendingPathComponent(fileName).path) else { return nil }
        defer { try? handle.close() }
        guard let data = try? handle.read(upToCount: maxBytes) else { return nil }
        return decode(data, enabledKey: enabledKey, volumeKey: volumeKey)
    }

    static func decode(_ data: Data, enabledKey: String, volumeKey: String) -> RightKitPillSoundSettings? {
        let decoder = JSONDecoder()
        if let soundKeysInfo { decoder.userInfo[soundKeysInfo] = [enabledKey, volumeKey] }
        guard let stored = try? decoder.decode(StoredSoundSettings.self, from: data) else { return nil }
        return RightKitPillSoundSettings(enabled: stored.enabled == true, volumePercent: stored.volume)
    }
}
#endif

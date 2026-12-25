import Foundation

/// One line a short drive summary shows. The caller words it.
public enum StorageDriveLine: Equatable, Sendable {
    /// The tool that reads drive health is not installed; this is then the only line.
    case toolMissing
    /// The connection to the drive does not pass health through. `disk` identifies the drive.
    case noHealth(disk: String, name: String)
    /// The last reading of a drive that no longer passes health through.
    case lastReading(disk: String, reading: StorageHealthReading)
    case health(disk: String, name: String, reading: StorageHealthReading)
}

public struct StorageDriveLines: Equatable, Sendable {
    public let lines: [StorageDriveLine]
    /// Present temperatures in degrees Celsius, by volume device.
    public let temperatures: [String: Double]
}

extension StorageHealthReport {
    /// The lines and temperatures for these volumes, in order. A disk with several volumes is
    /// listed once, under the first of them.
    public func driveLines(for volumes: [(device: String, name: String, mount: String)]) -> StorageDriveLines {
        if !tool_available { return StorageDriveLines(lines: [.toolMissing], temperatures: [:]) }
        var lines: [StorageDriveLine] = []
        var temperatures: [String: Double] = [:]
        for (volume, drive) in zip(volumes, cards(on: volumes.map(\.mount))) {
            guard let drive else { continue }
            let card = drive.card
            if let celsius = card.currentTemperature { temperatures[volume.device] = celsius }
            guard drive.leads else { continue }
            if card.isUnavailable {
                lines.append(.noHealth(disk: card.diskKey, name: volume.name))
                if let last = card.latest { lines.append(.lastReading(disk: card.diskKey, reading: last)) }
            } else if let last = card.latest {
                lines.append(.health(disk: card.diskKey, name: volume.name, reading: last))
            }
        }
        return StorageDriveLines(lines: lines, temperatures: temperatures)
    }
}

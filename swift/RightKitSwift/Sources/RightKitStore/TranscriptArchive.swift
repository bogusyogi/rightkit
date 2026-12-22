import Foundation

extension TranscriptFileLibrary {
    /// The history could not be saved after merging imported records.
    public struct ImportWriteFailed: Error {}

    /// Merges an exported JSON array into history; a newer local copy wins. Returns the number of
    /// records in the file. Throws `DecodingError` for a file that is not a transcript export.
    @discardableResult
    public func importJSON(_ data: Data) throws -> Int {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        let records = try decoder.decode([LibraryTranscript].self, from: data)
        var merged = all()
        for record in records {
            if let existing = merged.first(where: { $0.id == record.id }),
               existing.updatedAt > record.updatedAt {
                continue
            }
            merged.removeAll { $0.id == record.id }
            merged.append(record)
        }
        guard replaceAll(merged) else { throw ImportWriteFailed() }
        return records.count
    }

    /// A stored (uncompressed) ZIP: `transcripts.json`, `transcripts.md` and one Markdown file each.
    public func exportZIP(_ records: [LibraryTranscript]) throws -> Data {
        let ordered = records.sorted { lhs, rhs in
            if lhs.createdAt == rhs.createdAt { return lhs.id.uuidString < rhs.id.uuidString }
            return lhs.createdAt < rhs.createdAt
        }
        let json = try exportJSON(ordered)
        let markdown = Data(exportMarkdown(ordered).utf8)
        var entries: [(path: String, data: Data)] = [
            ("transcripts.json", json),
            ("transcripts.md", markdown),
        ]
        entries.append(contentsOf: ordered.enumerated().map { index, record in
            let date = record.createdAt.formatted(.iso8601.year().month().day())
            let header = "# " + date + "\n\nSource: \(record.source)\n"
            let tags = record.tags.isEmpty ? "" : "Tags: \(record.tags.joined(separator: ", "))\n"
            let body = "\n\(record.text)\n"
            return (
                "transcripts/\(String(format: "%03d", index + 1))-\(record.id.uuidString).md",
                Data((header + tags + body).utf8)
            )
        })
        return StoredZIPArchive.make(entries: entries)
    }
}

/// Minimal ZIP writer with no compression.
public enum StoredZIPArchive {
    public static func make(entries: [(path: String, data: Data)]) -> Data {
        var archive = Data()
        var centralDirectory = Data()
        var offsets: [UInt32] = []
        offsets.reserveCapacity(entries.count)
        let crcs = entries.map { crc32($0.data) }

        for (index, entry) in entries.enumerated() {
            let name = Data(entry.path.utf8)
            let crc = crcs[index]
            let offset = UInt32(archive.count)
            offsets.append(offset)
            append(UInt32(0x04034b50), to: &archive)
            append(UInt16(20), to: &archive)
            append(UInt16(0x0800), to: &archive)
            append(UInt16(0), to: &archive)
            append(UInt16(0), to: &archive)
            append(UInt16(0), to: &archive)
            append(crc, to: &archive)
            append(UInt32(entry.data.count), to: &archive)
            append(UInt32(entry.data.count), to: &archive)
            append(UInt16(name.count), to: &archive)
            append(UInt16(0), to: &archive)
            archive.append(name)
            archive.append(entry.data)
        }

        for (index, entry) in entries.enumerated() {
            let name = Data(entry.path.utf8)
            append(UInt32(0x02014b50), to: &centralDirectory)
            append(UInt16(20), to: &centralDirectory)
            append(UInt16(20), to: &centralDirectory)
            append(UInt16(0x0800), to: &centralDirectory)
            append(UInt16(0), to: &centralDirectory)
            append(UInt16(0), to: &centralDirectory)
            append(UInt16(0), to: &centralDirectory)
            append(crcs[index], to: &centralDirectory)
            append(UInt32(entry.data.count), to: &centralDirectory)
            append(UInt32(entry.data.count), to: &centralDirectory)
            append(UInt16(name.count), to: &centralDirectory)
            append(UInt16(0), to: &centralDirectory)
            append(UInt16(0), to: &centralDirectory)
            append(UInt16(0), to: &centralDirectory)
            append(UInt16(0), to: &centralDirectory)
            append(UInt32(0), to: &centralDirectory)
            append(offsets[index], to: &centralDirectory)
            centralDirectory.append(name)
        }

        let centralOffset = UInt32(archive.count)
        archive.append(centralDirectory)
        append(UInt32(0x06054b50), to: &archive)
        append(UInt16(0), to: &archive)
        append(UInt16(0), to: &archive)
        append(UInt16(entries.count), to: &archive)
        append(UInt16(entries.count), to: &archive)
        append(UInt32(centralDirectory.count), to: &archive)
        append(centralOffset, to: &archive)
        append(UInt16(0), to: &archive)
        return archive
    }

    private static let crcTable: [UInt32] = (0..<256).map { index in
        var value = UInt32(index)
        for _ in 0..<8 {
            value = (value & 1) == 1 ? (value >> 1) ^ 0xedb88320 : value >> 1
        }
        return value
    }

    private static func crc32(_ data: Data) -> UInt32 {
        var crc: UInt32 = 0xffffffff
        for byte in data {
            crc = crcTable[Int((crc ^ UInt32(byte)) & 0xff)] ^ (crc >> 8)
        }
        return ~crc
    }

    private static func append(_ value: UInt16, to data: inout Data) {
        var value = value.littleEndian
        withUnsafeBytes(of: &value) { data.append(contentsOf: $0) }
    }

    private static func append(_ value: UInt32, to data: inout Data) {
        var value = value.littleEndian
        withUnsafeBytes(of: &value) { data.append(contentsOf: $0) }
    }
}

import CryptoKit
import Foundation
import os

extension LocalFilePreviewFileSystem {
    public func listDirectory(
        rootPath: String,
        path: String,
        cursor: Int?,
        limit: Int
    ) async throws -> FileTreeResponse {
        let root = try validatedRoot(rootPath)
        let directory = try resolve(path, beneath: root)
        let entries = try directoryEntries(of: directory, beneath: root)

        let normalizedLimit = max(1, min(limit, 500))
        let offset = max(0, min(cursor ?? 0, entries.count))
        let page = Array(entries.dropFirst(offset).prefix(normalizedLimit))
        let nextOffset = offset + page.count
        return FileTreeResponse(
            data: page,
            nextCursor: nextOffset < entries.count ? nextOffset : nil,
            hasMore: nextOffset < entries.count,
            total: entries.count
        )
    }

    private func directoryEntries(of directory: URL, beneath root: URL) throws -> [FileTreeEntry] {
        let values: Set<URLResourceKey> = [
            .isDirectoryKey,
            .isRegularFileKey,
            .isSymbolicLinkKey,
            .fileSizeKey,
            .contentModificationDateKey
        ]
        let urls: [URL]
        do {
            urls = try FileManager.default.contentsOfDirectory(
                at: directory,
                includingPropertiesForKeys: Array(values),
                options: []
            )
        } catch let error as CocoaError where error.code == .fileNoSuchFile {
            throw FilePreviewError.fileNotFound
        } catch {
            throw FilePreviewError.io("Could not read directory: \(error.localizedDescription)")
        }

        var entries: [FileTreeEntry] = []
        entries.reserveCapacity(urls.count)
        for url in urls {
            guard isContained(url, beneath: root) else { continue }
            let resourceValues = try? url.resourceValues(forKeys: values)
            guard resourceValues?.isSymbolicLink != true else { continue }
            let isDirectory = resourceValues?.isDirectory == true
            let kind: FileSystemEntryKind = isDirectory
                ? .directory
                : (resourceValues?.isRegularFile == true ? .file : .other)
            let size = isDirectory ? nil : resourceValues?.fileSize
            entries.append(
                FileTreeEntry(
                    name: url.lastPathComponent,
                    path: url.path,
                    kind: kind,
                    size: size,
                    modifiedAt: Self.timestamp(resourceValues?.contentModificationDate)
                )
            )
        }

        entries.sort { lhs, rhs in
            if lhs.isDirectory != rhs.isDirectory { return lhs.isDirectory }
            return lhs.name.localizedCaseInsensitiveCompare(rhs.name) == .orderedAscending
        }
        return entries
    }

    public func resolveReference(rootPath: String, reference: String) async throws -> FileResolveResponse {
        let root = try validatedRoot(rootPath)
        var raw = reference.trimmingCharacters(in: .whitespacesAndNewlines)
        if let components = URLComponents(string: raw),
           components.scheme?.lowercased() == referenceScheme,
           let ref = components.queryItems?.first(where: { $0.name == "ref" })?.value {
            raw = ref.removingPercentEncoding ?? ref
        }
        raw = raw.trimmingCharacters(in: CharacterSet(charactersIn: "`<>"))

        var line: Int?
        var column: Int?
        if let match = raw.range(of: #":(\d+)(?::(\d+))?$"#, options: .regularExpression) {
            let suffix = String(raw[match]).dropFirst()
            let parts = suffix.split(separator: ":")
            line = Int(parts.first ?? "")
            column = parts.count > 1 ? Int(parts[1]) : nil
            raw = String(raw[..<match.lowerBound])
        }

        let candidate = try resolve(raw, beneath: root)
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: candidate.path, isDirectory: &isDirectory), !isDirectory.boolValue else {
            throw FilePreviewError.invalidReference
        }
        return FileResolveResponse(
            data: FileReferenceResolution(
                resolved: true,
                ref: reference,
                path: candidate.path,
                line: line,
                column: column,
                rootId: root.path
            )
        )
    }

    public func readFile(
        rootPath: String,
        path: String,
        fromLine: Int,
        maxBytes: Int
    ) async throws -> FileContentResponse {
        let root = try validatedRoot(rootPath)
        let file = try resolve(path, beneath: root)
        let values = try file.resourceValues(forKeys: [.isDirectoryKey, .isRegularFileKey, .fileSizeKey])
        guard values.isRegularFile == true else {
            if values.isDirectory == true { throw FilePreviewError.directoryExpected }
            throw FilePreviewError.fileExpected
        }
        let limit = max(1, maxBytes)
        guard (values.fileSize ?? 0) <= limit else { throw FilePreviewError.fileTooLarge(limit: limit) }
        let data: Data
        do {
            data = try Data(contentsOf: file, options: .mappedIfSafe)
        } catch {
            throw FilePreviewError.io("Could not read file: \(error.localizedDescription)")
        }
        guard let text = String(data: data, encoding: .utf8) else { throw FilePreviewError.binaryFile }

        let allLines = text.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        let start = max(1, fromLine)
        let selected = start <= allLines.count ? Array(allLines.dropFirst(start - 1)) : []
        let payload = FileContentPayload(
            path: file.path,
            language: Self.language(for: file.path),
            etag: Self.etag(data),
            totalLines: allLines.count,
            fromLine: start,
            toLine: start + max(0, selected.count - 1),
            truncated: false,
            lines: selected.enumerated().map { FileContentLine(line: start + $0.offset, text: $0.element) }
        )
        return FileContentResponse(data: payload)
    }

    func collectSearchMatches(root: URL, normalizedNeedle: String) throws -> [FileSearchMatch] {
        let keys: Set<URLResourceKey> = [.isDirectoryKey, .isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey]
        guard let enumerator = FileManager.default.enumerator(
            at: root,
            includingPropertiesForKeys: Array(keys),
            options: []
        ) else {
            throw FilePreviewError.io("Could not enumerate workspace.")
        }

        var matches: [FileSearchMatch] = []
        var visited = 0
        for case let url as URL in enumerator {
            visited += 1
            if visited > 20_000 { break }
            guard isContained(url, beneath: root) else {
                enumerator.skipDescendants()
                continue
            }
            let values = try? url.resourceValues(forKeys: keys)
            if values?.isSymbolicLink == true {
                enumerator.skipDescendants()
                continue
            }
            guard values?.isRegularFile == true,
                  let size = values?.fileSize,
                  size <= FilePreviewLimits.fileBytes,
                  let data = try? Data(contentsOf: url, options: .mappedIfSafe),
                  let text = String(data: data, encoding: .utf8)
            else { continue }

            let lines = text.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
            for (index, line) in lines.enumerated() where line.localizedLowercase.contains(normalizedNeedle) {
                matches.append(FileSearchMatch(path: url.path, line: index + 1, snippet: line))
                if matches.count >= 2_000 { break }
            }
            if matches.count >= 2_000 { break }
        }
        return matches
    }
}

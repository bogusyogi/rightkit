import Foundation
#if canImport(PDFKit)
@preconcurrency import PDFKit
#endif
#if canImport(Vision)
@preconcurrency import Vision
#endif
#if canImport(UIKit)
@preconcurrency import UIKit
#endif

public enum DocumentTextError: Error, Equatable, Sendable {
    case unsupported
    case noText
}

/// Reads the text of a PDF, a UTF-8 file or an image; scanned pages are recognised on the device.
public enum DocumentTextExtractor {
    public static func extractText(from url: URL) async throws -> String {
        try await Task.detached(priority: .userInitiated) {
            let accessed = url.startAccessingSecurityScopedResource()
            defer { if accessed { url.stopAccessingSecurityScopedResource() } }
            #if canImport(PDFKit)
            if url.pathExtension.caseInsensitiveCompare("pdf") == .orderedSame,
               let document = PDFDocument(url: url) {
                let text = (0..<document.pageCount).compactMap { document.page(at: $0)?.string }.joined(separator: "\n")
                if !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return text }
                #if canImport(Vision) && canImport(UIKit) && !os(watchOS)
                return try await recognizePDFPages(document)
                #else
                throw DocumentTextError.noText
                #endif
            }
            #endif
            if let text = try? String(contentsOf: url, encoding: .utf8), !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return text }
            #if canImport(Vision) && canImport(UIKit) && !os(watchOS)
            if let image = UIImage(contentsOfFile: url.path) { return try await recognize(image: image) }
            #endif
            throw DocumentTextError.unsupported
        }.value
    }

    #if canImport(Vision) && canImport(UIKit) && !os(watchOS)
    private static func recognize(image: UIImage) async throws -> String {
        guard let cgImage = image.cgImage else { throw DocumentTextError.noText }
        return try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                // `perform` returns after the request ends, so each path resumes exactly once.
                let request = VNRecognizeTextRequest()
                request.recognitionLevel = .accurate
                request.usesLanguageCorrection = true
                do {
                    try VNImageRequestHandler(cgImage: cgImage, options: [:]).perform([request])
                } catch {
                    continuation.resume(throwing: error)
                    return
                }
                let text = (request.results ?? []).compactMap { $0.topCandidates(1).first?.string }.joined(separator: "\n")
                if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { continuation.resume(throwing: DocumentTextError.noText) }
                else { continuation.resume(returning: text) }
            }
        }
    }

    #if canImport(PDFKit)
    private static func recognizePDFPages(_ document: PDFDocument) async throws -> String {
        let pageCount = document.pageCount
        let pages = await withTaskGroup(of: (Int, String?).self) { group in
            var byPage: [Int: String] = [:]
            var nextIndex = 0
            let inFlightLimit = 4
            func enqueueNext() {
                guard nextIndex < pageCount else { return }
                let index = nextIndex
                nextIndex += 1
                group.addTask {
                    guard let page = document.page(at: index) else { return (index, nil) }
                    let image = page.thumbnail(of: CGSize(width: 1600, height: 2200), for: .mediaBox)
                    return (index, try? await recognize(image: image))
                }
            }
            for _ in 0..<min(inFlightLimit, pageCount) { enqueueNext() }
            while let (index, text) = await group.next() {
                if let text { byPage[index] = text }
                enqueueNext()
            }
            return byPage
        }
        let result = (0..<pageCount).compactMap { pages[$0] }.joined(separator: "\n")
        guard !result.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw DocumentTextError.noText }
        return result
    }
    #endif
    #endif
}

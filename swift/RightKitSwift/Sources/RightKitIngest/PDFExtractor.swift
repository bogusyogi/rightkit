#if canImport(UIKit) && !os(watchOS)
import Foundation
import PDFKit
import UIKit

/// Text-layer PDFs are extracted directly; scanned or image-only PDFs are
/// rasterized with PDFKit, then read with Vision.
enum PDFExtractor {
    /// Below this many characters per page on average, the "text layer" is
    /// treated as decorative (page numbers, watermarks) and the document is
    /// rasterized for OCR instead.
    private static let textLayerCharsPerPageThreshold = 24

    /// Longest rasterized edge. ~2.5x mediaBox keeps OCR sharp without
    /// allocating oversized bitmaps on the phone.
    private static let maxRasterEdge: CGFloat = 3500

    static func extract(fileURL: URL, configuration: IngestConfiguration) throws -> String {
        guard let document = PDFDocument(url: fileURL) else { throw configuration.error(.unreadableDocument) }
        guard document.pageCount > 0 else { throw configuration.error(.emptyDocument) }

        var pageTexts: [String] = []
        var totalChars = 0
        for index in 0..<document.pageCount {
            let text = document.page(at: index)?.string?
                .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            totalChars += text.count
            pageTexts.append(text)
        }
        if totalChars >= textLayerCharsPerPageThreshold * document.pageCount {
            return pageTexts.joined(separator: "\n\n")
        }
        return try ocrPages(of: document)
    }

    private static func ocrPages(of document: PDFDocument) throws -> String {
        var pageTexts: [String] = []
        for index in 0..<document.pageCount {
            guard let page = document.page(at: index) else { continue }
            let bounds = page.bounds(for: .mediaBox)
            let scale = min(2.5, maxRasterEdge / max(bounds.width, bounds.height, 1))
            let size = CGSize(width: bounds.width * scale, height: bounds.height * scale)
            let image = page.thumbnail(of: size, for: .mediaBox)
            guard let cgImage = image.cgImage else { continue }
            pageTexts.append(try OCRExtractor.recognizeText(in: cgImage))
        }
        return pageTexts.joined(separator: "\n\n")
    }
}
#endif

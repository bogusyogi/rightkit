#if canImport(Vision) && !os(watchOS)
import Foundation
import ImageIO
import Vision

/// Local OCR with Apple Vision: zero download, ANE-accelerated, and nothing
/// leaves the device. `extract` is the single seam where another OCR engine
/// would slot in.
enum OCRExtractor {
    static func extract(fileURL: URL, configuration: IngestConfiguration) throws -> String {
        guard let source = CGImageSourceCreateWithURL(fileURL as CFURL, nil),
              let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
            throw configuration.error(.unreadableImage)
        }
        return try recognizeText(in: image)
    }

    static func recognizeText(in image: CGImage) throws -> String {
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.usesLanguageCorrection = true
        let handler = VNImageRequestHandler(cgImage: image, options: [:])
        try handler.perform([request])
        let lines = (request.results ?? []).compactMap { $0.topCandidates(1).first?.string }
        return lines.joined(separator: "\n")
    }
}
#endif

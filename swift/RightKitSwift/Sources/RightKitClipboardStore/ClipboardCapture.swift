#if os(macOS)
import CoreGraphics
import Foundation

public struct ClipCaptureInput: Sendable {
    public var kind: ClipKind
    public var text: String?
    public var html: Data?
    public var rtf: Data?
    public var image: Data?
    public var imageIsTIFF = false
    public var paths: [String] = []
    public var source: ClipSourceApp?
    public var at: Double
    public var secretFilter = true
    public var forceScreenshot = false

    public init(kind: ClipKind, at: Double) {
        self.kind = kind
        self.at = at
    }
}

public enum ClipCapture {
    public static let maxText = 1024 * 1024
    public static let maxRich = 1024 * 1024
    public static let maxImageBytes = 20 * 1024 * 1024
    public static let maxPixels = 8192
    public static let maxPaths = 200

    public static func prepare(_ input: ClipCaptureInput) -> ClipPrepared? {
        switch input.kind {
        case .file: return prepareFiles(input)
        case .image: return prepareImage(input)
        default: return prepareText(input)
        }
    }

    private static func prepareText(_ input: ClipCaptureInput) -> ClipPrepared? {
        guard let text = input.text, text.utf8.count <= maxText else { return nil }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count >= 2 else { return nil }
        if input.secretFilter, ClipSecrets.matches(trimmed) { return nil }

        var html = input.html
        var rtf = input.rtf
        if let data = html, data.isEmpty || data.count > maxRich { html = nil }
        if let data = rtf, data.isEmpty || data.count > maxRich { rtf = nil }

        let textBytes = Data(text.utf8)
        var payload = [ClipPart(ext: "txt", data: textBytes)]
        if input.kind == .rich, html != nil || rtf != nil {
            var meta = ClipMeta()
            meta.chars = text.unicodeScalars.count
            meta.hasHtml = html != nil
            meta.hasRtf = rtf != nil
            if let html { payload.append(ClipPart(ext: "html", data: html)) }
            if let rtf { payload.append(ClipPart(ext: "rtf", data: rtf)) }
            return ClipPrepared(
                kind: .rich, preview: ClipPreview.text(text), meta: meta,
                digest: ClipDigest.rich(text: text, html: html), payload: payload,
                size: payload.reduce(0) { $0 + $1.data.count }, source: input.source, at: input.at,
                forceScreenshot: false)
        }
        let found = ClipDetect.classify(text)
        return ClipPrepared(
            kind: found.kind, preview: found.preview, meta: found.meta,
            digest: ClipDigest.text(text), payload: payload, size: textBytes.count,
            source: input.source, at: input.at, forceScreenshot: false)
    }

    private static func prepareImage(_ input: ClipCaptureInput) -> ClipPrepared? {
        guard let data = input.image, !data.isEmpty, data.count <= maxImageBytes else { return nil }
        let png: Data
        if input.imageIsTIFF {
            guard let converted = ClipImage.png(fromImageData: data) else { return nil }
            png = converted
        } else {
            png = data
        }
        guard png.count <= maxImageBytes, let size = ClipImage.dimensions(of: png),
              size.width > 0, size.height > 0, size.width <= maxPixels, size.height <= maxPixels
        else { return nil }
        var meta = ClipMeta()
        meta.width = size.width
        meta.height = size.height
        meta.format = "png"
        return ClipPrepared(
            kind: .image, preview: "", meta: meta, digest: ClipDigest.sha256(png),
            payload: [ClipPart(ext: "png", data: png)], size: png.count, source: input.source,
            at: input.at, forceScreenshot: input.forceScreenshot)
    }

    private static func prepareFiles(_ input: ClipCaptureInput) -> ClipPrepared? {
        guard !input.paths.isEmpty else { return nil }
        let stored = Array(input.paths.prefix(maxPaths))
        let names = stored.map { ($0 as NSString).lastPathComponent }
        var meta = ClipMeta()
        meta.count = input.paths.count
        meta.names = Array(names.prefix(8))
        meta.anyMissing = stored.contains { !FileManager.default.fileExists(atPath: $0) }
        let json = ClipJSONWriter.object([("paths", ClipJSONWriter.strings(stored))])
        let bytes = Data(json.utf8)
        return ClipPrepared(
            kind: .file, preview: ClipPreview.files(names: names), meta: meta,
            digest: ClipDigest.files(stored), payload: [ClipPart(ext: "files.json", data: bytes)],
            size: bytes.count, source: input.source, at: input.at, forceScreenshot: false)
    }
}

/// The dominant colour of an icon as a hex string. The caller passes the fallback it wants on failure.
public enum ClipIconColour {
    public static func dominant(of image: CGImage, neutral: String) -> String {
        let side = 32
        var pixels = [UInt8](repeating: 0, count: side * side * 4)
        let drawn: Bool = pixels.withUnsafeMutableBytes { buffer in
            guard let space = CGColorSpace(name: CGColorSpace.sRGB),
                  let context = CGContext(
                    data: buffer.baseAddress, width: side, height: side, bitsPerComponent: 8,
                    bytesPerRow: side * 4, space: space,
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return false }
            context.interpolationQuality = .high
            context.draw(image, in: CGRect(x: 0, y: 0, width: side, height: side))
            return true
        }
        guard drawn else { return neutral }

        var counts = [Int](repeating: 0, count: 24)
        var sums = [[Double]](repeating: [0, 0, 0], count: 24)
        for index in 0..<(side * side) {
            let base = index * 4
            let alpha = Double(pixels[base + 3]) / 255
            guard alpha >= 0.5 else { continue }
            let red = min(1, Double(pixels[base]) / 255 / alpha)
            let green = min(1, Double(pixels[base + 1]) / 255 / alpha)
            let blue = min(1, Double(pixels[base + 2]) / 255 / alpha)
            let high = max(red, green, blue)
            let low = min(red, green, blue)
            let lightness = (high + low) / 2
            guard lightness >= 0.1, lightness <= 0.95 else { continue }
            var hue = 0.0
            let delta = high - low
            if delta > 0 {
                if high == red { hue = (green - blue) / delta }
                else if high == green { hue = 2 + (blue - red) / delta }
                else { hue = 4 + (red - green) / delta }
                hue *= 60
                if hue < 0 { hue += 360 }
            }
            let bucket = min(23, Int(hue / 15))
            counts[bucket] += 1
            sums[bucket][0] += red
            sums[bucket][1] += green
            sums[bucket][2] += blue
        }
        guard let best = counts.indices.max(by: { counts[$0] < counts[$1] || (counts[$0] == counts[$1] && $0 > $1) }),
              counts[best] > 0 else { return neutral }
        let total = Double(counts[best])
        let r = Int((sums[best][0] / total * 255).rounded())
        let g = Int((sums[best][1] / total * 255).rounded())
        let b = Int((sums[best][2] / total * 255).rounded())
        return String(format: "#%02lX%02lX%02lX", r, g, b)
    }
}
#endif

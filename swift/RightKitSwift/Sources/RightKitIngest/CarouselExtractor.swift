#if canImport(UIKit) && !os(watchOS)
import CryptoKit
import Foundation
import UIKit

/// Public-post carousel capture: render the page, refuse a login wall,
/// then screenshot → click Next → screenshot until the frame stops changing,
/// and read the caption from `og:description`. OCR runs over each slide.
///
/// Public posts need no auth. Login-walled posts are detected and refused
/// rather than worked around.
///
/// A post is one artifact with slide-delimited sections, because a post is
/// one thing on a phone and the library is a flat list.
enum CarouselExtractor {
    private static let maxSlides = 20
    private static let slideSettleNanoseconds: UInt64 = 900_000_000

    /// Selector ladder, in order. No selector-memory file — one process, short
    /// sessions, not worth the mechanism.
    private static let nextSelectors = [
        "[aria-label='Next']",
        "button[aria-label='Next']",
        "svg[aria-label='Next']",
        "[data-testid='nextButton']",
    ]

    struct Output: Sendable {
        var title: String
        var text: String
    }

    @MainActor
    static func extract(urlString: String, configuration: IngestConfiguration) async throws -> Output {
        guard let url = URL(string: urlString), configuration.isAllowedURL(url) else {
            throw configuration.error(.invalidPostURL)
        }

        let session = WebViewSession(configuration: configuration)
        defer { session.close() }

        do {
            try await session.load(url)
        } catch {
            throw configuration.error(.postDidNotLoad)
        }

        if await isLoginWall(session) { throw configuration.error(.loginWall) }
        if let gate = await contentGate(session) { throw configuration.error(gate) }

        // Dismiss the "open in app" / dialog close button if one is present.
        _ = await session.click(selector: "svg[aria-label='Close']")

        let images = await captureSlides(session)
        guard !images.isEmpty else { throw configuration.error(.noSlides) }

        let caption = await session.eval(
            "document.querySelector('meta[property=\"og:description\"]')?.content || ''"
        ) as? String

        let ocrTexts: [String] = try await Task.detached(priority: .userInitiated) {
            try images.compactMap { image -> String? in
                guard let cgImage = image.cgImage else { return nil }
                return try OCRExtractor.recognizeText(in: cgImage)
            }
        }.value

        // Gate on what we CAPTURED, not just on what the DOM said before it
        // hydrated. Instagram renders its login wall and "Post isn't
        // available" page as an ordinary page, so screenshot+OCR will happily
        // turn an error screen into a confident-looking artifact. Checking the
        // pixels we're about to hand the user is the only reliable signal.
        if let wall = wallMessage(in: ocrTexts.joined(separator: "\n")) {
            throw configuration.error(wall)
        }

        var sections: [String] = []
        if let caption, !caption.isEmpty {
            sections.append(configuration.text(.captionSection(caption)))
        }
        for (index, text) in ocrTexts.enumerated() where !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            sections.append(configuration.text(.slideSection(number: index + 1, text: text)))
        }
        guard !sections.isEmpty else { throw configuration.error(.noSlides) }

        let title = caption.flatMap { $0.isEmpty ? nil : String($0.prefix(60)) }
            ?? url.lastPathComponent
        return Output(title: title, text: sections.joined(separator: "\n\n"))
    }

    /// Screenshot → advance → repeat. Stops when the frame repeats
    /// (hash dedupe: a Next click that changes nothing means the
    /// carousel ended) or nothing advances.
    @MainActor
    private static func captureSlides(_ session: WebViewSession) async -> [UIImage] {
        var images: [UIImage] = []
        var lastHash: String?

        for _ in 1...maxSlides {
            guard let image = await session.snapshot() else { break }
            let hash = digest(of: image)
            if let lastHash, hash == lastHash { break }
            lastHash = hash
            images.append(image)

            var advanced = false
            for selector in nextSelectors where await session.click(selector: selector) {
                advanced = true
                break
            }
            if !advanced { break }
            try? await Task.sleep(nanoseconds: slideSettleNanoseconds)
        }
        return images
    }

    /// Reads captured slide text for the wall/error screens Instagram renders
    /// as normal pages. Markers are deliberately paired ("log in" AND "sign
    /// up for instagram") so a caption that merely says "log in" isn't
    /// mistaken for a wall.
    static func wallMessage(in capturedText: String) -> IngestText? {
        let text = capturedText.lowercased()
        if text.contains("isn't available") || text.contains("isnt available")
            || text.contains("page not found") {
            return .capturedPostUnavailable
        }
        if text.contains("this account is private") {
            return .capturedAccountPrivate
        }
        if text.contains("age-restricted") || text.contains("confirm your age") {
            return .capturedPostAgeGated
        }
        if text.contains("log in") || text.contains("login"),
           text.contains("sign up for instagram") || text.contains("create new account") {
            return .loginWall
        }
        return nil
    }

    private static func digest(of image: UIImage) -> String {
        guard let data = image.pngData() else { return UUID().uuidString }
        return SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    @MainActor
    private static func isLoginWall(_ session: WebViewSession) async -> Bool {
        var href = session.currentURL?.absoluteString
        if href == nil {
            href = await session.eval("location.href") as? String
        }
        guard let href else { return false }
        return href.contains("/accounts/login") || href.contains("/login")
    }

    /// The page loaded, but it's
    /// telling us the content isn't there.
    @MainActor
    private static func contentGate(_ session: WebViewSession) async -> IngestText? {
        let text = (await session.eval("document.body?.innerText || ''") as? String ?? "").lowercased()
        if text.contains("sorry, this page isn't available") {
            return .pagePostUnavailable
        }
        if text.contains("this account is private") {
            return .pageAccountPrivate
        }
        if text.contains("age-restricted") || text.contains("confirm your age") {
            return .pagePostAgeGated
        }
        return nil
    }
}
#endif

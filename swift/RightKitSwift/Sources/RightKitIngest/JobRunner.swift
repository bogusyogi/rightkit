#if canImport(UIKit) && !os(watchOS)
import Foundation

/// Dispatches a job to its extractor. What runs on device:
/// article → readability fetch (+ WKWebView fallback for JS-rendered pages,
/// which is also how Threads text posts read); hosted video → the host's stream
/// resolver → on-device ASR; direct media URL → download → ASR;
/// local image → Vision OCR; local PDF → text-layer or rasterize+OCR; local
/// audio/video → on-device ASR. The remaining remote kinds are classified
/// then refused with a specific error until per-platform extractors exist.
enum JobRunner {
    static func run(
        job: Job,
        context: JobContext,
        importedFileURL: URL?,
        resolver: RemoteAudioResolver,
        configuration: IngestConfiguration,
        progress: @MainActor @escaping (JobStage, Double) -> Void
    ) async throws -> JobOutcome {
        if job.kind.needsDesktopPipeline { throw configuration.error(.unsupportedOnDevice(job.kind)) }

        switch job.kind {
        case .article, .threads:
            await progress(.downloading, 0.2)
            let article = try await ArticleExtractor.extract(urlString: job.input, configuration: configuration)
            await progress(.writing, 0.9)
            return JobOutcome(title: article.title, text: article.text, kind: job.kind, sourceInput: job.input)

        case .carousel, .instagramPostMaybe:
            // A public post: render it, walk the slides, OCR each. A single
            // image post is simply a one-slide carousel — the Next click finds
            // nothing and the loop ends. Video posts (reels) can't be reached
            // this way and stay desktop-only.
            await progress(.downloading, 0.2)
            let carousel = try await CarouselExtractor.extract(urlString: job.input, configuration: configuration)
            await progress(.writing, 0.9)
            return JobOutcome(title: carousel.title, text: carousel.text, kind: job.kind, sourceInput: job.input)

        case .youtube, .mediaUrl:
            await progress(.downloading, 0.15)
            let audio = try await MediaURLExtractor.fetchAudio(
                for: job.kind, input: job.input, resolver: resolver, configuration: configuration
            )
            defer { try? FileManager.default.removeItem(at: audio.fileURL) }
            // Cancellation seam: the download aborts via URLSession, but a
            // cancel that lands right after it must not start transcription.
            try Task.checkCancellation()
            await progress(.transcribing, 0.4)
            let result = try await MediaTranscriber.extract(
                fileURL: audio.fileURL,
                context: context,
                configuration: configuration
            )
            await progress(.writing, 0.95)
            return JobOutcome(
                title: audio.title ?? job.input,
                text: result.text,
                kind: job.kind,
                sourceInput: job.input,
                asrEngine: result.engine
            )

        case .text:
            let body = job.input.trimmingCharacters(in: .whitespacesAndNewlines)
            let firstLine = body.split(whereSeparator: \.isNewline).first.map(String.init) ?? body
            let title = firstLine.count > 60 ? String(firstLine.prefix(60)) + "…" : firstLine
            return JobOutcome(title: title, text: body, kind: .text, sourceInput: job.input)

        case .localFile:
            guard let fileURL = importedFileURL,
                  FileManager.default.fileExists(atPath: fileURL.path) else {
                throw configuration.error(.missingImportedFile)
            }
            return try await runLocalFile(
                job: job, fileURL: fileURL, context: context, configuration: configuration, progress: progress
            )

        default:
            throw configuration.error(.unsupportedFileType(job.input))
        }
    }

    private static func runLocalFile(
        job: Job,
        fileURL: URL,
        context: JobContext,
        configuration: IngestConfiguration,
        progress: @MainActor @escaping (JobStage, Double) -> Void
    ) async throws -> JobOutcome {
        let path = job.input
        let title = (job.input as NSString).lastPathComponent

        if SourceDetect.isImagePath(path) {
            await progress(.writing, 0.4)
            let text = try await Task.detached(priority: .userInitiated) {
                try OCRExtractor.extract(fileURL: fileURL, configuration: configuration)
            }.value
            return JobOutcome(title: title, text: text, kind: .localFile, sourceInput: job.input)
        }

        if SourceDetect.isPDFPath(path) {
            await progress(.writing, 0.3)
            let text = try await Task.detached(priority: .userInitiated) {
                try PDFExtractor.extract(fileURL: fileURL, configuration: configuration)
            }.value
            return JobOutcome(title: title, text: text, kind: .localFile, sourceInput: job.input)
        }

        if SourceDetect.isMediaPath(path) {
            await progress(.transcribing, 0.2)
            let result = try await MediaTranscriber.extract(
                fileURL: fileURL,
                context: context,
                configuration: configuration
            )
            return JobOutcome(
                title: title,
                text: result.text,
                kind: .localFile,
                sourceInput: job.input,
                asrEngine: result.engine
            )
        }

        throw configuration.error(.unsupportedFileType(title))
    }
}
#endif

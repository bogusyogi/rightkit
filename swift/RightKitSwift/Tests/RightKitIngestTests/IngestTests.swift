import Foundation
import RightKitFS
import Testing
@testable import RightKitIngest

@Suite struct IngestTests {
    @Test func sourceDetectClassifiesURLsLocalFilesAndUnknownInputs() {
        #expect(SourceDetect.classify("https://www.instagram.com/reel/abc123/") == .instagramReel)
        #expect(SourceDetect.classify("https://m.instagram.com/reels/abc123/") == .instagramReel)
        #expect(SourceDetect.classify("https://instagram.com/p/xyz/") == .instagramPostMaybe)
        #expect(SourceDetect.classify("https://instagram.com/someuser") == .article)
        #expect(SourceDetect.classify("https://youtu.be/dQw4w9WgXcQ") == .youtube)
        #expect(SourceDetect.classify("https://www.youtube.com/watch?v=123") == .youtube)
        #expect(SourceDetect.classify("https://vm.tiktok.com/ZM123/") == .tiktok)
        #expect(SourceDetect.classify("https://www.threads.net/@user/post/1") == .threads)
        #expect(SourceDetect.classify("https://fb.watch/abc/") == .facebook)
        #expect(SourceDetect.classify("https://x.com/user/status/1") == .videoUrl)
        #expect(SourceDetect.classify("https://cdn.example.com/episode.mp3") == .mediaUrl)
        #expect(SourceDetect.classify("https://example.com/blog/post") == .article)
        #expect(SourceDetect.classify("/Users/demo/audio.m4a") == .localFile)
        #expect(SourceDetect.classify("file:///Users/demo/slides.PDF") == .localFile)
        #expect(SourceDetect.classify("~/Pictures/photo.heic") == .localFile)
        #expect(SourceDetect.classify("/Users/demo/notes.txt") == .unknown)
        #expect(SourceDetect.classify("   ") == .unknown)
        #expect(SourceDetect.classify("plain pasted text") == .unknown)

        #expect(SourceDetect.isImagePath("scan.WEBP"))
        #expect(!SourceDetect.isImagePath("clip.mp4"))
        #expect(SourceDetect.isMediaPath("clip.MOV"))
        #expect(SourceDetect.isPDFPath("doc.pdf"))
        #expect(!SourceDetect.isPDFPath("doc.png"))
    }

    @Test func jobKindDesktopRequirementAndStageTransitions() {
        for desktopKind in [JobKind.instagramReel, .tiktok, .facebook, .videoUrl] {
            #expect(desktopKind.needsDesktopPipeline)
        }
        for deviceKind in [JobKind.youtube, .mediaUrl, .article, .threads, .carousel, .instagramPostMaybe, .localFile, .text, .unknown] {
            #expect(!deviceKind.needsDesktopPipeline)
        }

        for cancellable in [JobStage.queued, .detecting, .downloading, .transcribing, .writing, .queuedOnMac] {
            #expect(cancellable.isCancellable)
            #expect(!cancellable.isRetryable)
        }
        #expect(!JobStage.done.isCancellable)
        #expect(!JobStage.done.isRetryable)
        #expect(!JobStage.error.isCancellable)
        #expect(JobStage.error.isRetryable)
        #expect(!JobStage.cancelled.isCancellable)
        #expect(JobStage.cancelled.isRetryable)
    }

    @Test func jobLabelPrefersTitleAndCleansURLSlugs() {
        var titled = Job(input: "https://example.com/some-slug", kind: .article)
        titled.title = "Custom Title"
        #expect(JobLabel.label(for: titled) == "Custom Title")

        #expect(JobLabel.label(forInput: "https://www.example.com/blog/swift_regression-tests") == "example.com — swift regression tests")
        #expect(JobLabel.label(forInput: "https://www.youtube.com/watch?v=abc") == "youtube.com")
        #expect(JobLabel.label(forInput: "https://example.com/a") == "example.com")
        #expect(JobLabel.label(forInput: "not a url") == "not a url")
    }

    @Test func markdownExportFormatsMetadataAndSanitizesFilename() {
        let config = IngestConfiguration(
            sharedModelGroupID: "group.test",
            sharedModelSubpath: "models",
            modelDirectoryName: "parakeet",
            requiredModelEntries: [],
            localModelRoot: URL(fileURLWithPath: "/tmp"),
            isAllowedURL: { _ in true },
            record: { _, _ in },
            text: { item in
                switch item {
                case .untitledHeading: return "Untitled"
                case .fallbackFileName: return "Transcript"
                case let .markdownSource(src): return "Source: \(src)"
                case let .markdownDate(date): return "Date: \(date)"
                case let .markdownEngine(engine): return "Engine: \(engine)"
                default: return ""
                }
            }
        )

        let artifact = Artifact(
            id: UUID(),
            title: "Line1\nLine2: /Bad*Name?",
            kind: .youtube,
            sourceInput: "https://youtu.be/abc",
            createdAt: Date(timeIntervalSince1970: 1_700_000_000),
            asrEngine: .parakeet
        )
        let export = MarkdownExport(artifact: artifact, text: "  Body text  ", engineName: "Parakeet", configuration: config)
        let md = export.markdown
        #expect(md.hasPrefix("# Line1 Line2: /Bad*Name?\n\n"))
        #expect(md.contains("Source: https://youtu.be/abc"))
        #expect(md.contains("Date: "))
        #expect(md.contains("Engine: Parakeet"))
        #expect(md.contains("---\n\nBody text\n"))
        #expect(!export.fileName.contains("/"))
        #expect(!export.fileName.contains(":"))
        #expect(!export.fileName.contains("*"))
        #expect(!export.fileName.contains("?"))

        let blankTitle = Artifact(
            id: UUID(),
            title: "   ",
            kind: .text,
            sourceInput: "multi\nline paste",
            createdAt: Date(timeIntervalSince1970: 1_700_000_000)
        )
        let blankExport = MarkdownExport(artifact: blankTitle, text: "hello", engineName: nil, configuration: config)
        #expect(blankExport.markdown.hasPrefix("# Untitled\n\n"))
        #expect(!blankExport.markdown.contains("Source:"))
        #expect(!blankExport.markdown.contains("Engine:"))
        #expect(blankExport.fileName == "Transcript")

        #expect(ASREngine.apple.id == "apple")
        #expect(ASREngine.parakeet.id == "parakeet")
    }

    @MainActor
    @Test func artifactStoreSavesSearchesDeletesAndRebuildsCorruptIndex() throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rk-ingest-test-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let root = try RightKitAppRoot(root: dir, name: "IngestTest")
        let store = ArtifactStore(root: root)
        #expect(store.loadState == .empty)

        let first = try store.save(
            outcome: JobOutcome(
                title: "Swift Concurrency Notes",
                text: "Actors isolate mutable state.",
                kind: .article,
                sourceInput: "https://example.com/concurrency"
            ),
            job: Job(input: "https://example.com/concurrency", kind: .article)
        )
        let second = try store.save(
            outcome: JobOutcome(
                title: "Audio Memo",
                text: "Transcribed memo body.",
                kind: .localFile,
                sourceInput: "/tmp/memo.m4a",
                asrEngine: .parakeet
            ),
            job: Job(input: "/tmp/memo.m4a", kind: .localFile)
        )

        #expect(store.loadState == .loaded)
        #expect(store.text(for: first) == "Actors isolate mutable state.")
        #expect(store.matching("   ").count == 2)
        #expect(store.matching("CONCURRENCY").map(\.id) == [first.id])
        #expect(store.matching("memo.m4a").map(\.id) == [second.id])

        // Corrupt index.json and reload: store rebuilds from intact per-artifact folders.
        let indexURL = try root.path("artifacts/index.json")
        try Data("{corrupt".utf8).write(to: indexURL)
        let rebuilt = ArtifactStore(root: root)
        #expect(rebuilt.loadState == .loaded)
        #expect(Set(rebuilt.artifacts.map(\.id)) == [first.id, second.id])

        // Deletion records tombstone until cleared.
        try rebuilt.delete(first)
        #expect(rebuilt.artifact(id: first.id) == nil)
        #expect(rebuilt.recordedDeletions == [first.id])
        try rebuilt.clearRecordedDeletions([first.id])
        #expect(rebuilt.recordedDeletions.isEmpty)
    }
}

import Foundation

extension SynthesisPipeline {
    /// The whole request as one crossfaded chunk.
    func stitchedChunks(for text: String) -> AsyncThrowingStream<AudioChunk, Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    let result = try await self.synthesize(text)
                    let samples = result.audio.withUnsafeBytes { Array($0.bindMemory(to: Float.self)) }
                    continuation.yield(AudioChunk(
                        index: 0, count: 1, text: text, sourceRange: 0 ..< text.utf8.count,
                        samples: samples, format: result.format))
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: error)
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }
}

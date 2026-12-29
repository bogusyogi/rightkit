import Foundation
import Testing
@testable import RightKitCLIProtocol

private struct SampleParams: Codable, Equatable, Sendable {
    let path: String
    let count: Int
}

private struct SampleOutput: Codable, Equatable, Sendable {
    let status: String
}

@Suite struct LineJSONTests {
    @Test func encodesCompactNewlineTerminatedJSONWithoutEscapingSlashes() throws {
        let request = LineRequest(id: "req-1", method: "fs.stat", params: SampleParams(path: "/tmp/a/b", count: 3))
        let frame = try LineJSON.encode(request)

        #expect(frame.last == 0x0A)
        let body = Data(frame.dropLast())
        let text = try #require(String(data: body, encoding: .utf8))
        #expect(!text.contains("\n"))
        #expect(text.contains("/tmp/a/b"))
        #expect(!text.contains("\\/"))

        let decoded = try LineJSON.decode(LineRequest<SampleParams>.self, from: body)
        #expect(decoded.id == "req-1")
        #expect(decoded.method == "fs.stat")
        #expect(decoded.params == SampleParams(path: "/tmp/a/b", count: 3))
    }

    @Test func responseSuccessAndFailureRoundTrip() throws {
        let ok = LineResponse.success(id: "1", result: SampleOutput(status: "done"))
        let okBody = Data((try LineJSON.encode(ok)).dropLast())
        let decodedOK = try LineJSON.decode(LineResponse<SampleOutput>.self, from: okBody)
        #expect(decodedOK.id == "1")
        #expect(decodedOK.ok)
        #expect(decodedOK.result == SampleOutput(status: "done"))
        #expect(decodedOK.error == nil)

        let err = LineResponse<SampleOutput>.failure(id: "2", message: "denied")
        let errBody = Data((try LineJSON.encode(err)).dropLast())
        let decodedErr = try LineJSON.decode(LineResponse<SampleOutput>.self, from: errBody)
        #expect(decodedErr.id == "2")
        #expect(!decodedErr.ok)
        #expect(decodedErr.result == nil)
        #expect(decodedErr.error == "denied")
    }

    @Test func decodeMalformedThrowsMalformedError() {
        do {
            _ = try LineJSON.decode(SampleOutput.self, from: Data("{not-json".utf8))
            Issue.record("expected LineJSONError.malformed")
        } catch let error as LineJSONError {
            if case .malformed = error {
                // Expected.
            } else {
                Issue.record("unexpected LineJSONError: \(error)")
            }
        } catch {
            Issue.record("unexpected error: \(error)")
        }
    }

    @Test func readerReassemblesSplitChunksAndMultipleFramesPerChunk() throws {
        var reader = LineJSONReader()
        let first = try LineJSON.encode(SampleOutput(status: "one"))
        let second = try LineJSON.encode(SampleOutput(status: "two"))

        let splitAt = first.count / 2
        let part1 = Data(first.prefix(splitAt))
        let part2 = Data(first.dropFirst(splitAt)) + second + Data("{\"status\":".utf8)

        let frames1 = try reader.append(part1)
        #expect(frames1.isEmpty)
        #expect(reader.bufferedByteCount == part1.count)

        let frames2 = try reader.append(part2)
        #expect(frames2.count == 2)
        #expect(try LineJSON.decode(SampleOutput.self, from: frames2[0]) == SampleOutput(status: "one"))
        #expect(try LineJSON.decode(SampleOutput.self, from: frames2[1]) == SampleOutput(status: "two"))
        #expect(reader.bufferedByteCount == Data("{\"status\":".utf8).count)

        let frames3 = try reader.append(Data("\"three\"}\n".utf8))
        #expect(frames3.count == 1)
        #expect(try LineJSON.decode(SampleOutput.self, from: frames3[0]) == SampleOutput(status: "three"))
        #expect(reader.bufferedByteCount == 0)
    }

    @Test func readerEnforcesLineLimitResetsBufferAndResyncs() throws {
        var reader = LineJSONReader(maxLineBytes: 16)
        #expect(throws: LineJSONError.lineTooLarge(limit: 16)) {
            _ = try reader.append(Data(repeating: 0x61, count: 17))
        }
        #expect(reader.bufferedByteCount == 0)

        let valid = try LineJSON.encode(SampleOutput(status: "ok"))
        let frames = try reader.append(valid)
        #expect(frames.count == 1)
        #expect(try LineJSON.decode(SampleOutput.self, from: frames[0]) == SampleOutput(status: "ok"))
    }

    @Test func readerClampsNonPositiveMaxLineBytesToOne() {
        let reader = LineJSONReader(maxLineBytes: 0)
        #expect(reader.maxLineBytes == 1)
    }
}

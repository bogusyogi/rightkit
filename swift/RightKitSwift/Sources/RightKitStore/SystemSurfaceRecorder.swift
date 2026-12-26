import Foundation

/// The app's recorder as intents, controls, Live Activities and its own screen drive it.
@MainActor
public protocol SystemSurfaceRecorder: AnyObject {
    var isRecording: Bool { get }
    func startFromSystemSurface(source: String) async throws
    func stopAndCopyFromSystemSurface(source: String) async throws -> String
    func cancelFromSystemSurface(source: String) async throws
    func toggle(source: String) async throws
}

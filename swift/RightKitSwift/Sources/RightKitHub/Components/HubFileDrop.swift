#if canImport(UniformTypeIdentifiers) && !os(watchOS) && !os(tvOS)
import SwiftUI
import UniformTypeIdentifiers

extension View {
    /// Accepts dropped files and hands over the URL of each one.
    public func hubFileDrop(isTargeted: Binding<Bool>, perform: @escaping @MainActor @Sendable (URL) -> Void) -> some View {
        onDrop(of: [UTType.fileURL], isTargeted: isTargeted) { providers in
            for provider in providers {
                _ = provider.loadObject(ofClass: URL.self) { url, _ in
                    guard let url else { return }
                    Task { @MainActor in perform(url) }
                }
            }
            return true
        }
    }
}
#endif

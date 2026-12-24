import SwiftUI

extension View {
    /// Stops reading aloud when the conversation on screen changes and when this view goes away.
    public func stopsReading<Conversation: Equatable>(
        _ playback: PlaybackController, whenChanged conversation: Conversation
    ) -> some View {
        onChange(of: conversation) { _, _ in playback.stop() }
            .onDisappear { playback.stop() }
    }
}

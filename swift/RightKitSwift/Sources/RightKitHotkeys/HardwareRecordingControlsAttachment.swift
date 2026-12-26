#if os(iOS)
import SwiftUI

/// Invisible view that runs ``HardwareRecordingControls`` while it is on screen: installs them for
/// the host, follows the scene phase and pointer, and uninstalls them when it leaves.
public struct HardwareRecordingControlsAttachment: View {
    @Environment(\.scenePhase) private var scenePhase
    @State private var host: (any HardwareRecordingHost)?
    private let controls: HardwareRecordingControls
    private let makeHost: @MainActor () -> any HardwareRecordingHost

    /// `makeHost` runs once; the view keeps what it returns.
    public init(
        controls: HardwareRecordingControls,
        makeHost: @escaping @MainActor () -> any HardwareRecordingHost
    ) {
        self.controls = controls
        self.makeHost = makeHost
    }

    public var body: some View {
        HardwarePointerProbe { point, window in
            controls.updatePointer(point: point, in: window)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .onAppear {
            let host = self.host ?? makeHost()
            self.host = host
            controls.install(host: host)
            controls.updateScenePhase(scenePhase)
        }
        .onChange(of: scenePhase) { _, phase in controls.updateScenePhase(phase) }
        .onDisappear { controls.uninstall() }
        .accessibilityHidden(true)
    }
}
#endif

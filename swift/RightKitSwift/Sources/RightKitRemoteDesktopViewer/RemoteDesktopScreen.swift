#if os(iOS)
import SwiftUI

/// The remote desktop screen: view-only until the owner taps Control.
public struct RemoteDesktopScreen: View {
    private let title: String
    @State private var session: RemoteDesktopSession
    @State private var keyboardShown = false
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.dismiss) private var dismiss

    public init(title: String, transport: any RemoteDesktopTransport) {
        self.title = title
        _session = State(initialValue: RemoteDesktopSession(transport: transport))
    }

    public var body: some View {
        VStack(spacing: 0) {
            topBar
            ZStack {
                RemoteDesktopSurface(session: session, mode: session.mode,
                                     controlling: session.canSendInput, keyboardShown: $keyboardShown)
                cover
            }
            if session.controlling { keyBar }
        }
        .background(Color.black.ignoresSafeArea())
        .preferredColorScheme(.dark)
        .task { await session.run() }
        .task {
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(250))
                session.checkFreshness()
            }
        }
        .onChange(of: scenePhase) { _, phase in
            switch phase {
            case .active: break
            case .background: session.stop()
            default: session.releaseAll()
            }
        }
        .onChange(of: session.controlling) { _, controlling in
            if !controlling { keyboardShown = false }
        }
        .onDisappear { session.stop() }
    }

    private var topBar: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(.headline).lineLimit(1)
                Text("\(session.path.label) · \(session.controlling ? "Controlling" : "View only")")
                    .font(.caption).foregroundStyle(.secondary)
                    .accessibilityIdentifier("desktop.path")
            }
            Spacer(minLength: 8)
            if session.controlling {
                Picker("Pointer", selection: Bindable(session).mode) {
                    Text("Trackpad").tag(RemoteDesktopPointerMode.trackpad)
                    Text("Touch").tag(RemoteDesktopPointerMode.direct)
                }
                .pickerStyle(.segmented)
                .fixedSize()
                Button("View only") { session.endControl() }
                    .accessibilityIdentifier("desktop.viewOnly")
            } else {
                Button("Control") { session.requestControl() }
                    .buttonStyle(.borderedProminent)
                    .disabled(session.picture != .live || session.controlRequested)
                    .accessibilityIdentifier("desktop.control")
            }
            Button(session.path == .stopped ? "Close" : "Stop", role: .destructive) {
                session.stop()
                dismiss()
            }
            .accessibilityIdentifier("desktop.stop")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }

    @ViewBuilder
    private var cover: some View {
        if let message {
            ZStack {
                Color.black.opacity(session.picture == .stale ? 0.85 : 1)
                Text(message)
                    .font(.subheadline)
                    .multilineTextAlignment(.center)
                    .padding(24)
            }
            .accessibilityIdentifier("desktop.cover")
        }
    }

    private var message: String? {
        if session.path == .stopped { return session.stopReason ?? "Stopped." }
        if session.path == .reconnecting { return "Reconnecting. No live picture." }
        switch session.picture {
        case .waiting: return "Waiting for the picture."
        case .stale: return "Not live. No new picture from the computer."
        case .live: return nil
        }
    }

    private var keyBar: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 6) {
                ForEach(RemoteDesktopModifier.allCases, id: \.self) { modifier in
                    keyButton(Self.label(modifier), on: session.latched.contains(modifier)) {
                        session.toggle(modifier)
                    }
                }
                keyButton("Esc") { session.tap(.escape) }
                keyButton("Tab") { session.tap(.tab) }
                keyButton("←") { session.tap(.left) }
                keyButton("↓") { session.tap(.down) }
                keyButton("↑") { session.tap(.up) }
                keyButton("→") { session.tap(.right) }
                keyButton("Keyboard", on: keyboardShown) { keyboardShown.toggle() }
            }
            .padding(8)
        }
        .scrollIndicators(.hidden)
    }

    private func keyButton(_ text: String, on: Bool = false, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(text)
                .font(.footnote.weight(.medium))
                .frame(minWidth: 44, minHeight: 44)
                .padding(.horizontal, 4)
                .background(on ? Color.accentColor : Color.white.opacity(0.14), in: RoundedRectangle(cornerRadius: 8))
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    private static func label(_ modifier: RemoteDesktopModifier) -> String {
        switch modifier {
        case .control: "Ctrl"
        case .alternate: "Alt"
        case .command: "Cmd"
        case .shift: "Shift"
        case .windows: "Win"
        }
    }
}

/// How the app hands the screen a connection to one computer. Nil until a session engine provides it.
/// `connect` must open nothing until `start()`, because SwiftUI may call it more than once.
public struct RemoteDesktopConnector: Sendable {
    public let connect: @MainActor @Sendable (_ computerID: String) -> any RemoteDesktopTransport

    public init(connect: @escaping @MainActor @Sendable (String) -> any RemoteDesktopTransport) {
        self.connect = connect
    }
}

extension EnvironmentValues {
    @Entry public var remoteDesktopConnector: RemoteDesktopConnector?
}
#endif

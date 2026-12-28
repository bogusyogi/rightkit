#if os(iOS)
import SwiftUI
import UIKit

/// The terminal to one computer: host key enrolment, an explicit choice of a new shell or a session
/// to resume, then the terminal with its key bar.
public struct RemoteTerminalScreen: View {
    private let title: String
    @State private var model: RemoteTerminalModel
    @State private var box = RemoteTerminalViewBox()
    @State private var newName = "phone"
    @State private var confirmForget = false
    @Environment(\.dismiss) private var dismiss

    public init(title: String, transport: any RemoteTerminalTransport) {
        self.title = title
        _model = State(initialValue: RemoteTerminalModel(transport: transport))
    }

    public var body: some View {
        NavigationStack {
            Group {
                switch model.phase {
                case .loading: ProgressView()
                case .enrol: enrolment
                case .choose: chooser
                case .terminal: terminal
                }
            }
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("Close") {
                        model.close()
                        dismiss()
                    }
                    .accessibilityIdentifier("terminal.close")
                }
                if model.phase == .terminal {
                    ToolbarItem(placement: .topBarTrailing) {
                        Button("Sessions") { Task { await model.leaveTerminal() } }
                            .accessibilityIdentifier("terminal.sessions")
                    }
                }
            }
        }
        .task { await model.load() }
        .onDisappear { model.close() }
        .confirmationDialog("Forget the trusted host key?", isPresented: $confirmForget, titleVisibility: .visible) {
            Button("Forget and check again", role: .destructive) { model.enrolAgain() }
        } message: {
            Text("Only do this if you know why the computer's key changed.")
        }
    }

    @ViewBuilder
    private var status: some View {
        if let state = model.state {
            Text(state.label)
                .font(.footnote.weight(.semibold))
                .foregroundStyle(state == .connected ? .green : .orange)
                .accessibilityIdentifier("terminal.state")
        }
        if let message = model.message {
            Text(message).font(.footnote).foregroundStyle(.secondary)
        }
    }

    private var enrolment: some View {
        Form {
            Section("User name on \(title)") {
                TextField("User name", text: $model.userName)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .accessibilityIdentifier("terminal.user")
            }
            Section {
                Text(model.publicKey).font(.caption.monospaced()).textSelection(.enabled)
                Button("Copy public key") { UIPasteboard.general.string = model.publicKey }
            } header: {
                Text("This phone's key")
            } footer: {
                Text("Add it to ~/.ssh/authorized_keys on \(title). The private key stays on this phone.")
            }
            Section {
                if let presented = model.presented {
                    Text(presented.fingerprint)
                        .font(.callout.monospaced())
                        .textSelection(.enabled)
                        .accessibilityIdentifier("terminal.fingerprint")
                    Button("Trust this computer") { Task { await model.trustPresented() } }
                        .disabled(model.userName.isEmpty)
                        .accessibilityIdentifier("terminal.trust")
                } else {
                    Button("Read host key") { Task { await model.readHostKey() } }
                        .disabled(model.busy)
                        .accessibilityIdentifier("terminal.readHostKey")
                }
                status
            } header: {
                Text("Host key")
            } footer: {
                Text("Compare the fingerprint with ssh-keygen -lf on \(title) before trusting it.")
            }
        }
    }

    private var chooser: some View {
        Form {
            Section {
                if model.supportsSessions {
                    TextField("Session name", text: $newName)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                }
                Button("New shell") { Task { await model.newShell(named: newName) } }
                    .disabled(model.busy || (model.supportsSessions && newName.isEmpty))
                    .accessibilityIdentifier("terminal.new")
                status
            } footer: {
                if !model.supportsSessions {
                    Text("A Windows shell ends when the connection does. It cannot be resumed.")
                }
            }
            if model.supportsSessions {
                Section("Resume session") {
                    if model.sessions.isEmpty {
                        Text(model.busy ? "Loading" : "No sessions").foregroundStyle(.secondary)
                    }
                    ForEach(model.sessions, id: \.self) { name in
                        Button(name) { Task { await model.resume(name) } }
                            .disabled(model.busy)
                            .accessibilityIdentifier("terminal.resume.\(name)")
                    }
                    Button("Refresh") { Task { await model.refreshSessions() } }
                        .disabled(model.busy)
                }
            }
            Section {
                Button("Forget host key", role: .destructive) { confirmForget = true }
            }
        }
    }

    private var terminal: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) { status }
                .padding(.horizontal, 12)
                .padding(.vertical, 4)
            RemoteTerminalSurface(model: model, box: box)
            keyBar
        }
    }

    private var keyBar: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 8) {
                key("Ctrl", id: "ctrl", on: model.controlLatched) { model.controlLatched.toggle() }
                key("Esc", id: "esc") { model.type(Data([0x1b])) }
                key("Tab", id: "tab") { model.type(Data([0x09])) }
                key("←", id: "left") { arrow("D") }
                key("↓", id: "down") { arrow("B") }
                key("↑", id: "up") { arrow("A") }
                key("→", id: "right") { arrow("C") }
                key("Keyboard", id: "keyboard") { box.toggleKeyboard() }
            }
            .padding(8)
        }
        .scrollIndicators(.hidden)
        .background(.bar)
    }

    private func arrow(_ final: Character) {
        model.type(Data("\u{1b}\(box.applicationCursor ? "O" : "[")\(final)".utf8))
    }

    private func key(_ label: String, id: String, on: Bool = false, action: @escaping () -> Void) -> some View {
        Button(label, action: action)
            .buttonStyle(.bordered)
            .tint(on ? Color.accentColor : Color.secondary)
            .frame(minHeight: 44)
            .accessibilityIdentifier("terminal.key.\(id)")
    }
}
#endif

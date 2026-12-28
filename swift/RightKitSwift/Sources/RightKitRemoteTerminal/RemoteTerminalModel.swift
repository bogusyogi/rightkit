import Foundation
import Observation

/// The screen's state over one transport.
@MainActor @Observable
public final class RemoteTerminalModel {
    public enum Phase: Equatable {
        case loading
        /// No host key is trusted yet, or no user name is set.
        case enrol
        case choose
        case terminal
    }

    public private(set) var phase: Phase = .loading
    public private(set) var state: RemoteTerminalState?
    public private(set) var message: String?
    public private(set) var publicKey = ""
    public private(set) var presented: RemoteTerminalHostKey?
    public private(set) var sessions: [String] = []
    public private(set) var busy = false
    public var userName: String
    public var controlLatched = false

    private let transport: any RemoteTerminalTransport
    private var channel: (any RemoteTerminalChannel)?
    private var reader: Task<Void, Never>?
    private var size = (cols: 80, rows: 24)
    private var buffered: [Data] = []
    private var sink: ((Data) -> Void)?
    private var typed: [Data] = []
    private var typing = false
    /// Counts the closes, so that a channel which arrives after one is not kept.
    private var closes = 0

    public init(transport: any RemoteTerminalTransport) {
        self.transport = transport
        userName = transport.userName
    }

    public var supportsSessions: Bool { transport.supportsSessions }

    public func load() async {
        guard phase == .loading else { return }
        do { publicKey = try await transport.publicKey() } catch { report(error) }
        if transport.trustedHostKey == nil || transport.userName.isEmpty {
            phase = .enrol
        } else {
            phase = .choose
            await refreshSessions()
        }
    }

    public func readHostKey() async {
        await working { self.presented = try await self.transport.presentedHostKey() }
    }

    /// Trusts exactly the key whose fingerprint is on screen.
    public func trustPresented() async {
        let name = userName.trimmingCharacters(in: .whitespaces)
        guard let presented, !name.isEmpty else { return }
        do {
            try transport.trust(presented)
            transport.userName = name
        } catch { return report(error) }
        self.presented = nil
        state = nil
        phase = .choose
        await refreshSessions()
    }

    public func enrolAgain() {
        closeChannel()
        do { try transport.forgetHostKey() } catch { return report(error) }
        presented = nil
        state = nil
        message = nil
        sessions = []
        phase = .enrol
    }

    public func refreshSessions() async {
        guard supportsSessions else { return }
        await working { self.sessions = try await self.transport.sessions() }
    }

    public func newShell(named name: String) async {
        await open(.newSession(name))
    }

    public func resume(_ name: String) async { await open(.resumeSession(name)) }

    private func open(_ what: RemoteTerminalOpen) async {
        await working {
            let closed = self.closes
            let channel = try await self.transport.open(what, cols: self.size.cols, rows: self.size.rows)
            guard closed == self.closes else { return channel.close() }
            self.channel = channel
            self.state = .connected
            self.buffered = []
            self.phase = .terminal
            let events = channel.events()
            self.reader = Task { [weak self] in
                for await event in events { self?.receive(event) }
                self?.ended()
            }
        }
    }

    public func leaveTerminal() async {
        closeChannel()
        state = nil
        message = nil
        controlLatched = false
        phase = .choose
        await refreshSessions()
    }

    public func close() { closeChannel() }

    private func closeChannel() {
        closes += 1
        reader?.cancel()
        reader = nil
        channel?.close()
        channel = nil
        sink = nil
        typed = []
    }

    private func receive(_ event: RemoteTerminalEvent) {
        switch event {
        case .output(let data):
            if let sink { sink(data) } else { buffered.append(data) }
        case .state(let next):
            state = next
            // The size may have changed while there was no connection.
            if next == .connected { channel?.resize(cols: size.cols, rows: size.rows) }
        }
    }

    private func ended() {
        if let state, !state.isOver { self.state = .closed }
    }

    func attach(_ sink: @escaping (Data) -> Void) {
        self.sink = sink
        buffered.forEach(sink)
        buffered = []
    }

    func resize(cols: Int, rows: Int) {
        guard cols > 0, rows > 0 else { return }
        size = (cols, rows)
        channel?.resize(cols: cols, rows: rows)
    }

    /// Keys go out in the order typed. With Ctrl latched, one letter becomes its control code.
    func type(_ data: Data) {
        guard state == .connected else { return }
        var data = data
        if controlLatched, data.count == 1, let byte = data.first, (0x40...0x7f).contains(byte) {
            data = Data([byte & 0x1f])
            controlLatched = false
        }
        typed.append(data)
        guard !typing else { return }
        typing = true
        Task {
            while !typed.isEmpty, let channel {
                let next = typed.removeFirst()
                do { try await channel.send(next) } catch {
                    typed = []
                    message = error.localizedDescription
                }
            }
            typing = false
        }
    }

    private func working(_ work: () async throws -> Void) async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        message = nil
        do { try await work() } catch { report(error) }
    }

    private func report(_ error: Error) {
        if let failure = error as? RemoteTerminalFailure { state = failure.state }
        message = error.localizedDescription
    }
}

import Foundation
import RightKitMeshLink

/// Where a mesh path stands for one computer, as the phone sees it.
public enum MeshPathState: Sendable, Equatable {
    case nearby, direct, relayed, connecting, offline
}

/// The phone's client of the computers it is paired with: pairing, the peer list and the JSON-line calls over the mesh.
public actor MeshChatClient {
    let configuration: MeshChatConfiguration
    private var meshLink: MeshLink?
    private var reachable: [String: Bool] = [:]
    private var accountNames: [String: [String: String]] = [:]
    private var lastOutcomeOK: [String: Bool] = [:]
    private var lastPeersFailure: String?
    private var lastResumeFailure: String?

    public init(configuration: MeshChatConfiguration) {
        self.configuration = configuration
    }

    func event(_ name: String, _ detail: String = "", failed: Bool = false) {
        configuration.log(name, detail, failed)
    }

    public func link() async -> MeshLink {
        if let meshLink { return meshLink }
        let name = await configuration.deviceName()
        let state = configuration.stateDirectory
        let hostsAge = (try? FileManager.default.attributesOfItem(atPath: state.appendingPathComponent("hosts.json").path)[.modificationDate] as? Date)
            .map { "\(Int(Date().timeIntervalSince($0)))s" } ?? "absent"
        event("mesh.init", "app=\(configuration.appVersion) hosts_json_age=\(hostsAge)")
        let created = MeshLink(
            stateDirectory: state,
            relayURL: configuration.relayURL,
            deviceName: name,
            keychainService: configuration.keychainService,
            pairingALPN: configuration.pairingALPN,
            uriSchemes: configuration.uriSchemes,
            events: configuration.log
        )
        meshLink = created
        return created
    }

    public func beginPairing(qr: String) async throws -> PairingStep {
        lastResumeFailure = nil
        let prompt: PairingPrompt
        do { prompt = try await link().beginPairing(uri: qr) } catch {
            event("pair.begin", "outcome=error \(MeshLogText.describe(error))", failed: true)
            throw error
        }
        event("pair.begin", "outcome=ok host=\(MeshLogText.short(prompt.hostDeviceID)) auto=\(prompt.autoJoin)")
        if prompt.autoJoin {
            var asks = 0
            while true {
                do {
                    let paired = try await link().completePairing(id: prompt.id, code: "")
                    reachable[paired.id] = true
                    return PairingStep(id: prompt.id, hostName: paired.name, fingerprint: prompt.fingerprint, joined: true)
                } catch let pending as MeshLinkError where pending.code == "pending" && asks < 5 && !Task.isCancelled {
                    asks += 1
                }
            }
        }
        return PairingStep(id: prompt.id, hostName: prompt.hostName, fingerprint: prompt.fingerprint)
    }

    public func completePairing(id: String, code: String) async throws -> Peer {
        do {
            let paired = try await link().completePairing(id: id, code: code)
            event("pair.complete", "outcome=ok peer=\(MeshLogText.short(paired.id))")
            reachable[paired.id] = true
            return Self.peer(id: paired.id, name: paired.name, platform: paired.platform, online: true)
        } catch {
            event("pair.complete", "outcome=error \(MeshLogText.describe(error))", failed: true)
            throw error
        }
    }

    public func cancelPairing(id: String) async {
        await link().cancelPairing(id: id)
    }

    public func peersFailure() async -> String? { lastPeersFailure }

    public func resumeFailure() async -> String? { lastResumeFailure }

    public func peers() async -> [Peer] {
        do {
            let found = try await link().peerList()
            let list = found.peers.map {
                Self.peer(id: $0.id, name: $0.name, platform: $0.platform, online: reachable[$0.id] ?? false)
            }
            lastPeersFailure = nil
            if let lost = found.resumeError {
                lastResumeFailure = configuration.wording.pairedLost(lost.message)
                event("mesh.resume", "outcome=lost code=\(lost.code)", failed: true)
            }
            return list
        } catch {
            lastPeersFailure = configuration.wording.peersUnreadable(MeshLogText.describe(error))
            event("mesh.peers", "outcome=error \(MeshLogText.describe(error))", failed: true)
            return []
        }
    }

    public func unpair(peer: Peer) async {
        let mesh = await link()
        guard let found = try? await mesh.peers().first(where: { $0.id == peer.id }) else { return }
        try? await mesh.unpair(found)
        reachable[peer.id] = nil
    }

    public func syncCircle(peer: Peer) async -> Bool {
        let mesh = await link()
        guard let found = try? await mesh.peers().first(where: { $0.id == peer.id }),
              let result = try? await mesh.syncCircle(with: found) else { return false }
        return result.added + result.removed > 0
    }

    public func noteNearby(_ found: [String: String]) async -> Bool {
        let mesh = await link()
        guard let paired = try? await mesh.peers() else { return false }
        var noted = false
        for computer in paired {
            guard let addresses = found[computer.endpointID] else { continue }
            do {
                try await mesh.noteAddresses(addresses, of: computer)
                noted = true
                event("nearby.found", "peer=\(MeshLogText.short(computer.id)) outcome=ok")
            } catch {
                event("nearby.found", "peer=\(MeshLogText.short(computer.id)) outcome=error \(MeshLogText.describe(error))", failed: true)
            }
        }
        return noted
    }

    /// Reports the path to a computer each time it changes. A direct path is reported as nearby when the mesh says so.
    public func pathStates(of computer: Peer) -> AsyncStream<MeshPathState> {
        let log = configuration.log
        return AsyncStream { continuation in
            let task = Task {
                let mesh = await self.link()
                guard let found = try? await mesh.peers().first(where: { $0.id == computer.id }) else {
                    continuation.finish()
                    return
                }
                var connected = false
                var last: PeerState?
                for await state in mesh.peerState(found) {
                    if state != last {
                        log("path", "peer=\(MeshLogText.short(computer.id)) from=\(last.map { "\($0)" } ?? "none") to=\(state)", false)
                        last = state
                    }
                    switch state {
                    case .direct:
                        connected = true
                        continuation.yield(await mesh.isNearby(found) ? .nearby : .direct)
                    case .relayed: connected = true; continuation.yield(.relayed)
                    case .connecting: continuation.yield(.connecting)
                    case .offline: if connected { continuation.yield(.offline) }
                    }
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    public func chats(peer: Peer) async throws -> [ChatSummary] {
        var listing: ChatList = try await call(peer, "chat.list", params: [:], timeout: 30)
        var rows = listing.chats
        var pages = 1
        while listing.more == true, pages < 5, !listing.chats.isEmpty {
            do {
                listing = try await call(peer, "chat.list", params: ["offset": rows.count], timeout: 30)
            } catch { break }
            rows += listing.chats
            pages += 1
        }
        let names = listing.claudeAccounts ?? [:]
        accountNames[peer.id] = names
        var seenRows = Set<String>()
        rows = rows.filter { seenRows.insert($0.chat).inserted }
        return rows.map { row -> ChatSummary in
            let state = "\(row.state ?? "") \(row.liveness ?? "")".lowercased()
            let harness = Harness(kind: row.kind)
            return ChatSummary(
                id: row.chat,
                peer: peer,
                title: row.name.isEmpty ? row.chat : row.name,
                harness: harness,
                lastActivity: Date(timeIntervalSince1970: Double(row.updatedMs ?? 0) / 1000),
                busy: ["busy", "working", "running", "thinking"].contains { state.contains($0) },
                account: harness == .claude ? (Self.accountName(row.account, names: names) ?? configuration.wording.defaultAccount) : nil
            )
        }
    }

    private static func accountName(_ key: String?, names: [String: String]) -> String? {
        guard let key = key?.trimmingCharacters(in: .whitespacesAndNewlines), !key.isEmpty else { return nil }
        if let name = names[key]?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty { return name }
        return key.count > 2 && !key.contains("-") ? key : nil
    }

    public func claudeAccounts(peer: Peer) async -> [String: String] { accountNames[peer.id] ?? [:] }

    public func claudeUsage(peer: Peer) async -> [ClaudeAccountUsage] {
        let answer: UsageRead? = try? await call(peer, "usage.read", params: [:], timeout: 30)
        return answer?.claudeAccounts ?? []
    }

    public func messages(peer: Peer, chat: String, limit: Int) async throws -> [ChatMessage] {
        try await page(peer: peer, chat: chat, limit: limit, sinceMs: nil).turns
    }

    public func page(peer: Peer, chat: String, limit: Int, sinceMs: UInt64?) async throws -> ChatPage {
        var params: [String: Any] = ["chat": chat, "limit": min(max(limit, 1), 50)]
        if let sinceMs { params["sinceMs"] = sinceMs }
        let read: ChatRead = try await call(peer, "chat.read", params: params, timeout: 30)
        var seen: [String: Int] = [:]
        let turns = read.turns.map { turn -> ChatMessage in
            let base = "\(chat)#\(turn.ts ?? "")#\(turn.role)"
            let count = seen[base, default: 0]
            seen[base] = count + 1
            return ChatMessage(
                id: "\(base)#\(count)",
                fromMe: turn.role == "user",
                text: turn.text,
                date: turn.ts.flatMap { ISO8601DateFormatter().date(from: $0) } ?? .now,
                tsMs: turn.tsMs
            )
        }
        return ChatPage(
            turns: turns,
            truncated: read.truncated ?? false,
            incremental: sinceMs != nil && read.sinceMs != nil,
            gap: read.gap ?? false
        )
    }

    public func send(peer: Peer, chat: String, text: String) async throws -> SendReceipt {
        let id = "ios-" + UUID().uuidString.replacingOccurrences(of: "-", with: "")
        let params: [String: Any] = [
            "chat": chat, "text": text, "clientMsgId": id,
            "notifyReply": configuration.replyNotificationsOn(),
        ]
        var attempt = 0
        while true {
            do {
                let sent: SendResult = try await call(peer, "chat.send", params: params, timeout: 90)
                return SendReceipt(rawValue: sent.state) ?? .unknown
            } catch let error as ChatError where error.retryable && error.code != "ask_timeout" && attempt < 2 {
                attempt += 1
                try await Task.sleep(for: .seconds(2))
            }
        }
    }

    /// One JSON-line call to a paired computer. The answer is decoded from its envelope, or thrown as a `ChatError`.
    public func call<T: Decodable>(
        _ peer: Peer, _ method: String, params: [String: Any], timeout: TimeInterval
    ) async throws -> T {
        var line = try JSONSerialization.data(withJSONObject: ["method": method, "params": params], options: [.withoutEscapingSlashes])
        line.append(0x0A)
        return try await exchange(peer, method: method, line: line, timeout: timeout)
    }

    private func exchange<T: Decodable>(_ peer: Peer, method: String, line: Data, timeout: TimeInterval) async throws -> T {
        let mesh = await link()
        let began = Date()
        let answer: Data
        var stage = "start"
        do {
            guard let found = try await mesh.peers().first(where: { $0.id == peer.id }) else {
                event("request", "method=\(method) peer=\(MeshLogText.short(peer.id)) code=not_paired", failed: true)
                throw ChatError(code: "not_paired", message: configuration.wording.notPaired, retryable: false)
            }
            stage = "request"
            answer = try await mesh.request(peer: found, alpn: configuration.phoneALPN, body: line, timeout: timeout)
        } catch let error as ChatError {
            throw error
        } catch {
            if stage == "request" {
                reachable[peer.id] = false
                lastOutcomeOK[peer.id] = false
            }
            event("request", "method=\(method) peer=\(MeshLogText.short(peer.id)) stage=\(stage) ms=\(Self.ms(since: began)) timeout=\(Int(timeout)) \(MeshLogText.describe(error))", failed: true)
            if stage == "start", !(error is CancellationError) {
                throw ChatError(code: "mesh_unavailable",
                                message: configuration.wording.startFailed(MeshLogText.describe(error)),
                                retryable: true)
            }
            throw error
        }
        reachable[peer.id] = true
        if lastOutcomeOK[peer.id] != true {
            event("request", "method=\(method) peer=\(MeshLogText.short(peer.id)) ms=\(Self.ms(since: began)) outcome=answered bytes=\(answer.count)")
        }
        lastOutcomeOK[peer.id] = true
        let envelope: Envelope<T>
        do { envelope = try JSONDecoder().decode(Envelope<T>.self, from: answer) } catch {
            event("request", "method=\(method) peer=\(MeshLogText.short(peer.id)) code=undecodable_answer bytes=\(answer.count)", failed: true)
            throw ChatError(code: "undecodable_answer",
                            message: configuration.wording.undecodableAnswer(peer.name),
                            retryable: false)
        }
        if envelope.ok, let result = envelope.result { return result }
        event("request", "method=\(method) peer=\(MeshLogText.short(peer.id)) refused code=\(MeshLogText.code(envelope.code ?? "failed"))", failed: true)
        throw ChatError(
            code: envelope.code ?? "failed",
            message: envelope.message ?? configuration.wording.computerRefused,
            retryable: envelope.retryable ?? false
        )
    }

    private static func ms(since start: Date) -> Int { Int(Date().timeIntervalSince(start) * 1000) }

    public func adminChallenge(peer: Peer, request: AdminRequest) async throws -> AdminChallenge {
        let got: AdminChallengeReply = try await call(peer, "admin.challenge", params: ["id": request.id], timeout: 20)
        return AdminChallenge(
            nonce: got.nonce, expiresMs: got.expiresMs,
            computerDevice: got.computerDevice ?? peer.id, phoneDevice: got.phoneDevice ?? ""
        )
    }

    public func adminOfferKey(peer: Peer, publicKey: Data) async throws {
        let hex = publicKey.map { String(format: "%02x", $0) }.joined()
        let _: ApproveResult = try await call(peer, "admin.offerKey", params: ["publicKey": hex], timeout: 20)
    }

    public func adminApprove(peer: Peer, request: AdminRequest, password: Data?, signature: AdminSignature?) async throws {
        var head: [String: Any] = ["id": request.id, "commandHash": request.commandHash]
        if let signature {
            head["sig"] = signature.sig
            head["nonce"] = signature.nonce
            head["keyId"] = signature.keyID
        }
        var prefix = try JSONSerialization.data(
            withJSONObject: ["method": "admin.approve", "params": head], options: [.withoutEscapingSlashes]
        )
        precondition(prefix.suffix(2) == Data("}}".utf8))
        prefix.removeLast(2)
        var line = prefix
        if var typed = password {
            line.append(Data(#","password":""#.utf8))
            var escaped = Self.jsonEscaped(typed)
            line.append(escaped)
            escaped.wipe()
            typed.wipe()
            line.append(Data("\"".utf8))
        }
        line.append(Data("}}\n".utf8))
        defer { line.wipe() }
        let _: ApproveResult = try await exchange(peer, method: "admin.approve", line: line, timeout: 30)
    }

    public func renewActivityLease(peer: Peer) async {
        let _: LeaseRenewal? = try? await call(peer, "activity.lease", params: [:], timeout: 8)
    }

    public func adminDecline(peer: Peer, request: AdminRequest) async throws {
        let _: ApproveResult = try await call(peer, "admin.deny", params: ["id": request.id], timeout: 20)
    }

    public func adminProgress(peer: Peer, id: String) async throws -> AdminProgress {
        let status: AdminStatus = try await call(peer, "admin.status", params: ["id": id], timeout: 20)
        switch status.state {
        case "pending": return .pending(triesLeft: status.triesLeft ?? 0, lastError: status.lastError)
        case "running": return .running
        case "finished": return .finished(exitCode: status.exitCode, timedOut: status.timedOut ?? false)
        case "failed": return .failed(code: status.code ?? "failed", message: status.message ?? configuration.wording.commandDidNotRun)
        case "declined": return .declined
        default: return .expired
        }
    }

    private static func jsonEscaped(_ bytes: Data) -> Data {
        var out = Data()
        out.reserveCapacity(bytes.count + 8)
        for byte in bytes {
            switch byte {
            case 0x22: out.append(contentsOf: [0x5C, 0x22])
            case 0x5C: out.append(contentsOf: [0x5C, 0x5C])
            case 0x00..<0x20: out.append(contentsOf: Array(String(format: "\\u%04x", Int(byte)).utf8))
            default: out.append(byte)
            }
        }
        return out
    }

    private static func peer(id: String, name: String, platform: String, online: Bool) -> Peer {
        Peer(id: id, name: name, platform: Platform(wire: platform), online: online)
    }
}

private struct Envelope<T: Decodable>: Decodable {
    let ok: Bool
    let result: T?
    let code: String?
    let message: String?
    let retryable: Bool?
}

private struct ChatList: Decodable {
    struct Row: Decodable {
        let chat: String
        let name: String
        let kind: String
        let state: String?
        let liveness: String?
        let updatedMs: UInt64?
        let account: String?
    }
    let chats: [Row]
    let more: Bool?
    let claudeAccounts: [String: String]?
}

private struct UsageRead: Decodable {
    let claudeAccounts: [ClaudeAccountUsage]
}

private struct ChatRead: Decodable {
    struct Turn: Decodable {
        let role: String
        let ts: String?
        let tsMs: UInt64?
        let text: String
    }
    let turns: [Turn]
    let truncated: Bool?
    let sinceMs: UInt64?
    let gap: Bool?
}

private struct SendResult: Decodable { let state: String }

private struct ApproveResult: Decodable { let state: String? }

private struct LeaseRenewal: Decodable { let recorded: Bool? }

private struct AdminChallengeReply: Decodable {
    let nonce: String
    let expiresMs: UInt64
    let computerDevice: String?
    let phoneDevice: String?
}

private struct AdminStatus: Decodable {
    let state: String
    let exitCode: Int?
    let timedOut: Bool?
    let triesLeft: Int?
    let lastError: String?
    let code: String?
    let message: String?
}

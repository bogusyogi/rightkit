import CoreGraphics
import Foundation
import Observation

/// The words the browser models show.
public struct BrowserWording: Sendable {
    public let notEnrolled: String
    public let approveReason: @Sendable (_ sites: String, _ chat: String) -> String
    public let notApproved: @Sendable (_ computer: String) -> String
    public let couldNotReach: @Sendable (_ computer: String) -> String
    public let doneNotReached: @Sendable (_ computer: String) -> String
    public let lostContact: @Sendable (_ computer: String) -> String

    public init(
        notEnrolled: String,
        approveReason: @escaping @Sendable (String, String) -> String,
        notApproved: @escaping @Sendable (String) -> String,
        couldNotReach: @escaping @Sendable (String) -> String,
        doneNotReached: @escaping @Sendable (String) -> String,
        lostContact: @escaping @Sendable (String) -> String
    ) {
        self.notEnrolled = notEnrolled
        self.approveReason = approveReason
        self.notApproved = notApproved
        self.couldNotReach = couldNotReach
        self.doneNotReached = doneNotReached
        self.lostContact = lostContact
    }
}

/// The owner's answer to the browser requests of one computer.
@MainActor @Observable
public final class BrowserLogins {
    public private(set) var working: String?
    public private(set) var notice: String?

    private let client: any BrowserMeshClient
    private let signer: any ApprovalSigning
    private let messageDomain: String
    private let wording: BrowserWording

    public init(client: any BrowserMeshClient, signer: any ApprovalSigning, messageDomain: String, wording: BrowserWording) {
        self.client = client
        self.signer = signer
        self.messageDomain = messageDomain
        self.wording = wording
    }

    /// The bytes the owner signs to let an agent use the browser.
    public static func message(domain: String, requestID: String, sites: [String], chat: String, nonce: String) -> Data {
        Data("\(domain)\n\(requestID)\n\(sites.joined(separator: ","))\n\(chat)\n\(nonce)".utf8)
    }

    public func approve(
        _ request: BrowserRequest, on computer: Peer, computerName: String, chatName: String,
        refresh: @MainActor () async -> Void
    ) async {
        notice = nil
        guard signer.isEnrolled else {
            notice = wording.notEnrolled
            return
        }
        working = request.id
        defer { working = nil }
        do {
            let nonce = try await client.browserChallenge(peer: computer, id: request.id)
            let message = Self.message(
                domain: messageDomain, requestID: request.id, sites: request.sites, chat: request.chat, nonce: nonce
            )
            let der = try await signer.sign(message, reason: wording.approveReason(request.siteList, chatName))
            let keyID = signer.keyID(of: try signer.publicKeyData())
            _ = try await client.browserApprove(
                peer: computer, id: request.id, nonce: nonce, keyID: keyID,
                sig: der.map { String(format: "%02x", $0) }.joined()
            )
        } catch {
            if let words = signer.failureMessage(for: error) {
                notice = words
            } else if let error = error as? ChatError {
                notice = error.message
            } else {
                notice = wording.notApproved(computerName)
            }
        }
        await refresh()
    }

    public func deny(
        _ request: BrowserRequest, on computer: Peer, computerName: String, refresh: @MainActor () async -> Void
    ) async {
        notice = nil
        working = request.id
        defer { working = nil }
        do {
            try await client.browserDeny(peer: computer, id: request.id)
        } catch let error as ChatError {
            notice = error.message
        } catch {
            notice = wording.couldNotReach(computerName)
        }
        await refresh()
    }
}

/// Where a picture of `frame` pixels sits when fitted into a view.
public struct BrowserFrameFit: Sendable {
    public let scale: CGFloat
    public let origin: CGPoint
    public let frame: CGSize

    public init(frame: CGSize, in box: CGSize) {
        let scale = max(min(box.width / frame.width, box.height / frame.height), 0.0001)
        let shown = CGSize(width: frame.width * scale, height: frame.height * scale)
        self.scale = scale
        self.origin = CGPoint(x: (box.width - shown.width) / 2, y: (box.height - shown.height) / 2)
        self.frame = frame
    }

    public func pixel(for location: CGPoint) -> (x: Int, y: Int)? {
        let x = (location.x - origin.x) / scale
        let y = (location.y - origin.y) / scale
        guard x >= 0, y >= 0, x < frame.width, y < frame.height else { return nil }
        return (Int(x), Int(y))
    }
}

/// A live view of one browser session: the frames it polls and the input it sends, in order.
/// `Picture` is the host's decoded image type.
@MainActor @Observable
public final class BrowserLive<Picture> {
    public private(set) var image: Picture?
    public private(set) var pixels = CGSize(width: 1, height: 1)
    public private(set) var title = ""
    public private(set) var address = ""
    public private(set) var problem: String?
    /// What the owner is typing. It is dropped once sent and whenever the view goes away.
    public var text = ""

    private var seq = -1
    private var chain: Task<Void, Never>?

    private let client: any BrowserMeshClient
    private let computer: Peer
    private let computerName: String
    private let session: String
    private let wording: BrowserWording
    private let decode: (Data) -> Picture?

    public init(
        client: any BrowserMeshClient, computer: Peer, computerName: String, session: String, wording: BrowserWording,
        decode: @escaping (Data) -> Picture?
    ) {
        self.client = client
        self.computer = computer
        self.computerName = computerName
        self.session = session
        self.wording = wording
        self.decode = decode
    }

    /// Drops typed text when the app or the view goes away.
    public func sceneChanged(active: Bool) {
        if !active { text = "" }
    }

    /// A finished drag over the picture: a short one is a click, a longer one scrolls.
    public func drag(from start: CGPoint, translation: CGSize, in box: CGSize) {
        let fit = BrowserFrameFit(frame: pixels, in: box)
        if hypot(translation.width, translation.height) < 12 {
            guard let point = fit.pixel(for: start) else { return }
            push([.click(x: point.x, y: point.y)])
        } else {
            push([.scroll(dy: Int((-translation.height / fit.scale).rounded()))])
        }
    }

    public func send(then key: String) {
        var events: [BrowserInputEvent] = []
        if !text.isEmpty { events.append(.text(text)) }
        text = ""
        events.append(.key(key))
        push(events)
    }

    public func push(_ events: [BrowserInputEvent]) {
        let before = chain
        let client = client, computer = computer, id = session
        chain = Task {
            await before?.value
            do {
                try await client.browserInput(peer: computer, session: id, events: events)
            } catch let error as ChatError {
                problem = error.message
            } catch {
                problem = wording.couldNotReach(computerName)
            }
        }
    }

    /// Ends the session. True once the computer has taken it, after `refreshed` has run.
    public func finish(refreshed: @MainActor () async -> Void) async -> Bool {
        text = ""
        await chain?.value
        do {
            try await client.browserDone(peer: computer, session: session)
        } catch let error as ChatError {
            problem = error.message
            return false
        } catch {
            problem = wording.doneNotReached(computerName)
            return false
        }
        await refreshed()
        return true
    }

    /// Reads frames until the task is cancelled or the computer refuses for good.
    public func poll(refreshed: @MainActor () async -> Void) async {
        var misses = 0
        while !Task.isCancelled {
            do {
                let frame = try await client.browserFrame(peer: computer, session: session, afterSeq: seq)
                misses = 0
                if frame.seq != seq || image == nil, let decoded = decode(frame.jpeg) {
                    image = decoded
                    pixels = CGSize(width: frame.width, height: frame.height)
                    seq = frame.seq
                    if !frame.title.isEmpty { title = frame.title }
                    address = frame.url
                    problem = nil
                }
            } catch let error as ChatError where !error.retryable {
                problem = error.message
                await refreshed()
                return
            } catch {
                misses += 1
                if misses >= 3 { problem = wording.lostContact(computerName) }
            }
            try? await Task.sleep(for: .milliseconds(250))
        }
    }
}

#if os(macOS)
import Darwin.membership
import Foundation

@objc protocol RightKitTrashServiceProtocol {
    func moveToTrash(paths: [String], forUser uid: UInt32, reply: @escaping ([[String: String]]) -> Void)
}

/// What a ``RightKitTrashService`` did with a batch or one of its paths, for the host's log.
public enum RightKitTrashServiceEvent: Sendable {
    case moved(path: String, target: String)
    /// `entries` of the moved item could not be given to the user.
    case ownershipIncomplete(target: String, entries: Int)
    case moveFailed(path: String, code: Int, reason: String)
    case batchRefused(uid: UInt32, items: Int)
    case itemRefused(path: String, reason: String)
}

public struct RightKitTrashServiceWords: Sendable {
    public let notYourTrash: String
    public let noFreeName: String
    public let ownershipIncomplete: @Sendable (_ target: String, _ entries: Int) -> String

    public init(
        notYourTrash: String, noFreeName: String,
        ownershipIncomplete: @escaping @Sendable (_ target: String, _ entries: Int) -> String
    ) {
        self.notYourTrash = notYourTrash
        self.noFreeName = noFreeName
        self.ownershipIncomplete = ownershipIncomplete
    }
}

/// The root helper's side: moves paths to the calling user's own Trash, one result per path, for clients
/// that satisfy a code signing requirement and run as a member of the `admin` group. Every path must pass
/// ``RightKitTrashPolicy``. Exits when no connection was open for a while.
public enum RightKitTrashService {
    /// The requirement for a client signed by team `teamID` with identifier `identifier`, under any of
    /// the team's certificates.
    public static func clientRequirement(teamID: String, identifier: String) -> String {
        "anchor apple generic and certificate leaf[subject.OU] = \"\(teamID)\" and identifier \"\(identifier)\""
    }

    /// Never returns. `refusal` adds the host's reasons why a path may not be moved, or nil; it cannot
    /// allow what `policy` refuses.
    public static func run(
        machService: String, clientRequirement: String, idleExit: TimeInterval = 15,
        words: RightKitTrashServiceWords, refusal: @escaping @Sendable (String) -> String?,
        policy: RightKitTrashPolicy = RightKitTrashPolicy(),
        event: @escaping @Sendable (RightKitTrashServiceEvent) -> Void
    ) -> Never {
        let delegate = Delegate(idleExit: idleExit) {
            Batch(callerUID: $0, words: words, refusal: refusal, event: event, policy: policy)
        }
        let listener = NSXPCListener(machServiceName: machService)
        listener.setConnectionCodeSigningRequirement(clientRequirement)
        listener.delegate = delegate
        listener.resume()
        RunLoop.main.run()
        withExtendedLifetime((delegate, listener)) {}
        exit(0)
    }

    static func result(_ path: String, _ status: String, _ detail: String = "") -> [String: String] {
        ["path": path, "status": status, "detail": detail]
    }

    /// Whether `uid` is in the `admin` group, asked of the system's membership service.
    static func isAdministrator(_ uid: uid_t) -> Bool {
        var user = [UInt8](repeating: 0, count: 16)
        var admins = [UInt8](repeating: 0, count: 16)
        var member: Int32 = 0
        guard mbr_uid_to_uuid(uid, &user) == 0, mbr_gid_to_uuid(80, &admins) == 0,
              mbr_check_membership(&user, &admins, &member) == 0 else { return false }
        return member == 1
    }

    final class Batch: NSObject, RightKitTrashServiceProtocol {
        private let callerUID: uid_t
        private let words: RightKitTrashServiceWords
        private let refusal: @Sendable (String) -> String?
        private let event: @Sendable (RightKitTrashServiceEvent) -> Void
        private let policy: RightKitTrashPolicy
        private let administrator: @Sendable (uid_t) -> Bool
        private let trashDirectory: @Sendable (uid_t) -> (path: String, gid: gid_t)?

        init(
            callerUID: uid_t, words: RightKitTrashServiceWords, refusal: @escaping @Sendable (String) -> String?,
            event: @escaping @Sendable (RightKitTrashServiceEvent) -> Void,
            policy: RightKitTrashPolicy = RightKitTrashPolicy(),
            administrator: @escaping @Sendable (uid_t) -> Bool = { RightKitTrashService.isAdministrator($0) },
            trashDirectory: @escaping @Sendable (uid_t) -> (path: String, gid: gid_t)? = {
                RightKitTrashMover.trashDirectory(forUser: $0)
            }
        ) {
            self.callerUID = callerUID
            self.words = words
            self.refusal = refusal
            self.event = event
            self.policy = policy
            self.administrator = administrator
            self.trashDirectory = trashDirectory
        }

        func moveToTrash(paths: [String], forUser uid: UInt32, reply: @escaping ([[String: String]]) -> Void) {
            guard uid == callerUID, administrator(callerUID), let trash = trashDirectory(uid) else {
                event(.batchRefused(uid: uid, items: paths.count))
                reply(paths.map { result($0, "refused", words.notYourTrash) })
                return
            }
            reply(paths.map { path in
                if let why = refusal(path) ?? policy.refusal(for: path).map({ "policy: \($0)" }) {
                    event(.itemRefused(path: path, reason: why))
                    return result(path, "refused", why)
                }
                return move(path, toTrash: trash.path, uid: uid, gid: trash.gid)
            })
        }

        private func move(_ path: String, toTrash trash: String, uid: uid_t, gid: gid_t) -> [String: String] {
            switch RightKitTrashMover.move(path, toTrash: trash, uid: uid, gid: gid) {
            case .moved(let target, let failed):
                event(.moved(path: path, target: target))
                guard failed > 0 else { return result(path, "moved", target) }
                event(.ownershipIncomplete(target: target, entries: failed))
                return result(path, "moved", words.ownershipIncomplete(target, failed))
            case .failed(let code, let reason):
                event(.moveFailed(path: path, code: code, reason: reason))
                return result(path, "refused", reason)
            case .noFreeName:
                return result(path, "refused", words.noFreeName)
            }
        }
    }

    private final class Delegate: NSObject, NSXPCListenerDelegate, @unchecked Sendable {
        private let idleExit: TimeInterval
        private let batch: (uid_t) -> Batch
        private let lock = NSLock()
        private var open = 0
        private var pendingExit: DispatchWorkItem?

        init(idleExit: TimeInterval, batch: @escaping (uid_t) -> Batch) {
            self.idleExit = idleExit
            self.batch = batch
        }

        func listener(_ listener: NSXPCListener, shouldAcceptNewConnection connection: NSXPCConnection) -> Bool {
            connection.exportedInterface = NSXPCInterface(with: RightKitTrashServiceProtocol.self)
            connection.exportedObject = batch(connection.effectiveUserIdentifier)
            lock.withLock {
                pendingExit?.cancel()
                open += 1
            }
            connection.invalidationHandler = { [weak self] in
                DispatchQueue.main.async { self?.closed() }
            }
            connection.resume()
            return true
        }

        private func closed() {
            lock.withLock {
                open -= 1
                guard open <= 0 else { return }
                let work = DispatchWorkItem { exit(0) }
                pendingExit = work
                DispatchQueue.main.asyncAfter(deadline: .now() + idleExit, execute: work)
            }
        }
    }
}

/// The app's side of ``RightKitTrashService``.
public enum RightKitTrashClient {
    /// The paths the helper moved to this user's Trash; none when the helper does not satisfy
    /// `helperRequirement` or does not answer within `timeout`.
    public static func move(
        _ paths: [String], machService: String, helperRequirement: String, timeout: TimeInterval = 60
    ) async -> [String] {
        let rows: [[String: String]] = await withCheckedContinuation { continuation in
            let connection = NSXPCConnection(machServiceName: machService, options: .privileged)
            let call = Call(continuation, connection)
            connection.remoteObjectInterface = NSXPCInterface(with: RightKitTrashServiceProtocol.self)
            connection.setCodeSigningRequirement(helperRequirement)
            connection.resume()
            let proxy = connection.remoteObjectProxyWithErrorHandler { _ in call.finish([]) }
                as? RightKitTrashServiceProtocol
            guard let proxy else { call.finish([]); return }
            proxy.moveToTrash(paths: paths, forUser: UInt32(getuid())) { rows in call.finish(rows) }
            DispatchQueue.global().asyncAfter(deadline: .now() + timeout) { call.finish([]) }
        }
        return rows.filter { $0["status"] == "moved" }.compactMap { $0["path"] }
    }

    private final class Call: @unchecked Sendable {
        private let lock = NSLock()
        private var continuation: CheckedContinuation<[[String: String]], Never>?
        private var connection: NSXPCConnection?

        init(_ continuation: CheckedContinuation<[[String: String]], Never>, _ connection: NSXPCConnection) {
            self.continuation = continuation
            self.connection = connection
        }

        func finish(_ rows: [[String: String]]) {
            lock.lock()
            let pending = continuation
            continuation = nil
            let link = connection
            connection = nil
            lock.unlock()
            link?.invalidate()
            pending?.resume(returning: rows)
        }
    }
}
#endif

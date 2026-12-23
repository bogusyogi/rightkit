import Foundation

/// A credential owned by another app, read without prompting until the user asks, cached until its
/// item changes, and remembered as refused when the user says no.
public final class RightKitPromptedCredential<Credential>: @unchecked Sendable {
    private let cache: RightKitCredentialCache<Credential>
    private let reader: (_ interactive: Bool) throws -> Credential
    private let modifiedAt: () -> Date?
    private let prompt: RightKitPromptPermission
    private let refusal: RightKitKeychainRefusal
    private let isAccessDenied: (Error) -> Bool
    private let accessDenied: Error
    private let waiting = NSLock()
    private var promptPending = false

    public init(
        refusalKey: String, refusals: UserDefaults?, now: @escaping () -> Date = Date.init,
        accessDenied: Error, isAccessDenied: @escaping @Sendable (Error) -> Bool,
        isExpired: @escaping @Sendable (Credential) -> Bool,
        modifiedAt: @escaping () -> Date?,
        reader: @escaping (_ interactive: Bool) throws -> Credential
    ) {
        self.cache = RightKitCredentialCache<Credential>(isPermanentFailure: isAccessDenied, isExpired: isExpired)
        self.prompt = RightKitPromptPermission(now: now)
        self.refusal = RightKitKeychainRefusal(key: refusalKey, defaults: refusals)
        self.accessDenied = accessDenied
        self.isAccessDenied = isAccessDenied
        self.modifiedAt = modifiedAt
        self.reader = reader
    }

    public var isRefused: Bool { refusal.isRefused && !prompt.isOwed }

    public var isAskingAgain: Bool { prompt.isOwed }

    public var isWaitingForPrompt: Bool {
        waiting.lock(); defer { waiting.unlock() }
        return promptPending
    }

    public var held: Credential? { cache.held }

    private func setPromptPending(_ pending: Bool) {
        waiting.lock(); promptPending = pending; waiting.unlock()
    }

    public func load() throws -> Credential {
        if isRefused { throw accessDenied }
        return try cache.value(
            itemModifiedAt: { modifiedAt() },
            reload: { [self] in
                let interactive = prompt.take()
                if interactive { setPromptPending(true) }
                defer { if interactive { setPromptPending(false) } }
                do {
                    let credential = try reader(interactive)
                    if interactive { refusal.set(false) }
                    return credential
                } catch {
                    if interactive, isAccessDenied(error) { refusal.set(true) }
                    throw error
                }
            }
        )
    }

    public func forgetCached() { cache.forget() }

    public func askAgain() {
        prompt.grant()
        cache.forget()
    }
}

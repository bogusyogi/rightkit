import Combine
import Foundation
import RightKitLicense

/// The sentences ``AccountScreenModel`` publishes. Defaults are neutral; a host passes its own wording.
public struct AccountScreenCopy: Sendable {
    public var finishingAppleSignIn = "Finishing Apple sign-in…"
    public var appleSignInFailed: @Sendable (String) -> String = { "Sign in with Apple failed: \($0)" }
    public var appleCredentialUnusable = "Sign in with Apple did not return a usable credential."
    public var appleSignInNotFinished: @Sendable (String) -> String = { "Couldn't finish Sign in with Apple: \($0)" }
    public var signedInWithApple = "Signed in with Apple."
    public var linkSent = "Link sent."
    public var linkNotSent: @Sendable (String) -> String = { "Couldn't send the link: \($0)" }
    public var signedIn = "Signed in."
    public var signInNotCompleted: @Sendable (String) -> String = { "Couldn't complete sign-in: \($0)" }
    public var signedOut = "Signed out."
    public var accountDeleted = "Account deleted."
    public var accountNotDeleted: @Sendable (String) -> String = { "Couldn't delete your account: \($0)" }

    public init() {}
}

/// State and sequencing for a passwordless account screen over ``AccountSessionStore``: one operation at a
/// time, inputs trimmed, and a message for every outcome.
@MainActor
public final class AccountScreenModel: ObservableObject {
    @Published public var status: AccountSessionStatus?
    @Published public var statusLoadFailed = false
    @Published public var email = ""
    @Published public var linkSent = false
    @Published public var token = ""
    @Published public private(set) var busy = false
    @Published public private(set) var message = ""
    @Published public var deleteConfirming = false
    @Published public private(set) var linkCode: WindowsLinkCode?
    @Published public private(set) var linkCodeBusy = false

    private let session: AccountSessionStore
    private let copy: AccountScreenCopy

    public init(session: AccountSessionStore, copy: AccountScreenCopy = AccountScreenCopy()) {
        self.session = session
        self.copy = copy
    }

    public var canSendLink: Bool { !busy && !email.trimmingCharacters(in: .whitespaces).isEmpty }
    public var canCompleteSignIn: Bool { !busy && !token.trimmingCharacters(in: .whitespaces).isEmpty }

    /// Shows the local status at once, then renews an active session.
    public func refresh() async {
        status = await session.status()
        statusLoadFailed = false
        if status?.signedIn == true {
            status = await session.renew()
        }
    }

    public func sendMagicLink() async {
        let trimmed = email.trimmingCharacters(in: .whitespaces)
        guard !trimmed.isEmpty, !busy else { return }
        busy = true
        message = ""
        defer { busy = false }
        do {
            try await session.requestMagicLink(email: trimmed)
            linkSent = true
            message = copy.linkSent
        } catch {
            message = copy.linkNotSent(error.localizedDescription)
        }
    }

    public func completeSignIn() async {
        let trimmed = token.trimmingCharacters(in: .whitespaces)
        guard !trimmed.isEmpty, !busy else { return }
        busy = true
        message = ""
        defer { busy = false }
        do {
            status = try await session.completeMagicLink(token: trimmed)
            token = ""
            linkSent = false
            email = ""
            message = copy.signedIn
        } catch {
            message = copy.signInNotCompleted(error.localizedDescription)
        }
    }

    /// - Parameter identityToken: reads the token from the authorization result; nil means unusable.
    public func signInWithApple<Authorization>(
        _ result: Result<Authorization, any Error>,
        identityToken: (Authorization) -> String?
    ) async {
        guard !busy else { return }
        busy = true
        message = copy.finishingAppleSignIn
        defer { busy = false }
        switch result {
        case .failure(let error):
            message = copy.appleSignInFailed(error.localizedDescription)
        case .success(let authorization):
            guard let token = identityToken(authorization) else {
                message = copy.appleCredentialUnusable
                return
            }
            do {
                status = try await session.signInWithApple(identityToken: token)
                statusLoadFailed = false
                message = copy.signedInWithApple
            } catch {
                message = copy.appleSignInNotFinished(error.localizedDescription)
            }
        }
    }

    public func signOut() async {
        guard !busy else { return }
        busy = true
        message = ""
        defer { busy = false }
        await session.signOut()
        await refresh()
        message = copy.signedOut
    }

    public func deleteAccount() async {
        guard !busy else { return }
        busy = true
        message = ""
        defer { busy = false }
        do {
            try await session.deleteAccount()
            deleteConfirming = false
            status = .signedOut
            message = copy.accountDeleted
        } catch {
            message = copy.accountNotDeleted(error.localizedDescription)
        }
    }

    /// Runs `request` unless one is already running; its result replaces the shown code.
    public func requestLinkCode(_ request: @MainActor () async -> WindowsLinkCode?) async {
        guard !linkCodeBusy else { return }
        linkCodeBusy = true
        defer { linkCodeBusy = false }
        linkCode = await request()
    }
}

/// The sentences ``AccountDevicesModel`` and ``AccountDeviceRowModel`` publish on failure.
public struct AccountDevicesCopy: Sendable {
    public var loadFailed: @Sendable (String) -> String = { "Couldn't load devices: \($0)" }
    public var renameFailed: @Sendable (String) -> String = { "Couldn't rename: \($0)" }
    public var removeFailed: @Sendable (String) -> String = { "Couldn't remove: \($0)" }

    public init() {}
}

/// The signed-in account's device list.
@MainActor
public final class AccountDevicesModel: ObservableObject {
    @Published public private(set) var signedIn: Bool?
    @Published public private(set) var devices: [AccountDeviceRow]?
    @Published public private(set) var loadError: String?

    private let session: AccountSessionStore
    private let copy: AccountDevicesCopy

    public init(session: AccountSessionStore, copy: AccountDevicesCopy = AccountDevicesCopy()) {
        self.session = session
        self.copy = copy
    }

    public func refresh() async {
        do {
            let status = await session.status()
            signedIn = status.signedIn
            guard status.signedIn else {
                devices = nil
                return
            }
            devices = try await session.devices()
            loadError = nil
        } catch {
            if signedIn == true {
                loadError = copy.loadFailed(error.localizedDescription)
            }
        }
    }
}

/// Rename and remove for one device row.
@MainActor
public final class AccountDeviceRowModel: ObservableObject {
    @Published public private(set) var renaming = false
    @Published public var label = ""
    @Published public var removeConfirming = false
    @Published public private(set) var busy = false
    @Published public private(set) var error: String?

    private let session: AccountSessionStore
    private let copy: AccountDevicesCopy

    public init(session: AccountSessionStore, copy: AccountDevicesCopy = AccountDevicesCopy()) {
        self.session = session
        self.copy = copy
    }

    public var canSave: Bool { !busy && !label.trimmingCharacters(in: .whitespaces).isEmpty }

    public func beginRename(currentLabel: String?) {
        renaming = true
        label = currentLabel ?? ""
    }

    public func cancelRename(currentLabel: String?) {
        renaming = false
        label = currentLabel ?? ""
    }

    public func rename(id: String, onChanged: () -> Void) async {
        let trimmed = label.trimmingCharacters(in: .whitespaces)
        guard !trimmed.isEmpty, !busy else { return }
        busy = true
        error = nil
        defer { busy = false }
        do {
            try await session.renameDevice(id: id, label: trimmed)
            renaming = false
            onChanged()
        } catch {
            self.error = copy.renameFailed(error.localizedDescription)
        }
    }

    public func remove(id: String, onChanged: () -> Void) async {
        guard !busy else { return }
        busy = true
        error = nil
        defer { busy = false }
        do {
            try await session.removeDevice(id: id)
            removeConfirming = false
            onChanged()
        } catch {
            self.error = copy.removeFailed(error.localizedDescription)
            removeConfirming = false
        }
    }
}

/// The server's device state string.
public enum AccountDeviceState: Equatable, Sendable {
    case active
    case renewing
    case offlineGrace
    case removed
    case revoked
    /// Anything else, as sent; empty when the server sent nothing.
    case other(String)

    public init(_ raw: String) {
        switch raw {
        case "active": self = .active
        case "renewing": self = .renewing
        case "offline_grace": self = .offlineGrace
        case "removed": self = .removed
        case "revoked": self = .revoked
        default: self = .other(raw)
        }
    }
}

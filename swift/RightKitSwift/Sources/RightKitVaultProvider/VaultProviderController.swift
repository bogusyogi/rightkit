#if canImport(AuthenticationServices) && !os(watchOS)
import AuthenticationServices
import Foundation
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

// The principal class of a credential provider extension for a vault of passwords and passkeys, on iOS and macOS. It maps
// the system's requests onto a `CredentialBackend` and maps what the backend answers, or refuses, back onto the system.
// The host supplies the backend, the words it shows and the views; the rules below are fixed here.
//
//  * Every fill needs a fresh verification of the person, which needs UI: the "without user interaction" entry point always
//    answers `userInteractionRequired`, and the interactive one does the work.
//  * The backend is always wrapped in `VerifiedBackend`, which checks fills and assertions (see it for registrations).
//  * One request at a time. A second one is refused, not queued.
//  * A stale identity (the vault no longer holds the record) is removed from the identity store and the request is
//    cancelled with `credentialIdentityNotFound`.

/// What the host hands the controller: the backend, and the sync coordinator used to forget a stale identity.
public struct ProviderEnvironment: Sendable {
    public let backend: CredentialBackend
    public let identitySync: IdentitySyncCoordinator?

    public init(backend: CredentialBackend, identitySync: IdentitySyncCoordinator?) {
        self.backend = backend
        self.identitySync = identitySync
    }
}

/// The phase of work the extension is showing. The host supplies the words.
public enum VaultProviderPhase: Sendable, Equatable {
    case verifying
    case creatingPasskey
}

@available(iOS 17.0, macOS 14.0, *)
open class VaultProviderController: ASCredentialProviderViewController {
    /// Builds the backend for this device and platform. nil means "not configured": every request is cancelled.
    open func makeEnvironment() -> ProviderEnvironment? { nil }

    /// Shows the phase of work. The default shows nothing.
    open func showPhase(_ phase: VaultProviderPhase) {}

    /// Lets the person choose one login. The default cancels the request.
    open func presentCandidates(_ candidates: [PasswordIdentityRecord],
                                onSelect: @escaping (PasswordIdentityRecord) -> Void,
                                onCancel: @escaping () -> Void) {
        onCancel()
    }

    /// Explains that the request needs the host app. The default cancels the request with `userInteractionRequired`.
    open func presentNeedsApp(_ reason: NeedsAppReason) {
        cancel(.userInteractionRequired)
    }

    private var environment: ProviderEnvironment?
    private var busy = false

    // MARK: Views

    private var hosted: [AnyObject] = []

    /// Shows `content` as the controller's one child view, replacing what an earlier call showed. `macOSContentSize` sets
    /// `preferredContentSize` on macOS, where the system sizes the extension's window by it; iOS ignores it.
    public final func embed<Content: View>(_ content: Content, macOSContentSize: CGSize? = nil) {
        for old in hosted {
            #if canImport(UIKit)
            if let controller = old as? UIViewController {
                controller.willMove(toParent: nil)
                controller.view.removeFromSuperview()
                controller.removeFromParent()
            }
            #elseif canImport(AppKit)
            if let controller = old as? NSViewController {
                controller.view.removeFromSuperview()
                controller.removeFromParent()
            }
            #endif
        }
        hosted.removeAll()
        #if canImport(UIKit)
        let host = UIHostingController(rootView: content)
        addChild(host)
        host.view.frame = view.bounds
        host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(host.view)
        host.didMove(toParent: self)
        hosted.append(host)
        #elseif canImport(AppKit)
        if let macOSContentSize { preferredContentSize = macOSContentSize }
        let host = NSHostingController(rootView: content)
        addChild(host)
        host.view.frame = view.bounds
        host.view.autoresizingMask = [.width, .height]
        view.addSubview(host.view)
        hosted.append(host)
        #endif
    }

    // MARK: Requests

    open override func provideCredentialWithoutUserInteraction(for credentialRequest: any ASCredentialRequest) {
        cancel(.userInteractionRequired)
    }

    open override func prepareInterfaceToProvideCredential(for credentialRequest: any ASCredentialRequest) {
        showPhase(.verifying)
        if let request = credentialRequest as? ASPasskeyCredentialRequest,
           let identity = request.credentialIdentity as? ASPasskeyCredentialIdentity {
            assertPasskey(request: request, identity: identity)
        } else if let identity = credentialRequest.credentialIdentity as? ASPasswordCredentialIdentity {
            fill(identity: identity)
        } else {
            cancel(.failed)
        }
    }

    open override func prepareCredentialList(for serviceIdentifiers: [ASCredentialServiceIdentifier]) {
        showPhase(.verifying)
        let urls = serviceIdentifiers.map { Self.serviceURL(of: $0) }
        run(stale: nil) { backend in
            let candidates = try await backend.passwordCandidates(forServiceURLs: urls)
            guard !candidates.isEmpty else { throw ProviderError.recordNotFound }
            self.offerCandidates(candidates, serviceURLs: urls)
        }
    }

    open override func prepareInterface(forPasskeyRegistration registrationRequest: any ASCredentialRequest) {
        showPhase(.creatingPasskey)
        guard let request = registrationRequest as? ASPasskeyCredentialRequest,
              let identity = request.credentialIdentity as? ASPasskeyCredentialIdentity else {
            cancel(.failed)
            return
        }
        let asked = PasskeyRegistrationRequest(
            rpID: identity.relyingPartyIdentifier,
            clientDataHash: request.clientDataHash,
            userName: identity.userName,
            userHandle: identity.userHandle,
            // `ASCOSEAlgorithmIdentifier` is a typed enum over an integer; `rawValue` is the COSE number (ES256 is -7).
            supportedAlgorithms: request.supportedAlgorithms.map { $0.rawValue }
        )
        run(stale: nil) { backend in
            let made = try await backend.registerPasskey(asked)
            let credential = ASPasskeyRegistrationCredential(
                relyingParty: asked.rpID,
                clientDataHash: asked.clientDataHash,
                credentialID: made.credentialID,
                attestationObject: made.attestationObject
            )
            await self.extensionContext.completeRegistrationRequest(using: credential)
        }
    }

    // MARK: Fills

    private func assertPasskey(request: ASPasskeyCredentialRequest, identity: ASPasskeyCredentialIdentity) {
        let asked = PasskeyAssertRequest(
            rpID: identity.relyingPartyIdentifier,
            clientDataHash: request.clientDataHash,
            credentialID: identity.credentialID,
            expectedUserHandle: identity.userHandle
        )
        let stale = IdentityRecord.passkey(
            recordID: identity.recordIdentifier ?? "",
            rpID: identity.relyingPartyIdentifier,
            userName: identity.userName,
            credentialID: identity.credentialID,
            userHandle: identity.userHandle
        )
        run(stale: stale) { backend in
            let answer = try await backend.assertPasskey(asked)
            let credential = ASPasskeyAssertionCredential(
                userHandle: answer.userHandle,
                relyingParty: asked.rpID,
                signature: answer.signature,
                clientDataHash: asked.clientDataHash,
                authenticatorData: answer.authenticatorData,
                credentialID: answer.credentialID
            )
            await self.extensionContext.completeAssertionRequest(using: credential)
        }
    }

    private func fill(identity: ASPasswordCredentialIdentity) {
        guard let recordID = identity.recordIdentifier else {
            cancel(.credentialIdentityNotFound)
            return
        }
        let url = Self.serviceURL(of: identity.serviceIdentifier)
        let asked = PasswordFillRequest(recordID: recordID, serviceURL: url, expectedUser: identity.user)
        let service = ServiceIdentifierValue(
            kind: identity.serviceIdentifier.type == .domain ? .domain : .url,
            identifier: identity.serviceIdentifier.identifier
        )
        let stale = IdentityRecord.password(recordID: recordID, service: service, user: identity.user)
        complete(password: asked, stale: stale)
    }

    private func complete(password asked: PasswordFillRequest, stale: IdentityRecord?) {
        run(stale: stale) { backend in
            let answer = try await backend.fillPassword(asked)
            let credential = ASPasswordCredential(user: answer.user, password: answer.password)
            self.extensionContext.completeRequest(withSelectedCredential: credential, completionHandler: nil)
        }
    }

    // MARK: Plumbing

    /// The exact URL a system service identifier stands for: a domain is `https://<domain>`, a URL is itself.
    public static func serviceURL(of identifier: ASCredentialServiceIdentifier) -> String {
        ServiceIdentifierValue(
            kind: identifier.type == .domain ? .domain : .url,
            identifier: identifier.identifier
        ).expectedURL
    }

    /// Ends the request with a system error code.
    public final func cancel(_ code: ASExtensionError.Code) {
        extensionContext.cancelRequest(withError: NSError(domain: ASExtensionErrorDomain, code: code.rawValue))
    }

    private func run(stale: IdentityRecord?,
                     _ work: @escaping @MainActor (CredentialBackend) async throws -> Void) {
        guard !busy else {
            cancel(.failed)
            return
        }
        if environment == nil { environment = makeEnvironment() }
        guard let environment else {
            cancel(.failed)
            return
        }
        busy = true
        let backend = VerifiedBackend(environment.backend)
        Task { @MainActor in
            defer { self.busy = false }
            do {
                try await work(backend)
            } catch {
                await self.fail(error, stale: stale, sync: environment.identitySync)
            }
        }
    }

    @MainActor
    private func fail(_ error: Error, stale: IdentityRecord?, sync: IdentitySyncCoordinator?) async {
        switch error as? ProviderError {
        case .userCancelled?:
            cancel(.userCanceled)
        case .recordNotFound?:
            if let stale, let sync { await sync.forget(stale) }
            cancel(.credentialIdentityNotFound)
        case .needsApp(let reason)?:
            presentNeedsApp(reason)
        default:
            // A refusal, a verification that failed, an unreachable engine: the system gets a plain failure and no detail.
            cancel(.failed)
        }
    }

    private func offerCandidates(_ candidates: [PasswordIdentityRecord], serviceURLs: [String]) {
        let origins = serviceURLs.compactMap(ServiceOrigin.normalize)
        presentCandidates(candidates, onSelect: { [weak self] chosen in
            guard let self else { return }
            // The service the chosen login is saved for among the ones the system asked about. The vault compares the
            // exact origin again before releasing the password.
            guard let origin = origins.first(where: { chosen.origins.contains($0) }) else {
                self.cancel(.credentialIdentityNotFound)
                return
            }
            self.showPhase(.verifying)
            self.complete(
                password: PasswordFillRequest(recordID: chosen.recordID, serviceURL: origin, expectedUser: chosen.user),
                stale: nil
            )
        }, onCancel: { [weak self] in
            self?.cancel(.userCanceled)
        })
    }
}
#endif

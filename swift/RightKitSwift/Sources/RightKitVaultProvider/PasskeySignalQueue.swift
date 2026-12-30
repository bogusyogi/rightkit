import Foundation

// What a website says about passkeys reaches the extension with no user interface, so no key can be read and the vault
// cannot be opened. The signal is written down (nothing in it is secret) and the app applies it when it next holds the
// root key: a refused passkey goes to the trash and a renamed one takes its new name (crate `rightkit-vault-provider`, module `signals`).

public struct PasskeySignalQueue: Sendable {
    private let write: @Sendable (String) throws -> Void

    public init(library: any PhoneVaultLibrary, vaultURL: URL) {
        let path = vaultURL.path
        self.write = { try library.queueSignal(vaultPath: path, signalJSON: $0) }
    }

    public func unknownCredential(rpID: String, credentialID: Data) throws {
        try queue(["kind": "unknown", "rp_id": rpID, "credential_id": Base64URL.encode(credentialID)])
    }

    public func allAcceptedCredentials(rpID: String, userHandle: Data, credentialIDs: [Data]) throws {
        try queue(["kind": "all_accepted", "rp_id": rpID, "user_handle": Base64URL.encode(userHandle),
                   "credential_ids": credentialIDs.map(Base64URL.encode)])
    }

    public func renamed(rpID: String, userHandle: Data, name: String) throws {
        try queue(["kind": "renamed", "rp_id": rpID, "user_handle": Base64URL.encode(userHandle), "name": name])
    }

    private func queue(_ signal: [String: Any]) throws {
        let data = try JSONSerialization.data(withJSONObject: signal)
        guard let text = String(data: data, encoding: .utf8) else { throw ProviderError.failed("signal is not JSON") }
        try write(text)
    }
}

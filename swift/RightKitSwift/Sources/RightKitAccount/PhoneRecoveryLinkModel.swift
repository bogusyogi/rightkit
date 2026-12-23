import Foundation
import Observation

/// Screen state for ``PhoneRecoveryClient``: the link state, whether a call is running and the last error.
@MainActor
@Observable
public final class PhoneRecoveryLinkModel {
    public private(set) var state: PhoneRecoveryClient.State = .unlinked
    public private(set) var errorMessage: String?
    public private(set) var isWorking = false

    private let client: PhoneRecoveryClient

    public init(client: PhoneRecoveryClient) {
        self.client = client
    }

    public func requestCode(for phoneNumber: String) {
        isWorking = true
        errorMessage = nil
        Task {
            defer { isWorking = false }
            do {
                state = try await client.requestVerificationCode(for: phoneNumber)
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }

    public func confirm(_ code: String, for phoneNumber: String) {
        isWorking = true
        errorMessage = nil
        Task {
            defer { isWorking = false }
            do {
                state = try await client.confirmVerificationCode(code, for: phoneNumber)
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }
}

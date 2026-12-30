import Foundation

/// The C ABI's status codes (`rightkit_vault_provider_ffi.h`, the numbers of the crate's `Status`) as provider errors. Pure, so the table is tested without the library.
public enum VaultCopyStatus {
    public static func providerError(_ code: Int32) -> ProviderError {
        switch code {
        case 2: return .needsApp(.notEnrolled)                 // RKVP_NOT_FOUND: no vault file
        case 3: return .needsApp(.vaultKeyMismatch)            // RKVP_UNLOCK_FAILED
        case 5: return .needsApp(.vaultUnreadable)             // RKVP_VAULT_FORMAT: not a wrong password
        case 6, 9: return .recordNotFound                      // RKVP_NO_RECORD, RKVP_NO_CREDENTIAL
        case 7: return .refused("the saved origins do not include this service")
        case 8: return .refused("the user name differs from the identity's")
        case 10: return .refused("the passkey core refused the request")
        case 11: return .refused("this passkey is device-bound and cannot be signed from the vault copy")
        case 12: return .refused("the person was not verified for this request")
        case 13: return .refused("open the app to finish recovering the vault")
        case 14: return .itemChanged                            // RKVP_ITEM_CHANGED
        case 1, 4: return .failed("the request was not valid")
        default: return .failed("the vault library failed")
        }
    }
}

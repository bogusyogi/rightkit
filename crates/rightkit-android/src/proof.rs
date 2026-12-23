//! The one value of `userProof` with which a provider may create or sign, shared by the Kotlin ceremony
//! (`provider.PasskeyCeremony.PROOF_VERIFICATION`) and the app's JNI exports.

/// The person was verified for this very request.
pub const USER_PROOF_VERIFICATION: i32 = 1;

/// Whether `user_proof`, as it arrived over JNI, says the person was verified. Every other value refuses.
pub fn user_verified(user_proof: i32) -> bool {
    user_proof == USER_PROOF_VERIFICATION
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_verification_proof_verifies() {
        assert!(user_verified(USER_PROOF_VERIFICATION));
        for other in [-1, 0, 2, 3] {
            assert!(!user_verified(other), "{other}");
        }
    }

    #[test]
    fn the_kotlin_ceremony_sends_the_value_rust_accepts() {
        let kotlin = include_str!(
            "../android/src/main/kotlin/com/orthiclabs/rightkit/android/provider/PasskeyCeremony.kt"
        );
        let line =
            format!("public const val PROOF_VERIFICATION: Int = {USER_PROOF_VERIFICATION}\n");
        assert!(kotlin.replace('\r', "").contains(&line));
    }
}

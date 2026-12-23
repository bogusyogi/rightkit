//! Brand repair.

mod brand_homophones {
    use crate::text_pipeline::{apply_brand_homophones, BrandHomophones, HomophoneGuard};

    /// An example product name and the ordinary phrases a recognizer writes for it.
    const BRAND: BrandHomophones<'static> = BrandHomophones {
        brand: "AcmeNote",
        phrases: &[
            ("her drive", HomophoneGuard::NeedsBrandContext),
            (
                "herd right",
                HomophoneGuard::LiteralBefore(&["there", "here", "now", "along", "away"]),
            ),
            (
                "heard right",
                HomophoneGuard::LiteralAfter(&["i", "you", "we", "they", "he", "she", "who"]),
            ),
            (
                "heard write",
                HomophoneGuard::LiteralBefore(&["it", "that", "this", "down"]),
            ),
            ("hurt right", HomophoneGuard::NeedsBrandContext),
            ("her right", HomophoneGuard::NeedsBrandContext),
            ("heard rite", HomophoneGuard::Always),
        ],
        context_terms: &["app", "apps", "launching", "install", "dictation"],
    };

    fn repair(text: &str) -> String {
        apply_brand_homophones(text, &BRAND)
    }

    /// A real dictation failure.
    /// "launching" and "apps" are the brand evidence that licenses the repair.
    #[test]
    fn repairs_an_observed_sentence() {
        assert_eq!(
            repair(
                "How can we stop her drive from launching at the same time as all the other apps?"
            ),
            "How can we stop AcmeNote from launching at the same time as all the other apps?"
        );
    }
}

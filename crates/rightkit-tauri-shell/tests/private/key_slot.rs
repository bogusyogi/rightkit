use super::*;

#[test]
fn check_only_never_creates() {
    let created = std::cell::Cell::new(false);
    let answer = ensure_blocking(
        true,
        || Ok(None::<u8>),
        || {
            created.set(true);
            Ok(1)
        },
    );
    assert_eq!(answer, Ok(false));
    assert!(!created.get());
}

#[test]
fn create_answers_true() {
    assert_eq!(
        ensure_blocking(false, || Ok(None::<u8>), || Ok(7)),
        Ok(true)
    );
}

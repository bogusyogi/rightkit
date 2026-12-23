#![cfg(feature = "xnnpack")]

    use super::xnnpack_pool_threads;

    #[test]
    fn xnnpack_pool_is_never_zero() {
        assert_eq!(xnnpack_pool_threads(0).get(), 1);
        assert_eq!(xnnpack_pool_threads(1).get(), 1);
        assert_eq!(xnnpack_pool_threads(4).get(), 4);
    }

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
}

#[cfg(windows)]
unsafe extern "system" {
    fn GetCurrentThread() -> *mut core::ffi::c_void;
    fn SetThreadPriority(thread: *mut core::ffi::c_void, priority: i32) -> i32;
}

#[cfg(windows)]
const THREAD_MODE_BACKGROUND_BEGIN: i32 = 0x0001_0000;

pub fn low_priority() {
    #[cfg(target_os = "macos")]
    // SAFETY: the call takes a QoS class constant and a relative priority and affects only the
    // calling thread.
    unsafe {
        pthread_set_qos_class_self_np(0x11, 0);
    }
    #[cfg(windows)]
    // SAFETY: GetCurrentThread returns a pseudo handle; THREAD_MODE_BACKGROUND_BEGIN only affects
    // the calling thread and ends with it.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}

#[cfg(all(test, any(target_os = "macos", windows)))]
mod tests {
    use super::low_priority;

    // Each test below runs low_priority on a thread of its own, so the change cannot reach other tests.

    #[cfg(target_os = "macos")]
    unsafe extern "C" {
        fn pthread_get_qos_class_np(
            thread: libc::pthread_t,
            qos_class: *mut u32,
            relative_priority: *mut i32,
        ) -> i32;
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn low_priority_sets_the_calling_thread_to_utility_qos() {
        let class = std::thread::spawn(|| {
            low_priority();
            let mut class = 0u32;
            let mut relative = 0i32;
            // SAFETY: pthread_self names this running thread, and both out-pointers are live locals.
            let status = unsafe {
                pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut relative)
            };
            assert_eq!(status, 0, "the thread's QoS is readable");
            class
        })
        .join()
        .expect("thread finishes");
        // QOS_CLASS_UTILITY is 0x11 in <sys/qos.h>.
        assert_eq!(class, 0x11);
    }

    #[cfg(windows)]
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut core::ffi::c_void;
        fn GetThreadPriority(thread: *mut core::ffi::c_void) -> i32;
    }

    #[cfg(windows)]
    #[test]
    fn low_priority_puts_the_calling_thread_below_normal_priority() {
        let priority = std::thread::spawn(|| {
            low_priority();
            // SAFETY: GetCurrentThread returns this thread's pseudo handle, valid for the call.
            unsafe { GetThreadPriority(GetCurrentThread()) }
        })
        .join()
        .expect("thread finishes");
        // THREAD_PRIORITY_NORMAL is 0; background mode reports a lower value.
        assert!(priority < 0, "priority {priority}");
    }
}

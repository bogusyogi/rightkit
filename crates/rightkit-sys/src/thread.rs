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

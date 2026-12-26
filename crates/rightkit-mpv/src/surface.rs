//! The child window (Windows) or view (macOS) mpv draws into, as a small safe API over plain `isize` handles.
//! Sizes and positions are physical pixels from the parent's top left corner.
//!
//! Thread rule: a window belongs to the thread that created it. [`create_child`], [`place`] and
//! [`destroy`] must run on the thread that owns the parent window (the UI thread). The functions check this and
//! return an error instead of acting from the wrong thread, and they refuse a handle that is no longer a window.
//! [`place`] and [`destroy`] also refuse any window that [`create_child`] did not make.

#[cfg(windows)]
pub use imp::{create_child, destroy, place};
#[cfg(target_os = "macos")]
pub(crate) use mac::{target, Target};
#[cfg(target_os = "macos")]
pub use mac::{create_child, destroy, place};

#[cfg(windows)]
mod imp {
    use std::io;

    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetPropW, GetWindowThreadProcessId, IsWindow, RemovePropW,
        SetPropW, SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_SHOWWINDOW, WS_CHILD,
        WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_VISIBLE,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Reject a zero or stale handle and a handle owned by another thread.
    fn check_owned(handle: isize) -> io::Result<HWND> {
        if handle == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "null window handle",
            ));
        }
        let hwnd = handle as HWND;
        // SAFETY: IsWindow accepts any handle value and only reports whether it names a live window.
        if unsafe { IsWindow(hwnd) } == 0 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "window no longer exists",
            ));
        }
        // SAFETY: hwnd was just checked to be a live window; a null process-id out pointer is allowed.
        let owner = unsafe { GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) };
        // SAFETY: GetCurrentThreadId has no preconditions.
        let current = unsafe { GetCurrentThreadId() };
        if owner != current {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "window belongs to another thread",
            ));
        }
        Ok(hwnd)
    }

    /// Window property that marks a window made here. It dies with the window, so a reused handle value
    /// never carries it.
    const MARK: &str = "rightkit-mpv.surface";

    fn mark(hwnd: HWND) -> io::Result<()> {
        let name = wide(MARK);
        // SAFETY: `hwnd` is a live window of this thread, `name` is NUL-terminated and outlives the call, and the
        // value is only compared against null, never dereferenced.
        if unsafe { SetPropW(hwnd, name.as_ptr(), std::ptr::without_provenance_mut(1)) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// [`check_owned`], and the window must carry the mark of [`create_child`].
    fn check_made(handle: isize) -> io::Result<HWND> {
        let hwnd = check_owned(handle)?;
        let name = wide(MARK);
        // SAFETY: `hwnd` is a live window (checked above) and `name` is NUL-terminated and outlives the call.
        if unsafe { GetPropW(hwnd, name.as_ptr()) }.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "window is not a video surface",
            ));
        }
        Ok(hwnd)
    }

    /// Create a visible 1x1 child window inside `parent` for mpv to render into; returns its handle (never 0).
    /// Call on the thread that owns `parent`.
    pub fn create_child(parent: isize) -> io::Result<isize> {
        let parent = check_owned(parent)?;
        let class = wide("STATIC");
        // SAFETY: a null module name asks for the calling process's own module handle.
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        // SAFETY: `class` is a NUL-terminated UTF-16 string that outlives the call; `parent` is a live window owned
        // by this thread (checked above); the remaining pointers are documented as optional and null.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                0,
                0,
                1,
                1,
                parent,
                std::ptr::null_mut(),
                module,
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        if let Err(e) = mark(hwnd) {
            // SAFETY: `hwnd` was just created by this thread and nothing else has it.
            unsafe { DestroyWindow(hwnd) };
            return Err(e);
        }
        Ok(hwnd as isize)
    }

    /// Move and size a window made by [`create_child`] (parent client pixels) and show it above its siblings.
    /// Call on the owning thread.
    pub fn place(handle: isize, x: i32, y: i32, width: i32, height: i32) -> io::Result<()> {
        let hwnd = check_made(handle)?;
        // SAFETY: `hwnd` is a live window owned by this thread (checked above); HWND_TOP is a valid insert-after value.
        let ok = unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOP,
                x,
                y,
                width.max(1),
                height.max(1),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Destroy a window made by [`create_child`]. Call once, on the owning thread; the handle is invalid afterwards.
    pub fn destroy(handle: isize) -> io::Result<()> {
        let hwnd = check_made(handle)?;
        let name = wide(MARK);
        // A window's properties are removed before it is destroyed.
        // SAFETY: `hwnd` is a live window of this thread and `name` is NUL-terminated and outlives the call.
        unsafe { RemovePropW(hwnd, name.as_ptr()) };
        // SAFETY: `hwnd` is a live window owned by this thread (checked above), so DestroyWindow is allowed to run.
        let ok = unsafe { DestroyWindow(hwnd) };
        if ok == 0 {
            let error = io::Error::last_os_error();
            mark(hwnd)?;
            return Err(error);
        }
        Ok(())
    }
}

/// macOS: an `NSOpenGLView` added over the window's content, at the rectangle the host gives. Clicks fall through
/// it to the page underneath.
#[cfg(target_os = "macos")]
mod mac {
    use std::collections::HashMap;
    use std::io;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};

    use objc2::rc::{Allocated, Retained};
    use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, Sel};
    use objc2::{class, msg_send, sel, Encode, Encoding, RefEncode};

    use crate::lock;

    #[link(name = "AppKit", kind = "framework")]
    extern "C" {}

    #[link(name = "OpenGL", kind = "framework")]
    extern "C" {
        fn CGLLockContext(context: *mut CglObject) -> i32;
        fn CGLUnlockContext(context: *mut CglObject) -> i32;
    }

    #[repr(C)]
    struct CglObject {
        _private: [u8; 0],
    }
    // SAFETY: the encoding AppKit declares for `CGLContextObj`.
    unsafe impl RefEncode for CglObject {
        const ENCODING_REF: Encoding =
            Encoding::Pointer(&Encoding::Struct("_CGLContextObject", &[]));
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Point {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Size {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect {
        origin: Point,
        size: Size,
    }
    // SAFETY: the layouts and names of `CGPoint`, `CGSize` and `CGRect` on 64-bit macOS.
    unsafe impl Encode for Point {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    // SAFETY: as above.
    unsafe impl Encode for Size {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }
    // SAFETY: as above.
    unsafe impl Encode for Rect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[Point::ENCODING, Size::ENCODING]);
    }

    /// The drawing state shared with the render thread.
    pub(crate) struct Target {
        context: Retained<AnyObject>,
        /// Width, height and a number that changes with every placement.
        size: Mutex<(i32, i32, u64)>,
        /// A renderer is drawing into it.
        claimed: AtomicBool,
    }

    // SAFETY: an `NSOpenGLContext` may be used from any one thread at a time; every use that can meet another
    // thread's holds the CGL lock.
    unsafe impl Send for Target {}
    // SAFETY: as above.
    unsafe impl Sync for Target {}

    impl Target {
        pub(crate) fn size(&self) -> (i32, i32, u64) {
            *lock(&self.size)
        }

        /// False when a renderer already has it.
        pub(crate) fn claim(&self) -> bool {
            !self.claimed.swap(true, Ordering::SeqCst)
        }

        pub(crate) fn release(&self) {
            self.claimed.store(false, Ordering::SeqCst);
        }

        pub(crate) fn make_current(&self) {
            // SAFETY: a live context.
            let () = unsafe { msg_send![&*self.context, makeCurrentContext] };
        }

        pub(crate) fn clear_current() {
            // SAFETY: a class method without arguments.
            let () = unsafe { msg_send![class!(NSOpenGLContext), clearCurrentContext] };
        }

        pub(crate) fn flush(&self) {
            // SAFETY: a live, current context.
            let () = unsafe { msg_send![&*self.context, flushBuffer] };
        }

        /// Runs `work` while nothing else changes the context.
        pub(crate) fn locked(&self, work: impl FnOnce()) {
            // SAFETY: a live context answers with its CGL object.
            let cgl: *mut CglObject = unsafe { msg_send![&*self.context, CGLContextObj] };
            // SAFETY: the CGL object of a live context; unlocked below on the same thread.
            unsafe { CGLLockContext(cgl) };
            work();
            // SAFETY: locked above.
            unsafe { CGLUnlockContext(cgl) };
        }
    }

    struct View {
        view: Retained<AnyObject>,
        target: Arc<Target>,
    }

    // SAFETY: the registry's views are only messaged on the main thread, which every user of `view` checks.
    unsafe impl Send for View {}

    fn views() -> &'static Mutex<HashMap<isize, View>> {
        static VIEWS: OnceLock<Mutex<HashMap<isize, View>>> = OnceLock::new();
        VIEWS.get_or_init(Mutex::default)
    }

    fn unknown() -> io::Error {
        io::Error::new(io::ErrorKind::NotFound, "not a video view made here")
    }

    fn main_thread() -> io::Result<()> {
        // SAFETY: a class method without arguments.
        let main: bool = unsafe { msg_send![class!(NSThread), isMainThread] };
        if main {
            Ok(())
        } else {
            Err(io::Error::other("video views belong to the main thread"))
        }
    }

    /// The content view of one of the app's windows whose address is `parent`. Only an address AppKit itself
    /// reports is ever dereferenced.
    fn content_view(parent: isize) -> io::Result<Retained<AnyObject>> {
        // SAFETY: the shared application and its window list, read on the main thread.
        unsafe {
            let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
            let windows: Retained<AnyObject> = msg_send![&*app, windows];
            let count: usize = msg_send![&*windows, count];
            for index in 0..count {
                let window: Retained<AnyObject> = msg_send![&*windows, objectAtIndex: index];
                let content: Option<Retained<AnyObject>> = msg_send![&*window, contentView];
                if let Some(content) = content {
                    if Retained::as_ptr(&content) as isize == parent {
                        return Ok(content);
                    }
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "not the content view of a window",
        ))
    }

    extern "C-unwind" fn no_hit(_view: *mut AnyObject, _command: Sel, _at: Point) -> *mut AnyObject {
        std::ptr::null_mut()
    }

    /// AppKit calls `update` itself when the view is resized or its screen changes, which must not meet a frame
    /// being drawn.
    extern "C-unwind" fn update(view: *mut AnyObject, _command: Sel) {
        // SAFETY: AppKit sends this to a live view, on the main thread.
        unsafe {
            let view = &*view;
            let context: Option<Retained<AnyObject>> = msg_send![view, openGLContext];
            let cgl: Option<*mut CglObject> = context.map(|c| msg_send![&*c, CGLContextObj]);
            if let Some(cgl) = cgl {
                CGLLockContext(cgl);
            }
            let () = msg_send![super(view, class!(NSOpenGLView)), update];
            if let Some(cgl) = cgl {
                CGLUnlockContext(cgl);
            }
        }
    }

    fn view_class() -> io::Result<&'static AnyClass> {
        static CLASS: OnceLock<Option<&'static AnyClass>> = OnceLock::new();
        CLASS
            .get_or_init(|| {
                let parent = AnyClass::get(c"NSOpenGLView")?;
                let mut builder = ClassBuilder::new(c"RightKitMpvView", parent)?;
                // SAFETY: `hitTest:` takes a point and returns a view or nil, which is this function's shape.
                unsafe {
                    builder.add_method(
                        sel!(hitTest:),
                        no_hit as extern "C-unwind" fn(_, _, _) -> _,
                    );
                    builder.add_method(sel!(update), update as extern "C-unwind" fn(_, _));
                }
                Some(builder.register())
            })
            .ok_or_else(|| io::Error::other("the video view class could not be made"))
    }

    /// Adds a video view over `parent`, a window's content view (`ns_view`). Call on the main thread.
    pub fn create_child(parent: isize) -> io::Result<isize> {
        main_thread()?;
        let content = content_view(parent)?;
        // Double buffered, 24-bit colour, an OpenGL 3.2 core profile: what libmpv's renderer asks for.
        let attributes: [u32; 7] = [99, 0x3200, 5, 8, 24, 73, 0];
        let empty = Rect {
            origin: Point { x: 0.0, y: 0.0 },
            size: Size {
                width: 1.0,
                height: 1.0,
            },
        };
        // SAFETY: the documented initialisers, with a zero-terminated attribute list that outlives the call.
        let view: Option<Retained<AnyObject>> = unsafe {
            let format: Allocated<AnyObject> = msg_send![class!(NSOpenGLPixelFormat), alloc];
            let format: Option<Retained<AnyObject>> =
                msg_send![format, initWithAttributes: attributes.as_ptr()];
            let format = format.ok_or_else(|| io::Error::other("no OpenGL pixel format"))?;
            let view: Allocated<AnyObject> = msg_send![view_class()?, alloc];
            msg_send![view, initWithFrame: empty, pixelFormat: &*format]
        };
        let view = view.ok_or_else(|| io::Error::other("no OpenGL view"))?;
        // SAFETY: a new view and the window's content view, on the main thread.
        let context: Option<Retained<AnyObject>> = unsafe {
            let () = msg_send![&*view, setWantsBestResolutionOpenGLSurface: true];
            let () = msg_send![&*content, addSubview: &*view];
            msg_send![&*view, openGLContext]
        };
        let Some(context) = context else {
            // SAFETY: added above.
            let () = unsafe { msg_send![&*view, removeFromSuperview] };
            return Err(io::Error::other("no OpenGL context"));
        };
        let handle = Retained::as_ptr(&view) as isize;
        let target = Arc::new(Target {
            context,
            size: Mutex::new((1, 1, 1)),
            claimed: AtomicBool::new(false),
        });
        lock(views()).insert(handle, View { view, target });
        Ok(handle)
    }

    pub(crate) fn target(handle: isize) -> io::Result<Arc<Target>> {
        lock(views())
            .get(&handle)
            .map(|v| v.target.clone())
            .ok_or_else(unknown)
    }

    /// Moves and sizes the view, in physical pixels from the content's top left corner. Call on the main thread.
    pub fn place(handle: isize, x: i32, y: i32, width: i32, height: i32) -> io::Result<()> {
        main_thread()?;
        let (view, target) = lock(views())
            .get(&handle)
            .map(|v| (v.view.clone(), v.target.clone()))
            .ok_or_else(unknown)?;
        // SAFETY: the view is retained by the registry, and this is the main thread.
        unsafe {
            let parent: Option<Retained<AnyObject>> = msg_send![&*view, superview];
            let window: Option<Retained<AnyObject>> = msg_send![&*view, window];
            let (Some(parent), Some(window)) = (parent, window) else {
                return Err(io::Error::other("the video view has no window"));
            };
            let scale: f64 = msg_send![&*window, backingScaleFactor];
            let bounds: Rect = msg_send![&*parent, bounds];
            let flipped: bool = msg_send![&*parent, isFlipped];
            let size = Size {
                width: f64::from(width.max(1)) / scale,
                height: f64::from(height.max(1)) / scale,
            };
            let top = f64::from(y) / scale;
            let origin = Point {
                x: f64::from(x) / scale,
                y: if flipped {
                    top
                } else {
                    bounds.size.height - top - size.height
                },
            };
            let frame = Rect { origin, size };
            target.locked(|| {
                let () = msg_send![&*view, setFrame: frame];
                let () = msg_send![&*target.context, update];
            });
        }
        let mut now = lock(&target.size);
        *now = (width.max(1), height.max(1), now.2 + 1);
        Ok(())
    }

    /// Removes the view. Call on the main thread, after the player that drew into it is gone.
    pub fn destroy(handle: isize) -> io::Result<()> {
        main_thread()?;
        let removed = lock(views()).remove(&handle).ok_or_else(unknown)?;
        // SAFETY: the view is retained until `removed` drops, and this is the main thread.
        let () = unsafe { msg_send![&*removed.view, removeFromSuperview] };
        Ok(())
    }

}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, IsWindow};

    // rk-test: contract
    #[test]
    fn only_windows_made_here_are_placed_or_destroyed() {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // SAFETY: `class` is NUL-terminated and outlives the call; the other pointers are optional and null.
        let parent = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                0,
                0,
                0,
                100,
                100,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        assert!(!parent.is_null());
        let child = create_child(parent as isize).unwrap();
        place(child, 0, 0, 10, 10).unwrap();
        for refused in [
            place(parent as isize, 0, 0, 10, 10),
            destroy(parent as isize),
        ] {
            assert_eq!(
                refused.unwrap_err().kind(),
                std::io::ErrorKind::PermissionDenied
            );
        }
        // SAFETY: IsWindow accepts any handle value.
        assert_ne!(unsafe { IsWindow(parent) }, 0);
        destroy(child).unwrap();
        assert!(destroy(child).is_err());
        // SAFETY: `parent` was created by this thread above.
        unsafe { DestroyWindow(parent) };
    }
}

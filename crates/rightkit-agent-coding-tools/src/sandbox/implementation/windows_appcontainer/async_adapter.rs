    use super::imp::{AppContainerProfile, ConfinedProcess};
    use std::ffi::c_void;
    use std::future::Future;
    use std::io::{self, Read, Write};
    use std::os::windows::io::{FromRawHandle, RawHandle};
    use std::path::{Path, PathBuf};
    use std::pin::Pin;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
    use tokio::task::JoinHandle;
    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, TerminateProcess, WaitForSingleObject,
    };

    const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
    const PIPE_ACCESS_INBOUND: u32 = 0x0000_0001;
    const PIPE_ACCESS_OUTBOUND: u32 = 0x0000_0002;
    const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
    const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
    const OPEN_EXISTING: u32 = 3;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const ERROR_PIPE_CONNECTED: u32 = 535;
    const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;

    #[repr(C)]
    struct SecurityAttributes {
        length: u32,
        descriptor: *mut c_void,
        inherit_handle: i32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
        fn SetHandleInformation(handle: *mut c_void, mask: u32, flags: u32) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetLastError() -> u32;
        fn CreateNamedPipeW(
            name: *const u16,
            open_mode: u32,
            pipe_mode: u32,
            max_instances: u32,
            out_buffer_size: u32,
            in_buffer_size: u32,
            default_timeout: u32,
            attributes: *const SecurityAttributes,
        ) -> *mut c_void;
        fn CreateFileW(
            name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security: *const c_void,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn ConnectNamedPipe(handle: *mut c_void, overlapped: *mut c_void) -> i32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_security_descriptor: *const u16,
            string_sd_revision: u32,
            security_descriptor: *mut *mut c_void,
            security_descriptor_size: *mut u32,
        ) -> i32;
    }

    fn io_error(operation: &str) -> io::Error {
        io::Error::other(format!("{operation}: {}", io::Error::last_os_error()))
    }

    fn set_inheritable(handle: RawHandle, inheritable: bool) -> io::Result<()> {
        let flags = if inheritable { HANDLE_FLAG_INHERIT } else { 0 };
        // SAFETY: handle is a live kernel handle owned by the pipe setup.
        if unsafe { SetHandleInformation(handle as *mut c_void, HANDLE_FLAG_INHERIT, flags) } == 0 {
            return Err(io_error("SetHandleInformation"));
        }
        Ok(())
    }

    fn close_raw(handle: RawHandle) {
        // SAFETY: each handle is closed exactly once by pipe setup cleanup.
        unsafe {
            let _ = CloseHandle(handle as *mut c_void);
        }
    }

    struct PipeSecurityDescriptor {
        descriptor: *mut c_void,
    }

    impl PipeSecurityDescriptor {
        fn new(appcontainer_sid: &str) -> io::Result<Self> {
            let user_sid = rightkit_daemon::current_user_sid()?;
            let sddl =
                format!("D:P(A;;GA;;;{user_sid})(A;;GA;;;{appcontainer_sid})S:(ML;;NW;;;S-1-16-0)");
            let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
            let mut descriptor = std::ptr::null_mut();
            let mut descriptor_size = 0u32;
            // SAFETY: wide is NUL-terminated and output pointers are valid.
            if unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide.as_ptr(),
                    1,
                    &mut descriptor,
                    &mut descriptor_size,
                )
            } == 0
            {
                return Err(io_error(
                    "ConvertStringSecurityDescriptorToSecurityDescriptorW",
                ));
            }
            Ok(Self { descriptor })
        }

        fn attributes(&self) -> SecurityAttributes {
            SecurityAttributes {
                length: std::mem::size_of::<SecurityAttributes>() as u32,
                descriptor: self.descriptor,
                inherit_handle: 0,
            }
        }
    }

    impl Drop for PipeSecurityDescriptor {
        fn drop(&mut self) {
            // SAFETY: descriptor was allocated by SDDL conversion and is freed once.
            unsafe { LocalFree(self.descriptor) };
        }
    }

    struct PipeHandles {
        child_stdin: RawHandle,
        parent_stdin: std::fs::File,
        child_stdout: RawHandle,
        parent_stdout: std::fs::File,
        child_stderr: RawHandle,
        parent_stderr: std::fs::File,
    }

    fn make_named_pipe(
        stdin: bool,
        security: &PipeSecurityDescriptor,
    ) -> io::Result<(std::fs::File, RawHandle)> {
        static PIPE_SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            r"\\.\pipe\rightkit-agent-appcontainer-{}-{}",
            std::process::id(),
            PIPE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        );
        let wide_name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let server_mode = (if stdin {
            PIPE_ACCESS_OUTBOUND
        } else {
            PIPE_ACCESS_INBOUND
        }) | FILE_FLAG_FIRST_PIPE_INSTANCE;
        let client_access = if stdin { GENERIC_READ } else { GENERIC_WRITE };
        let attributes = security.attributes();
        // SAFETY: name and attributes remain live through creation call.
        let server = unsafe {
            CreateNamedPipeW(
                wide_name.as_ptr(),
                server_mode,
                PIPE_REJECT_REMOTE_CLIENTS,
                1,
                64 * 1024,
                64 * 1024,
                0,
                &attributes,
            )
        };
        if server.is_null() || server == INVALID_HANDLE_VALUE {
            return Err(io_error("CreateNamedPipeW"));
        }
        // SAFETY: client opens unique server endpoint with requested direction.
        let client = unsafe {
            CreateFileW(
                wide_name.as_ptr(),
                client_access,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if client.is_null() || client == INVALID_HANDLE_VALUE {
            let error = io_error("CreateFileW pipe client");
            close_raw(server);
            return Err(error);
        }
        // SAFETY: client is a live child endpoint; server is synchronously connected.
        let connected = unsafe { ConnectNamedPipe(server, std::ptr::null_mut()) } != 0;
        if !connected && unsafe { GetLastError() } != ERROR_PIPE_CONNECTED {
            let error = io_error("ConnectNamedPipe");
            close_raw(client);
            close_raw(server);
            return Err(error);
        }
        if let Err(error) = set_inheritable(client, true) {
            close_raw(client);
            close_raw(server);
            return Err(error);
        }
        // SAFETY: server is the parent endpoint and ownership transfers to File.
        let parent = unsafe { std::fs::File::from_raw_handle(server as RawHandle) };
        Ok((parent, client as RawHandle))
    }

    fn make_pipes(_with_stdin: bool, appcontainer_sid: &str) -> io::Result<PipeHandles> {
        let security = PipeSecurityDescriptor::new(appcontainer_sid)?;
        // Use the same ACL-bound pipe for null & writable stdin. A bare
        // NUL path can resolve inside a verbatim workspace path on Windows;
        // closing the parent endpoint after spawn gives the child real EOF.
        let (parent_stdin, child_stdin) = make_named_pipe(true, &security)?;
        let (parent_stdout, child_stdout) = match make_named_pipe(false, &security) {
            Ok(pair) => pair,
            Err(error) => {
                close_raw(child_stdin);
                return Err(error);
            }
        };
        let (parent_stderr, child_stderr) = match make_named_pipe(false, &security) {
            Ok(pair) => pair,
            Err(error) => {
                close_raw(child_stdin);
                close_raw(child_stdout);
                return Err(error);
            }
        };
        Ok(PipeHandles {
            child_stdin,
            parent_stdin,
            child_stdout,
            parent_stdout,
            child_stderr,
            parent_stderr,
        })
    }

    struct BlockingReader {
        file: Arc<Mutex<std::fs::File>>,
        pending: Option<JoinHandle<io::Result<Vec<u8>>>>,
        /// Bytes read from the pipe that did not fit in the caller's
        /// `ReadBuf`. A blocking read returns up to 8 KiB regardless of how
        /// much room the caller offered, so the remainder is carried here and
        /// drained on subsequent polls instead of overflowing the buffer.
        leftover: Vec<u8>,
    }

    impl BlockingReader {
        fn new(file: std::fs::File) -> Self {
            Self {
                file: Arc::new(Mutex::new(file)),
                pending: None,
                leftover: Vec::new(),
            }
        }

        /// Move as much of `leftover` into `output` as it will hold.
        fn drain_leftover(&mut self, output: &mut ReadBuf<'_>) {
            let take = self.leftover.len().min(output.remaining());
            if take > 0 {
                output.put_slice(&self.leftover[..take]);
                self.leftover.drain(..take);
            }
        }
    }

    impl AsyncRead for BlockingReader {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            output: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            if !self.leftover.is_empty() {
                self.drain_leftover(output);
                return Poll::Ready(Ok(()));
            }
            if output.remaining() == 0 {
                return Poll::Ready(Ok(()));
            }
            if let Some(mut pending) = self.pending.take() {
                match Pin::new(&mut pending).poll(cx) {
                    Poll::Pending => {
                        self.pending = Some(pending);
                        return Poll::Pending;
                    }
                    Poll::Ready(Ok(Ok(bytes))) => {
                        let take = bytes.len().min(output.remaining());
                        output.put_slice(&bytes[..take]);
                        if take < bytes.len() {
                            self.leftover.extend_from_slice(&bytes[take..]);
                        }
                        return Poll::Ready(Ok(()));
                    }
                    Poll::Ready(Ok(Err(error))) => return Poll::Ready(Err(error)),
                    Poll::Ready(Err(error)) => {
                        return Poll::Ready(Err(io::Error::other(format!(
                            "blocking pipe reader task: {error}"
                        ))))
                    }
                }
            }
            let file = Arc::clone(&self.file);
            self.pending = Some(tokio::task::spawn_blocking(move || {
                let mut bytes = vec![0u8; 8192];
                let count = match file
                    .lock()
                    .map_err(|_| io::Error::other("blocking pipe reader lock poisoned"))?
                    .read(&mut bytes)
                {
                    Ok(count) => count,
                    // Windows named pipes report a closed writer as
                    // ERROR_BROKEN_PIPE, which is EOF for AsyncRead.
                    Err(error) if error.kind() == io::ErrorKind::BrokenPipe => 0,
                    Err(error) => return Err(error),
                };
                bytes.truncate(count);
                Ok(bytes)
            }));
            self.poll_read(cx, output)
        }
    }

    struct BlockingWriter {
        file: Arc<Mutex<std::fs::File>>,
        pending: Option<JoinHandle<io::Result<usize>>>,
        flush_pending: Option<JoinHandle<io::Result<()>>>,
    }

    impl BlockingWriter {
        fn new(file: std::fs::File) -> Self {
            Self {
                file: Arc::new(Mutex::new(file)),
                pending: None,
                flush_pending: None,
            }
        }
    }

    impl AsyncWrite for BlockingWriter {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            bytes: &[u8],
        ) -> Poll<io::Result<usize>> {
            if let Some(mut pending) = self.pending.take() {
                match Pin::new(&mut pending).poll(cx) {
                    Poll::Pending => {
                        self.pending = Some(pending);
                        return Poll::Pending;
                    }
                    Poll::Ready(Ok(result)) => return Poll::Ready(result),
                    Poll::Ready(Err(error)) => {
                        return Poll::Ready(Err(io::Error::other(format!(
                            "blocking pipe writer task: {error}"
                        ))))
                    }
                }
            }
            let file = Arc::clone(&self.file);
            let bytes = bytes.to_vec();
            self.pending = Some(tokio::task::spawn_blocking(move || {
                file.lock()
                    .map_err(|_| io::Error::other("blocking pipe writer lock poisoned"))?
                    .write(&bytes)
            }));
            self.poll_write(cx, &[])
        }

        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            if let Some(mut pending) = self.flush_pending.take() {
                match Pin::new(&mut pending).poll(cx) {
                    Poll::Pending => {
                        self.flush_pending = Some(pending);
                        return Poll::Pending;
                    }
                    Poll::Ready(Ok(result)) => return Poll::Ready(result),
                    Poll::Ready(Err(error)) => {
                        return Poll::Ready(Err(io::Error::other(format!(
                            "blocking pipe flush task: {error}"
                        ))))
                    }
                }
            }
            let file = Arc::clone(&self.file);
            self.flush_pending = Some(tokio::task::spawn_blocking(move || {
                file.lock()
                    .map_err(|_| io::Error::other("blocking pipe flush lock poisoned"))?
                    .flush()
            }));
            self.poll_flush(cx)
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    pub type AsyncStdin = Box<dyn AsyncWrite + Send + Unpin>;
    pub type AsyncOutput = Box<dyn AsyncRead + Send + Unpin>;

    pub struct ConfinedPipedChild {
        /// Kill-on-close Job Object this child was assigned to while it was
        /// still suspended, so it can never run (or spawn) outside the Job.
        /// Declared before `process` so it drops first: survivors are killed
        /// before `process` releases the profile's ACL leases.
        job: Option<crate::sandbox::WindowsJob>,
        process: ConfinedProcess,
        stdin: Option<AsyncStdin>,
        stdout: Option<AsyncOutput>,
        stderr: Option<AsyncOutput>,
    }

    impl ConfinedPipedChild {
        pub fn pid(&self) -> u32 {
            self.process.pid()
        }

        pub fn take_stdin(&mut self) -> Option<AsyncStdin> {
            self.stdin.take()
        }

        pub fn take_stdout(&mut self) -> Option<AsyncOutput> {
            self.stdout.take()
        }

        pub fn take_stderr(&mut self) -> Option<AsyncOutput> {
            self.stderr.take()
        }

        /// The Job Object this child lives in (assigned before it started).
        pub fn job(&self) -> Option<&crate::sandbox::WindowsJob> {
            self.job.as_ref()
        }

        /// Hand the Job Object to a caller that owns the tree's lifetime.
        pub fn take_job(&mut self) -> Option<crate::sandbox::WindowsJob> {
            self.job.take()
        }

        /// Kill the child and, through its Job Object, every descendant.
        pub fn terminate(&self) -> io::Result<()> {
            if let Some(job) = &self.job {
                if job.terminate().is_ok() {
                    return Ok(());
                }
            }
            // SAFETY: process handle remains owned by self through call.
            unsafe { TerminateProcess(self.process.handle(), 1) }
                .map_err(|error| io::Error::other(format!("terminate AppContainer child: {error}")))
        }

        pub async fn wait_code(&mut self) -> io::Result<u32> {
            // Cancellation must not leave a blocking waiter holding a raw
            // handle after this borrowed child drops. A zero-time wait stays
            // within the borrow and lets supervisor deadlines release locks.
            loop {
                // SAFETY: this child owns the handle for the entire call.
                match unsafe { WaitForSingleObject(self.process.handle(), 0) } {
                    WAIT_OBJECT_0 => break,
                    WAIT_TIMEOUT => {
                        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    }
                    _ => return Err(io::Error::last_os_error()),
                }
            }
            let mut code = 0u32;
            // SAFETY: code is a valid out-parameter; the handle is still owned.
            unsafe { GetExitCodeProcess(self.process.handle(), &mut code) }
                .map_err(|error| io::Error::other(format!("exit code: {error}")))?;
            Ok(code)
        }
    }

    pub fn resolve_program(program: &str) -> io::Result<PathBuf> {
        let path = Path::new(program);
        if path.is_absolute() {
            return Ok(path.to_path_buf());
        }
        if let Some(path_var) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_var) {
                let candidate = dir.join(path);
                if candidate.is_file() {
                    return Ok(candidate);
                }
                if path.extension().is_none() {
                    let candidate = dir.join(format!("{program}.exe"));
                    if candidate.is_file() {
                        return Ok(candidate);
                    }
                }
            }
        }
        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        for dir in [
            PathBuf::from(&system_root).join("System32"),
            PathBuf::from(&system_root)
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0"),
        ] {
            let candidate = dir.join(path);
            if candidate.is_file() {
                return Ok(candidate);
            }
            if path.extension().is_none() {
                let candidate = dir.join(format!("{program}.exe"));
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("resolve Windows program '{program}' for AppContainer"),
        ))
    }

    pub fn spawn_confined_piped(
        profile: &AppContainerProfile,
        program: &str,
        args: &[String],
        cwd: &Path,
        with_stdin: bool,
    ) -> io::Result<ConfinedPipedChild> {
        spawn_confined_piped_with_env(profile, program, args, cwd, with_stdin, &[])
    }

    pub fn spawn_confined_piped_with_env(
        profile: &AppContainerProfile,
        program: &str,
        args: &[String],
        cwd: &Path,
        with_stdin: bool,
        env: &[(String, String)],
    ) -> io::Result<ConfinedPipedChild> {
        let requested_program = program;
        let program = resolve_program(requested_program).map_err(|error| {
            tracing::warn!("[sandbox] confined spawn refused: cannot resolve program '{requested_program}': {error}");
            error
        })?;
        // CreateProcessW does not execute batch files. Use the system cmd
        // image explicitly while retaining this profile, pipes and Job Object.
        // Quote every literal argument; refuse cmd expansions/quote escapes
        // rather than converting data arguments into additional shell effects.
        let batch_args;
        let program = if program.extension().is_some_and(|extension| {
            extension.to_string_lossy().eq_ignore_ascii_case("cmd")
                || extension.to_string_lossy().eq_ignore_ascii_case("bat")
        }) {
            let mut command = String::new();
            for arg in
                std::iter::once(program.to_string_lossy().into_owned()).chain(args.iter().cloned())
            {
                if arg.contains(['"', '%', '!', '\r', '\n', '\0']) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "batch argument contains a cmd expansion or quote escape",
                    ));
                }
                if !command.is_empty() {
                    command.push(' ');
                }
                command.push('"');
                command.push_str(&arg);
                command.push('"');
            }
            batch_args = vec!["/C".to_string(), command];
            let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
            PathBuf::from(system_root).join("System32").join("cmd.exe")
        } else {
            batch_args = args.to_vec();
            program
        };
        let args = batch_args.as_slice();
        // A `.exe`/`.com` that is not a PE image can never start, but asking
        // the kernel to create it inside an AppContainer stalls for many
        // seconds before failing, which starves bounded discovery probes.
        // Refuse it up front (fail closed, same error class as a bad image).
        if program.extension().is_some_and(|extension| {
            extension.to_string_lossy().eq_ignore_ascii_case("exe")
                || extension.to_string_lossy().eq_ignore_ascii_case("com")
        }) {
            use std::io::Read;
            let mut magic = [0u8; 2];
            let is_pe = std::fs::File::open(&program)
                .and_then(|mut file| file.read_exact(&mut magic))
                .is_ok()
                && &magic == b"MZ";
            if !is_pe {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{} is not a valid executable image", program.display()),
                ));
            }
        }
        let appcontainer_sid = profile.sid_string().map_err(|error| {
            tracing::warn!("[sandbox] confined spawn refused: container SID unavailable: {error}");
            error
        })?;
        let pipes = make_pipes(with_stdin, &appcontainer_sid).map_err(|error| {
            tracing::warn!("[sandbox] confined spawn refused: stdio pipe setup failed for '{requested_program}': {error}");
            error
        })?;
        let stdio = (
            HANDLE(pipes.child_stdin as *mut c_void),
            HANDLE(pipes.child_stdout as *mut c_void),
            HANDLE(pipes.child_stderr as *mut c_void),
        );
        // Created suspended: the process is assigned to its Job Object before
        // its first instruction runs, so no fast child can spawn descendants
        // outside the Job. Any failure before resume kills the process and
        // fails the launch closed.
        let process = match profile.spawn_confined_with_options(
            &program,
            args,
            cwd,
            Some(stdio),
            env,
            true,
        ) {
            Ok(process) => process,
            Err(error) => {
                close_raw(pipes.child_stdin);
                close_raw(pipes.child_stdout);
                close_raw(pipes.child_stderr);
                return Err(error);
            }
        };
        close_raw(pipes.child_stdin);
        close_raw(pipes.child_stdout);
        close_raw(pipes.child_stderr);
        let job = match crate::sandbox::shell_job().and_then(|job| {
            job.assign_process_id(process.pid())?;
            Ok(job)
        }) {
            Ok(job) => job,
            Err(error) => {
                // SAFETY: the suspended process handle is owned by `process`.
                let _ = unsafe { TerminateProcess(process.handle(), 1) };
                tracing::warn!(
                    "[sandbox] confined spawn refused: pid {} could not be assigned to its Job Object before start (terminated): {error}",
                    process.pid()
                );
                return Err(io::Error::other(format!(
                    "assign confined process to its Job Object before start: {error}"
                )));
            }
        };
        if let Err(error) = process.resume() {
            let _ = job.terminate();
            tracing::warn!(
                "[sandbox] confined spawn refused: pid {} failed to resume after Job Object assignment (terminated): {error}",
                process.pid()
            );
            return Err(io::Error::other(format!(
                "resume confined process after Job Object assignment: {error}"
            )));
        }
        Ok(ConfinedPipedChild {
            job: Some(job),
            process,
            stdin: if with_stdin {
                Some(Box::new(BlockingWriter::new(pipes.parent_stdin)))
            } else {
                drop(pipes.parent_stdin);
                None
            },
            stdout: Some(Box::new(BlockingReader::new(pipes.parent_stdout))),
            stderr: Some(Box::new(BlockingReader::new(pipes.parent_stderr))),
        })
    }

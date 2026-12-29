#[allow(unused_imports)]
use super::*;


    impl AppContainerProfile {
        /// Resolve a stable, workspace-scoped profile and grant it access only
        /// to that workspace. A separate profile per root prevents a command
        /// confined for one workspace from inheriting ACLs granted to another.
        pub fn for_workspace(workspace_root: &Path) -> std::io::Result<Self> {
            let canonical_root = std::fs::canonicalize(workspace_root)
                .unwrap_or_else(|_| workspace_root.to_path_buf());
            sweep_unused_profiles_at_start();
            let hash = workspace_hash(&canonical_root);
            let mut profile = Self::ensure(
                &format!("{WORKSPACE_OWNER_PREFIX}{hash:016x}"),
                "Agent workspace sandbox",
            )?;
            // A wide grant must not expose protected locations that happen to
            // live beneath it (for example a workspace that is the user
            // profile). A deny entry cannot carve them out for an AppContainer
            // token (RightKit #887), so the root is refused before any ACE is
            // written.
            refuse_protected_secrets_within(&canonical_root).map_err(|e| {
                step_error(
                    format!("protected paths in workspace {}", canonical_root.display()),
                    e,
                )
            })?;
            profile
                .lease_path_access(&canonical_root, true)
                .map_err(|e| {
                    step_error(format!("lease workspace {}", canonical_root.display()), e)
                })?;
            profile.lease_ancestor_access(&canonical_root)?;
            // Preparation is fail-closed: without a verified alias the
            // profile-rooted cwd reproduces the drive-root fallback, so no
            // launch may proceed from it.
            profile.workspace_root = canonical_root.clone();
            profile.launch_dir = ensure_workspace_alias(&canonical_root, hash).map_err(|e| {
                step_error(
                    format!("prepare workspace alias for {}", canonical_root.display()),
                    e,
                )
            })?;
            Ok(profile)
        }

        /// Create the named profile, or adopt it if a previous run already made
        /// one. Profiles persist across runs by design, so `ALREADY_EXISTS` is a
        /// normal outcome, not a failure.
        ///
        /// SID derivation is only consulted for the explicit already-exists
        /// outcome — it is not a creation-readiness check and must not convert
        /// an arbitrary creation failure into adoption. The demonstrated
        /// concurrent-creation race (userenv surfaces varying transient
        /// HRESULTs while a racing creator finishes) is absorbed by a bounded
        /// retry whose next call lands on the ordinary create/adopt paths; an
        /// error that outlives the window propagates unchanged.
        pub fn ensure(name: &str, display_name: &str) -> std::io::Result<Self> {
            const PROFILE_CREATE_ATTEMPTS: usize = 8;
            // Claim the workspace profile before it is created or adopted, so a release in this
            // or another process sees it held and does not delete it underneath this launch.
            let profile_use = ProfileUse::claim(name);
            let wname = wide(name);
            let wdisplay = wide(display_name);
            let mut attempt = 0usize;
            let sid = loop {
                // SAFETY: both strings are NUL-terminated and outlive the
                // call; no capabilities are granted, so the container has no
                // network and no broker access until a caller opts in.
                let created = unsafe {
                    CreateAppContainerProfile(
                        PCWSTR(wname.as_ptr()),
                        PCWSTR(wdisplay.as_ptr()),
                        PCWSTR(wdisplay.as_ptr()),
                        None,
                    )
                };
                match created {
                    Ok(sid) => break sid,
                    Err(error) => match classify_create_error(error.code()) {
                        CreateDisposition::Adopt => {
                            // SAFETY: same string invariants as above.
                            break unsafe {
                                DeriveAppContainerSidFromAppContainerName(PCWSTR(wname.as_ptr()))
                            }
                            .map_err(|derive| {
                                std::io::Error::other(format!(
                                    "adopt existing AppContainer profile: {derive}"
                                ))
                            })?;
                        }
                        CreateDisposition::RetryOrFail => {
                            attempt += 1;
                            if attempt >= PROFILE_CREATE_ATTEMPTS {
                                return Err(std::io::Error::other(format!(
                                    "create AppContainer profile: {error}"
                                )));
                            }
                            std::thread::sleep(std::time::Duration::from_millis(50));
                        }
                    },
                }
            };
            let leases = std::sync::Arc::new(LeaseSet::default());
            *leases
                .profile_use
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = profile_use;
            Ok(Self {
                name: name.to_string(),
                sid,
                workspace_root: PathBuf::new(),
                launch_dir: PathBuf::new(),
                network: false,
                leases,
            })
        }

        /// Allow (or withhold) outbound network for commands launched from
        /// this profile, via the `internetClient` capability. Default off.
        pub fn with_network(mut self, allow: bool) -> Self {
            self.network = allow;
            self
        }

        pub fn network_allowed(&self) -> bool {
            self.network
        }

        /// Grant `path` to this profile for the lifetime of its commands; the
        /// grant is revoked when the last command using it ends. Replaces the
        /// former permanent ACE.
        pub(crate) fn lease_path_access(&self, path: &Path, writable: bool) -> std::io::Result<()> {
            self.lease_path_access_in(&self.leases, path, writable)
        }

        pub(crate) fn lease_path_access_in(
            &self,
            leases: &LeaseSet,
            path: &Path,
            writable: bool,
        ) -> std::io::Result<()> {
            let sid_text = self.sid_string()?;
            let key = lease_key(&sid_text, path);
            let mut items = leases
                .items
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if items
                .iter()
                .any(|lease| lease.key == key && (lease.writable || !writable))
            {
                return Ok(());
            }
            let lease = GrantLease::acquire(self.sid, &sid_text, path, writable)?;
            items.push(lease);
            Ok(())
        }

        /// Lease traverse access on every physical ancestor of `path` for this
        /// profile's SID, through RightKit's AppContainer ancestor lease with
        /// `AncestorLeasePolicy::BestEffort`: an ancestor whose DACL write is
        /// access-denied (no WRITE_DAC, e.g. under `C:\Users`) is skipped rather
        /// than failing the launch. Each skipped ancestor is logged with its
        /// Win32 error, and the deepest one is recorded as a Git ceiling for
        /// sandboxed children. Other ACL failures remain typed `AncestorAccess`
        /// errors. Stale ACEs left by crashed runs of this owner's profiles are
        /// swept first; a sweep failure is logged and does not block the launch.
        pub(crate) fn lease_ancestor_access(&self, path: &Path) -> std::io::Result<()> {
            self.lease_ancestor_access_in(&self.leases, path)
        }

        pub(crate) fn lease_ancestor_access_in(&self, leases: &LeaseSet, path: &Path) -> std::io::Result<()> {
            let sid_text = self.sid_string()?;
            let mut ancestors = leases
                .ancestors
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if ancestors.iter().any(|(leased, _)| leased.as_path() == path) {
                return Ok(());
            }
            // The sweep walks every registered profile of this owner against
            // every ancestor DACL, so its cost grows with the number of
            // profiles ever created on the machine (one per workspace). Stale
            // ACEs only come from crashed *other* processes, so one sweep per
            // ancestor chain per daemon process is sufficient; repeating it on
            // every launch stalled each child spawn for seconds and starved
            // capture/discovery/worktree requests past their client timeouts.
            let sweep_key = path.parent().unwrap_or(path).to_path_buf();
            let first_sweep = {
                static SWEPT: std::sync::OnceLock<
                    std::sync::Mutex<std::collections::HashSet<PathBuf>>,
                > = std::sync::OnceLock::new();
                SWEPT
                    .get_or_init(Default::default)
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .insert(sweep_key)
            };
            if !first_sweep {
                // already swept in this process
            } else if let Err(error) =
                sweep_stale_appcontainer_ancestor_aces_for_owner(path, WORKSPACE_OWNER_PREFIX)
            {
                tracing::warn!(
                    path = %path.display(), %error,
                    "sandbox: stale ancestor ACE sweep failed; continuing without cleanup"
                );
            }
            let lease = AppContainerAncestorLease::acquire_with(
                path,
                &sid_text,
                AncestorLeasePolicy::BestEffort,
            )
            .map_err(ancestor_io_error)?;
            let unleasable = lease.unleasable();
            for ancestor in unleasable {
                tracing::warn!(
                    path = %ancestor.path.display(),
                    win32_error = ancestor.win32_error,
                    workspace = %path.display(),
                    "sandbox: ancestor traverse lease skipped (DACL write denied); Git discovery is bounded by GIT_CEILING_DIRECTORIES"
                );
            }
            // Ancestors nearest the workspace are the deepest; Git must not reach
            // any of them, so the deepest unleasable one bounds discovery.
            if let Some(deepest) = unleasable
                .iter()
                .max_by_key(|ancestor| ancestor.path.components().count())
            {
                let ceiling = plain_path(&deepest.path);
                let mut ceilings = leases
                    .git_ceilings
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                if !ceilings.contains(&ceiling) {
                    ceilings.push(ceiling);
                }
            }
            ancestors.push((path.to_path_buf(), lease));
            Ok(())
        }

        /// Per-command extra path grant (an approved sandbox escalation).
        /// Protected locations are refused here and can never be granted.
        pub fn lease_extra_access(&self, path: &Path, writable: bool) -> std::io::Result<()> {
            self.lease_extra_access_in(&self.leases, path, writable)
        }

        pub(crate) fn lease_extra_access_in(
            &self,
            leases: &LeaseSet,
            path: &Path,
            writable: bool,
        ) -> std::io::Result<()> {
            if crate::sandbox::path_is_protected_secret(path) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!(
                        "{} is a protected location and cannot be granted",
                        path.display()
                    ),
                ));
            }
            let canonical = std::fs::canonicalize(path).map_err(|error| {
                std::io::Error::new(
                    error.kind(),
                    format!("granted path {} does not resolve: {error}", path.display()),
                )
            })?;
            if canonical.parent().is_none() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "refusing to grant a filesystem root to a sandboxed command",
                ));
            }
            refuse_protected_secrets_within(&canonical)?;
            self.lease_path_access_in(leases, &canonical, writable)?;
            self.lease_ancestor_access_in(leases, &canonical)
        }

        /// Read/execute lease on an interpreter install directory, taken once
        /// per daemon process per container SID and reused by every later
        /// launch. Granting an inheritable ACE rewrites the DACL of every
        /// existing descendant (Windows does no check-time inheritance), and
        /// so does revoking it; doing both per launch exhausted short
        /// per-command budgets. The grant is held in a process-wide table with
        /// a user refcount and removed by [`release_pinned_read_roots`]
        /// (immediately when idle, otherwise when the last launch using it
        /// ends). Same bounds as [`Self::lease_extra_access`]: read-only,
        /// protected paths refused; the caller has already restricted the
        /// root to interpreter directories.
        pub(crate) fn lease_pinned_read_root(&self, root: &Path) -> std::io::Result<()> {
            self.pin_lease(root, |set| self.lease_extra_access_in(set, root, false))
        }

        /// Shared pinned-lease plumbing: build the grants into a process-wide
        /// set once per (SID, path), then register this launch as a user.
        pub(crate) fn pin_lease(
            &self,
            path: &Path,
            make: impl FnOnce(&LeaseSet) -> std::io::Result<()>,
        ) -> std::io::Result<()> {
            let sid_text = self.sid_string()?;
            let key = lease_key(&sid_text, path);
            let ceilings = pinned_read_roots().acquire(
                &key,
                || {
                    let set = LeaseSet::default();
                    make(&set)?;
                    Ok(set)
                },
                |set| {
                    set.git_ceilings
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .clone()
                },
            )?;
            self.leases
                .pins
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .push(PinUse { key });
            let mut mine = self
                .leases
                .git_ceilings
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            for ceiling in ceilings {
                if !mine.contains(&ceiling) {
                    mine.push(ceiling);
                }
            }
            Ok(())
        }

        pub fn name(&self) -> &str {
            &self.name
        }

        /// The container SID in `S-1-15-2-…` string form, as `icacls` expects.
        pub fn sid_string(&self) -> std::io::Result<String> {
            let mut raw = PWSTR::null();
            // SAFETY: self.sid is a valid SID owned by this profile; raw is a
            // valid out-pointer freed below.
            unsafe { ConvertSidToStringSidW(self.sid, &mut raw) }
                .map_err(|error| std::io::Error::other(format!("SID to string: {error}")))?;
            // SAFETY: ConvertSidToStringSidW populated raw with a NUL-terminated
            // string allocated with LocalAlloc.
            let text = unsafe { raw.to_string() }
                .map_err(|error| std::io::Error::other(format!("SID string decode: {error}")))?;
            // SAFETY: raw came from ConvertSidToStringSidW and is freed once.
            unsafe { windows::Win32::Foundation::LocalFree(Some(HLOCAL(raw.0 as *mut _))) };
            Ok(text)
        }

        pub(crate) fn folder_path(&self) -> std::io::Result<PathBuf> {
            let sid = self.sid_string()?;
            let wsid = wide(&sid);
            let mut raw = PWSTR::null();
            // SAFETY: wsid is NUL-terminated and raw is a valid output pointer.
            let status = unsafe { GetAppContainerFolderPath(PCWSTR(wsid.as_ptr()), &mut raw) };
            if status < 0 {
                return Err(std::io::Error::other(format!(
                    "get AppContainer folder path failed: HRESULT 0x{status:08x}"
                )));
            }
            if raw.is_null() {
                return Err(std::io::Error::other(
                    "get AppContainer folder path returned a null path",
                ));
            }
            // SAFETY: successful GetAppContainerFolderPath returns a
            // NUL-terminated CoTaskMemAlloc string owned until freed below.
            let path = unsafe { raw.to_string() }
                .map(PathBuf::from)
                .map_err(|error| {
                    std::io::Error::other(format!("decode AppContainer folder path: {error}"))
                });
            // SAFETY: raw was allocated by GetAppContainerFolderPath.
            unsafe { CoTaskMemFree(raw.0 as *const c_void) };
            path
        }

        /// Grant the container read/write access beneath `path` without spawning
        /// an ACL helper process. Strict local execution permits no child
        /// processes, so AppContainer preparation must stay in-process too.
        pub fn grant_path_access(&self, path: &Path, writable: bool) -> std::io::Result<()> {
            grant_sid_path_access(path, self.sid, writable)
        }

        /// Capability-free token description: no `internetClient` means no
        /// egress, and no broker capabilities means no user-folder access.
        #[allow(dead_code)]
        pub(crate) fn security_capabilities(&self) -> SECURITY_CAPABILITIES {
            SECURITY_CAPABILITIES {
                AppContainerSid: self.sid,
                Capabilities: std::ptr::null_mut(),
                CapabilityCount: 0,
                Reserved: 0,
            }
        }

        /// The token capabilities for one launch from this profile: none by
        /// default, plus `internetClient` when the profile allows network.
        /// A network-enabled profile also takes its loopback exemption lease
        /// here (best effort; see [`update_loopback_exemption`]). The returned
        /// set owns the capability SIDs and must outlive `CreateProcessW`.
        pub(crate) fn capability_set(&self) -> std::io::Result<CapabilitySet> {
            let mut sids = OwnedSids(Vec::new());
            let mut attrs: Vec<SID_AND_ATTRIBUTES> = Vec::new();
            if self.network {
                let sid = sid_from_string(INTERNET_CLIENT_CAPABILITY_SID)
                    .map_err(|e| step_error("internetClient capability SID", e))?;
                sids.0.push(sid);
                attrs.push(SID_AND_ATTRIBUTES {
                    Sid: sid,
                    Attributes: SE_GROUP_ENABLED,
                });
                self.lease_loopback();
            }
            let mut capabilities = self.security_capabilities();
            if !attrs.is_empty() {
                capabilities.Capabilities = attrs.as_mut_ptr();
                capabilities.CapabilityCount = attrs.len() as u32;
            }
            Ok(CapabilitySet {
                _sids: sids,
                _attrs: attrs,
                capabilities,
            })
        }

        /// Take (once per profile) the loopback exemption a network-enabled
        /// container needs to reach local services. Failure is reported on
        /// stderr and never blocks the launch: external network still works,
        /// only loopback stays refused by Windows.
        pub(crate) fn lease_loopback(&self) {
            let mut held = self
                .leases
                .loopback
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if !held.is_empty() {
                return;
            }
            let sid_text = match self.sid_string() {
                Ok(text) => text,
                Err(error) => {
                    tracing::warn!("[sandbox] loopback exemption skipped (container SID): {error}");
                    return;
                }
            };
            match LoopbackLease::acquire(self.sid, &sid_text) {
                Ok(Some(lease)) => held.push(lease),
                Ok(None) => {}
                Err(error) => tracing::warn!(
                    "[sandbox] loopback exemption unavailable for {sid_text}: {error} \
                     (Windows refuses loopback for AppContainers without it; adding it needs \
                     an elevated process — external network is unaffected)"
                ),
            }
        }

        /// Keeps this profile's ACL grants (and loopback exemption) alive for
        /// a child that is not a [`ConfinedProcess`] (the ConPTY backend);
        /// the grants are revoked when the last keep-alive and profile drop.
        pub(crate) fn lease_keepalive(&self) -> std::sync::Arc<dyn std::any::Any + Send + Sync> {
            self.leases.clone()
        }

        /// Read/execute access for the image a confined launch executes.
        ///
        /// The containing directory is granted (so sibling DLLs and tool
        /// payloads resolve) when it is modest in size. A large directory —
        /// a Cargo `deps` folder, a monorepo toolchain — would turn every
        /// launch and every revoke into a DACL rewrite of each descendant,
        /// holding the process-wide ACL locks for seconds; there only the
        /// image file itself is granted.
        pub(crate) fn lease_image_access(&self, image_dir: &Path, program: &Path) -> std::io::Result<()> {
            self.lease_image_access_in(&self.leases, image_dir, program)
        }

        pub(crate) fn lease_image_access_in(
            &self,
            leases: &LeaseSet,
            image_dir: &Path,
            program: &Path,
        ) -> std::io::Result<()> {
            const IMAGE_TREE_ENTRY_BUDGET: usize = 8192;
            if tree_within_budget(image_dir, IMAGE_TREE_ENTRY_BUDGET) {
                return self.lease_path_access_in(leases, image_dir, false);
            }
            let image_file = std::fs::canonicalize(program)
                .map(|resolved| plain_path(&resolved))
                .unwrap_or_else(|_| program.to_path_buf());
            tracing::debug!(
                dir = %image_dir.display(),
                image = %image_file.display(),
                "sandbox: image directory exceeds the lease budget; granting the image file only"
            );
            self.lease_path_access_in(leases, &image_file, false)
        }

        /// Shared image ACL and environment preparation for pipe and PTY launches.
        pub(crate) fn prepare_launch(
            &self,
            program: &Path,
            cwd: &Path,
            extra_env: &[(String, String)],
        ) -> std::io::Result<Vec<u16>> {
            // Shell-backed tools can launch the host Node runtime as a child
            // (hooks, media wrappers, MCP). PATH visibility alone is insufficient:
            // version-manager installs lack ALL APPLICATION PACKAGES access.
            // Lease only the resolved runtime image directory, read/execute,
            // under the same command lifetime as the immediate image.
            let node_runtime = super::resolve_program("node.exe").ok();
            let images = std::iter::once((program.to_path_buf(), false))
                .chain(node_runtime.map(|node| (node, true)));
            for (image, is_node_runtime) in images {
                let program = image.as_path();
                // AppContainer does not inherit the caller's executable ACL. A
                // workspace-scoped profile therefore cannot launch a toolchain
                // image living outside workspace (which Windows may report as
                // ERROR_ENVVAR_NOT_FOUND/203). Grant read/execute only on image's
                // containing directory; no write or capability is added.
                let image_dir = program.parent().ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "confined program must have a containing directory",
                    )
                })?;
                // Version managers (nvm-windows, volta, scoop, ...) expose tools
                // through symlinks/junctions whose link objects the user cannot
                // re-ACL. Resolve to the real directory so the read/execute
                // grant lands on the actual image location.
                let real_image_dir = std::fs::canonicalize(image_dir)
                    .map(|resolved| plain_path(&resolved))
                    .unwrap_or_else(|_| image_dir.to_path_buf());
                let image_dir = real_image_dir.as_path();
                let system_root =
                    std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
                let system32 = Path::new(&system_root).join("System32");
                let image_dir_text = image_dir.to_string_lossy().to_ascii_lowercase();
                let system32_text = system32.to_string_lossy().to_ascii_lowercase();
                let is_system_image = image_dir_text == system32_text
                    || image_dir_text.starts_with(&(system32_text + "\\"));
                // Program Files trees already grant ALL APPLICATION PACKAGES
                // read/execute and are not writable by the user, so a per-profile
                // DACL lease there would only fail (git, node, ...).
                let under_program_files = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
                    .iter()
                    .filter_map(std::env::var_os)
                    .any(|root| {
                        let root = root.to_string_lossy().to_ascii_lowercase();
                        !root.is_empty()
                            && (image_dir_text == root
                                || image_dir_text
                                    .starts_with(&format!("{}\\", root.trim_end_matches('\\'))))
                    });
                if !is_system_image
                    && !under_program_files
                    && !app_packages_can_read_execute(image_dir)
                {
                    // The host Node runtime is the same directory on every
                    // launch: pin its grant once per process instead of
                    // rewriting (and revoking) its tree around each command.
                    let leased = refuse_protected_secrets_within(image_dir).and_then(|()| {
                        if is_node_runtime {
                            self.pin_lease(image_dir, |set| {
                                self.lease_image_access_in(set, image_dir, program)
                            })
                        } else {
                            self.lease_image_access(image_dir, program)
                        }
                    });
                    leased.map_err(|e| {
                        step_error(
                            format!(
                                "lease image dir {} (program {})",
                                image_dir.display(),
                                program.display()
                            ),
                            e,
                        )
                    })?;
                }
            }

            // Caller-requested read/execute roots (for example the install
            // directory of a resolved Python interpreter, whose standard
            // library lives beside it). Read-only, per container SID, and
            // revoked with the command's other leases. Roots that cover a
            // per-user directory are refused; a failed lease is logged and the
            // launch proceeds so the child reports the access failure itself.
            let user_dirs: Vec<PathBuf> = ["USERPROFILE", "LOCALAPPDATA", "APPDATA"]
                .iter()
                .filter_map(std::env::var_os)
                .map(PathBuf::from)
                .collect();
            for root in super::parse_sandbox_read_roots(extra_env) {
                let resolved = std::fs::canonicalize(&root)
                    .map(|resolved| plain_path(&resolved))
                    .unwrap_or_else(|_| root.clone());
                if super::read_root_is_too_broad(&resolved, &user_dirs) {
                    tracing::warn!(
                        root = %root.display(),
                        "sandbox: refused a read root that covers a per-user directory"
                    );
                    continue;
                }
                if let Err(error) = self.lease_pinned_read_root(&resolved) {
                    tracing::warn!(
                        root = %resolved.display(), %error,
                        "sandbox: could not lease a requested read root"
                    );
                }
            }

            let profile_folder = self.folder_path()?;
            let git_ceilings = self
                .leases
                .git_ceilings
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone();
            Ok(confined_environment(
                cwd,
                &profile_folder,
                extra_env,
                &git_ceilings,
            ))
        }

        /// Validate `requested` against this profile's workspace and translate
        /// it onto the launch alias. This is the single translation shared by
        /// piped and PTY confined launches.
        ///
        /// The request must resolve to an existing directory inside the
        /// canonical workspace root; `..`, symlinks, or any other spelling
        /// that escapes the root is rejected. The alias-relative result is
        /// canonicalized back to the request before it is returned — a failed
        /// validation is an error, never a different working directory.
        pub(crate) fn confined_child_cwd(&self, requested: &Path) -> std::io::Result<PathBuf> {
            if self.launch_dir.as_os_str().is_empty() || self.workspace_root.as_os_str().is_empty()
            {
                return Ok(requested.to_path_buf());
            }
            let resolved = std::fs::canonicalize(requested).map_err(|error| {
                std::io::Error::other(format!(
                    "confined working directory {} does not resolve: {error}",
                    requested.display()
                ))
            })?;
            let relative = resolved.strip_prefix(&self.workspace_root).map_err(|_| {
                std::io::Error::other(format!(
                    "confined working directory {} escapes the workspace {}",
                    requested.display(),
                    self.workspace_root.display()
                ))
            })?;
            let candidate = self.launch_dir.join(relative);
            let checked = std::fs::canonicalize(&candidate).map_err(|error| {
                std::io::Error::other(format!(
                    "confined working directory {} failed alias validation: {error}",
                    requested.display()
                ))
            })?;
            if checked != resolved {
                return Err(std::io::Error::other(format!(
                    "confined working directory {} resolved to {} through the workspace alias",
                    requested.display(),
                    checked.display()
                )));
            }
            Ok(candidate)
        }

        /// Spawn `program` inside this AppContainer.
        ///
        /// `stdio` optionally supplies inheritable stdin/stdout/stderr handles so
        /// callers can attach pipes; `None` inherits the parent's.
        pub fn spawn_confined(
            &self,
            program: &Path,
            args: &[String],
            cwd: &Path,
            stdio: Option<(HANDLE, HANDLE, HANDLE)>,
        ) -> std::io::Result<ConfinedProcess> {
            self.spawn_confined_with_env(program, args, cwd, stdio, &[])
        }

        pub fn spawn_confined_with_env(
            &self,
            program: &Path,
            args: &[String],
            cwd: &Path,
            stdio: Option<(HANDLE, HANDLE, HANDLE)>,
            extra_env: &[(String, String)],
        ) -> std::io::Result<ConfinedProcess> {
            self.spawn_confined_with_options(program, args, cwd, stdio, extra_env, false)
        }

        /// Spawn with an explicit start state. `suspended` creates the main
        /// thread suspended so the caller can assign the process to its Job
        /// Object before it executes a single instruction, then call
        /// [`ConfinedProcess::resume`].
        pub fn spawn_confined_with_options(
            &self,
            program: &Path,
            args: &[String],
            cwd: &Path,
            stdio: Option<(HANDLE, HANDLE, HANDLE)>,
            extra_env: &[(String, String)],
            suspended: bool,
        ) -> std::io::Result<ConfinedProcess> {
            // Every refusal names its step on stderr (test daemons keep it in
            // %TEMP%\host_e2e-daemon-*.log): a confined launch that
            // cannot be established is never retried unconfined.
            self.spawn_confined_inner(program, args, cwd, stdio, extra_env, suspended)
                .map_err(|error| {
                    tracing::warn!(
                        "[sandbox] confined spawn refused: container={} program={} cwd={} error={error}",
                        self.name,
                        program.display(),
                        cwd.display()
                    );
                    error
                })
        }

        pub(crate) fn spawn_confined_inner(
            &self,
            program: &Path,
            args: &[String],
            cwd: &Path,
            stdio: Option<(HANDLE, HANDLE, HANDLE)>,
            extra_env: &[(String, String)],
            suspended: bool,
        ) -> std::io::Result<ConfinedProcess> {
            let mut command_line = String::new();
            command_line.push('"');
            command_line.push_str(&program.display().to_string());
            command_line.push('"');
            // cmd's command tail is shell source, not CommandLineToArgvW argv.
            // Backslash-escaping its quotes changes paths and redirections.
            let cmd_tail = program
                .file_name()
                .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("cmd.exe"))
                && args.len() >= 2
                && args[args.len() - 2].eq_ignore_ascii_case("/c");
            if cmd_tail {
                command_line.push_str(" /D /S");
            }
            for (index, arg) in args.iter().enumerate() {
                command_line.push(' ');
                if cmd_tail && index == args.len() - 1 {
                    command_line.push('"');
                    command_line.push_str(arg);
                    command_line.push('"');
                } else {
                    append_quoted_arg(&mut command_line, arg);
                }
            }
            let mut wcommand = wide(&command_line);
            let wprogram = wide(&program.display().to_string());
            let child_cwd = self
                .confined_child_cwd(cwd)
                .map_err(|e| step_error("validate confined working directory", e))?;
            let wcwd = wide(&child_cwd.display().to_string());
            let environment = self
                .prepare_launch(program, &child_cwd, extra_env)
                .map_err(|e| step_error("prepare confined launch", e))?;
            let inherited_handles = stdio
                .as_ref()
                .map(|&(stdin, stdout, stderr)| [stdin, stdout, stderr]);

            let mut startup = STARTUPINFOEXW::default();
            startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;

            // Size, then populate an attribute list holding the AppContainer's
            // SECURITY_CAPABILITIES and, for piped stdio, an explicit handle list.
            let mut size: usize = 0;
            // SAFETY: the first call intentionally fails to report the size.
            let _ = unsafe {
                InitializeProcThreadAttributeList(
                    None,
                    if inherited_handles.is_some() { 2 } else { 1 },
                    None,
                    &mut size,
                )
            };
            let mut buffer = vec![0u8; size];
            let attribute_list = LPPROC_THREAD_ATTRIBUTE_LIST(buffer.as_mut_ptr() as _);
            // SAFETY: buffer is `size` bytes as reported above and outlives the
            // CreateProcessW call below.
            unsafe {
                InitializeProcThreadAttributeList(
                    Some(attribute_list),
                    if inherited_handles.is_some() { 2 } else { 1 },
                    None,
                    &mut size,
                )
                .map_err(|error| std::io::Error::other(format!("init attribute list: {error}")))?;
            }
            // Outbound network is a capability, not a filter: the token either
            // carries `internetClient` or the container has no egress at all.
            // `capability_set` owns the capability SIDs and must outlive
            // CreateProcessW.
            let capability_set = match self.capability_set() {
                Ok(set) => set,
                Err(error) => {
                    // SAFETY: the list was initialized above.
                    unsafe { DeleteProcThreadAttributeList(attribute_list) };
                    return Err(error);
                }
            };
            let capabilities = capability_set.security_capabilities();
            // SAFETY: capabilities (and the SIDs it references) outlive the
            // CreateProcessW call; the size matches the struct we pass.
            let update = unsafe {
                UpdateProcThreadAttribute(
                    attribute_list,
                    0,
                    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                    Some(&capabilities as *const _ as *const _),
                    std::mem::size_of::<SECURITY_CAPABILITIES>(),
                    None,
                    None,
                )
            };
            if let Err(error) = update {
                // SAFETY: the list was initialized above.
                unsafe { DeleteProcThreadAttributeList(attribute_list) };
                return Err(std::io::Error::other(format!(
                    "set AppContainer attribute: {error}"
                )));
            }
            if let Some(handles) = inherited_handles.as_ref() {
                // SAFETY: handles remain valid and inheritable through
                // CreateProcessW; the attribute list only borrows this array.
                if let Err(error) = unsafe {
                    UpdateProcThreadAttribute(
                        attribute_list,
                        0,
                        PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                        Some(handles.as_ptr().cast()),
                        std::mem::size_of_val(handles),
                        None,
                        None,
                    )
                } {
                    // SAFETY: the list was initialized above.
                    unsafe { DeleteProcThreadAttributeList(attribute_list) };
                    return Err(std::io::Error::other(format!(
                        "set inherited handle list: {error}"
                    )));
                }
            }
            startup.lpAttributeList = attribute_list;

            let inherit = stdio.is_some();
            if let Some((stdin, stdout, stderr)) = stdio {
                startup.StartupInfo.dwFlags = STARTUPINFOW_FLAGS(STARTF_USESTDHANDLES.0);
                startup.StartupInfo.hStdInput = stdin;
                startup.StartupInfo.hStdOutput = stdout;
                startup.StartupInfo.hStdError = stderr;
            }

            let mut info = PROCESS_INFORMATION::default();
            // SAFETY: command line and cwd are NUL-terminated and mutable as
            // CreateProcessW requires; startup/info are valid out-params.
            let spawned = unsafe {
                CreateProcessW(
                    PCWSTR(wprogram.as_ptr()),
                    Some(PWSTR(wcommand.as_mut_ptr())),
                    None,
                    None,
                    inherit,
                    // Piped children must not share the host console: attached to
                    // the TUI's ConPTY, PowerShell startup repaints/clears the
                    // user's screen mid-command. A private hidden console keeps
                    // the pipes as the only output channel.
                    EXTENDED_STARTUPINFO_PRESENT
                        | CREATE_UNICODE_ENVIRONMENT
                        // Always hidden: without a parent console (detached
                        // daemon) a console child would otherwise open a window.
                        | CREATE_NO_WINDOW
                        | (if suspended { CREATE_SUSPENDED } else { Default::default() }),
                    Some(environment.as_ptr().cast()),
                    PCWSTR(wcwd.as_ptr()),
                    &startup.StartupInfo,
                    &mut info,
                )
            };
            // SAFETY: the list was initialized above and is no longer needed.
            unsafe { DeleteProcThreadAttributeList(attribute_list) };
            spawned.map_err(|error| {
                std::io::Error::other(format!(
                    "CreateProcessW in AppContainer {}: {error}",
                    self.name
                ))
            })?;
            drop(capability_set);
            Ok(ConfinedProcess {
                process: info.hProcess,
                thread: info.hThread,
                pid: info.dwProcessId,
                _leases: self.leases.clone(),
            })
        }
    }

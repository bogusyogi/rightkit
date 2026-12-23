use super::*;

/// WS-3 two-phase split: the fetch-pool stage runs yt-dlp / file
/// normalization and persists user-facing media; the compute stage runs
/// trim→ASR→output on the single transcription worker. `process_audio`
/// remains the fused path for `process()` callers (article fallback, tests,
/// the social/X pass-through).
pub(super) fn process_audio(
    sink: &dyn EventSink,
    settings: &Settings,
    auth: &AuthStateSnapshot,
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    cancel_token: &AtomicBool,
) -> Result<(), ExtractionError> {
    match fetch_audio_media(sink, settings, auth, entitlements, job, cancel_token)? {
        AudioFetch::Terminal => Ok(()),
        AudioFetch::Prepared(artifact) => {
            compute_audio_transcript(sink, settings, entitlements, job, artifact, cancel_token)
        }
    }
}

pub(super) enum AudioFetch {
    /// Download-only job — media + history already written; nothing for the
    /// compute worker.
    Terminal,
    /// Transcribe job ready for the compute worker; the durable record lets
    /// a restart resume straight into ASR.
    Prepared(rightkit_ingest_protocol::PreparedArtifact),
}

pub(super) fn fetch_audio_media(
    sink: &dyn EventSink,
    settings: &Settings,
    auth: &AuthStateSnapshot,
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    cancel_token: &AtomicBool,
) -> Result<AudioFetch, ExtractionError> {
    let id = &job.id;
    reject_images_for_media(job, &rightkit_ingest_protocol::host::host().text.fetch)?;
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }
    if settings.output_dir.trim().is_empty() {
        return Err(ExtractionError::other(
            crate::text().jobs.audio_needs_output_folder,
        ));
    }

    let is_local = matches!(job.kind, Kind::LocalFile);
    guard_remote_audio_input(&EnginePublicWeb, is_local, &job.input)
        .map_err(ExtractionError::other)?;
    let out_dir = PathBuf::from(&settings.output_dir);
    // WS-6: attach jobs re-transcribe media a previous download already
    // saved. First, mirror the shell's Pro gate engine-side — headless CLI
    // submissions bypass the shell entirely. Second, the early target check:
    // a delete that landed between submit and job start stops the attempt
    // before it burns ASR time. The completion path re-checks under the
    // history lifecycle lock, which is the authoritative race window.
    if let Some(target_id) = job.attach_to.as_deref() {
        if !entitlements.combined_media {
            return Err(ExtractionError::other(
                rightkit_ingest_protocol::host::host()
                    .text
                    .transcribe_saved_needs_pro,
            ));
        }
        if !crate::history::attach_target_exists(&out_dir, target_id) {
            return Err(ExtractionError::cancelled());
        }
    }
    let work = out_dir.join("_work").join(id);
    std::fs::create_dir_all(&work).map_err(|e| ExtractionError::other(e.to_string()))?;
    // Scratch space must not leak on error/cancel paths — only a successful
    // run with keep_media set retains it (disarmed below).
    let work_guard = WorkDirGuard(work.clone());

    emit(
        sink,
        id,
        Stage::Downloading,
        10,
        Some(if is_local {
            crate::text().jobs.stage_reading_file
        } else {
            crate::text().jobs.stage_downloading
        }),
        EmitOpts::default(),
    );

    let tools = Tools {
        ffmpeg: ffmpeg_path(),
        deno: deno_path(),
        ytdlp_cmd: default_ytdlp_cmd(),
    };
    // Prefer the signed-in Instagram profile (yt-dlp reads it natively via
    // --cookies-from-browser); fall back to a manual/exported Netscape file.
    // Only use the profile when its cookie store actually exists on disk. The
    // `<kind>:` keyword matches the browser that signed in (recorded by the
    // shell in its marker file), defaulting to chrome.
    //
    // Instagram credentials are scoped to Instagram jobs: sending the IG
    // session cookie/profile to unrelated sites both leaks the user's login
    // state to third-party hosts and changes the response those sites return.
    let instagram_job = is_instagram_job(&job.kind);
    // Signed-in sources are a Pro surface: on Free, no cookies are applied at
    // all — not the profile session, not the exported file, not the manual
    // cookies_path setting. Anonymous fetch paths still work.
    let cookies_allowed = entitlements.source_auth;
    // An in-app sign-in (macOS) exports the session to `auth/instagram_cookies.txt`;
    // when that file exists it is the single source, so the external Chrome profile
    // is not consulted for Instagram.
    let in_app_export =
        instagram_job && cookies_allowed && auth_cookies_path(auth, settings).is_some();
    let cookies_from_browser = if instagram_job && cookies_allowed && !in_app_export {
        instagram_profile_dir(auth)
            .filter(|dir| dir.join("Default").join("Network").join("Cookies").exists())
            .map(|dir| {
                let kind = std::fs::read_to_string(
                    dir.join(rightkit_ingest_protocol::host::host().browser_marker),
                )
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "chrome".to_string());
                format!("{kind}:{}", dir.display())
            })
    } else {
        None
    };
    let opts = FetchOpts {
        is_local,
        cookies: if cookies_from_browser.is_some() {
            None
        } else if instagram_job && cookies_allowed {
            auth_cookies_path(auth, settings)
        } else if cookies_allowed {
            // Only the user-configured global cookies file applies to
            // non-Instagram jobs; the exported IG session does not.
            settings.cookies_path.as_ref().map(PathBuf::from)
        } else {
            None
        },
        cookies_from_browser,
        work_dir: work.clone(),
    };
    let plan = FetchPlan::from_media_spec(job.media);
    if is_local && !matches!(plan.download, MediaDownload::None) {
        return Err(ExtractionError::unsupported(
            job.kind,
            &rightkit_ingest_protocol::host::host().text.fetch,
        ));
    }
    if !is_local {
        tracing::info!(
            target: "rightkit_ingest_engine::extraction::audio",
            job_id = %id,
            cookie_source = %match (&opts.cookies_from_browser, &opts.cookies) {
                (Some(spec), _) => format!("browser-profile ({spec})"),
                (None, Some(p)) => format!("netscape-file ({})", p.display()),
                (None, None) => "none".to_string(),
            },
            "cookie source"
        );
    }
    let fetch = fetch_media_cancelable(
        &job.input,
        &opts,
        &tools,
        &plan,
        &crate::text().fetch,
        |_stage, pct, msg| {
            let stage_pct = 10 + (pct as u32 * 39 / 100) as u8;
            emit(
                sink,
                id,
                Stage::Downloading,
                stage_pct,
                Some(msg),
                EmitOpts::default(),
            );
        },
        || cancel_token.load(Ordering::SeqCst),
    )
    .map_err(|e| audio_error_for_job(e, job))?;
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }

    // Staged only: nothing reaches the output folder until `publish_staged_media`
    // below, after every other fallible fetch step has succeeded.
    let staged_media = if matches!(plan.download, MediaDownload::None) {
        None
    } else {
        let source = fetch
            .media_path
            .as_deref()
            .ok_or_else(|| ExtractionError::other(crate::text().jobs.download_without_media))?;
        Some(stage_downloaded_media(
            &crate::history::history_settings(settings).media_download_dir(&out_dir),
            source,
            job,
            &file_stem(job, fetch.title.as_deref()),
            plan,
            &tools.ffmpeg,
        )?)
    };

    if !plan.needs_wav {
        emit(
            sink,
            id,
            Stage::Writing,
            95,
            Some(crate::text().jobs.stage_saving_download),
            EmitOpts::default(),
        );
        let staged = staged_media
            .as_ref()
            .ok_or_else(|| ExtractionError::other(crate::text().jobs.download_not_kept))?;
        let published = publish_staged_media(staged, &job.id)?;
        // History is the final step. Only a cancel rolls the media back; other
        // history failures keep today's behaviour (media stays, error returned).
        match persist_media_history(
            &out_dir,
            job,
            fetch.title.as_deref(),
            fetch.duration_s,
            &staged.media,
        ) {
            Ok(()) => published.commit(),
            Err(err) if matches!(err.error_kind, ErrorKind::Cancelled) => {
                published.rollback();
                return Err(err);
            }
            Err(err) => {
                published.commit();
                return Err(err);
            }
        }
        if settings.keep_media {
            work_guard.disarm();
        }
        return Ok(AudioFetch::Terminal);
    }

    // Hand the compute worker a durable record of the fetch stage. The wav
    // is hashed now (fetch thread) rather than on the resume path, so a
    // restart only pays a metadata read before validating. Paths are
    // canonicalized — a relative `output_dir` would otherwise resolve
    // against whatever CWD the restarted engine happens to have.
    let wav_path = fetch
        .wav_path
        .as_deref()
        .ok_or_else(|| ExtractionError::other(crate::text().jobs.no_speech_audio))?
        .to_path_buf();
    let canonical =
        |p: &Path| rightkit_fs::plain::canonicalize_plain(p).unwrap_or_else(|_| p.to_path_buf());
    let wav_bytes = std::fs::metadata(&wav_path)
        .map_err(|e| ExtractionError::other(format!("inspect fetched wav: {e}")))?
        .len();
    let wav_sha256 = rightkit_fs::digest::sha256_file(&wav_path)
        .map_err(|e| ExtractionError::other(format!("hash fetched wav: {e}")))?;
    // Media is published after every fallible step above; the compute stage
    // owns it (and its history row) from here.
    let persisted_media = match staged_media {
        Some(staged) => {
            publish_staged_media(&staged, &job.id)?.commit();
            Some(staged.media)
        }
        None => None,
    };
    let artifact = rightkit_ingest_protocol::PreparedArtifact {
        path: path_to_string(&canonical(&wav_path)),
        bytes: wav_bytes,
        sha256: wav_sha256,
        work_dir: path_to_string(&canonical(&work)),
        media_path: persisted_media
            .as_ref()
            .map(|m| path_to_string(&canonical(&m.path))),
        media_meta: persisted_media.as_ref().map(|m| m.meta.clone()),
        media_action: persisted_media.as_ref().map(|m| m.action.clone()),
        title: fetch.title.clone(),
        duration_s: fetch.duration_s,
    };
    // The compute worker owns scratch cleanup from here — disarm so the
    // fetch drop doesn't delete the prepared wav under it.
    work_guard.disarm();
    Ok(AudioFetch::Prepared(artifact))
}

/// Compute stage (WS-3): trim→ASR→outputs on the single transcription
/// worker. Rebuilds plan/tools from the job + settings so a restarted
/// engine resumes identically.
pub(super) fn compute_audio_transcript(
    sink: &dyn EventSink,
    settings: &Settings,
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    artifact: rightkit_ingest_protocol::PreparedArtifact,
    cancel_token: &AtomicBool,
) -> Result<(), ExtractionError> {
    let id = &job.id;
    let out_dir = PathBuf::from(&settings.output_dir);
    let tools = Tools {
        ffmpeg: ffmpeg_path(),
        deno: deno_path(),
        ytdlp_cmd: default_ytdlp_cmd(),
    };
    // The prepared artifact owns the scratch dir now — clean it on any
    // error/cancel; disarm on success when keep_media asks to retain it.
    let work_guard = WorkDirGuard(PathBuf::from(&artifact.work_dir));
    let fetch_title = artifact.title.clone();
    let fetch_duration_s = artifact.duration_s;
    let persisted_media = match (
        &artifact.media_path,
        &artifact.media_meta,
        &artifact.media_action,
    ) {
        (Some(path), Some(meta), Some(action)) => Some(PersistedMedia {
            path: PathBuf::from(path),
            meta: meta.clone(),
            action: action.clone(),
        }),
        _ => None,
    };

    // Free tier: cap transcription at `max_transcript_seconds` by trimming
    // the normalized WAV before ASR. Media persistence above already kept
    // the full source; only the transcript stops at the cap. URL jobs carry
    // `duration_s` from yt-dlp; local files are probed with ffmpeg.
    let mut wav_path = PathBuf::from(&artifact.path);
    let mut truncated_at_s = None;
    if let Some(cap_s) = entitlements.max_transcript_seconds {
        let source_duration_s = artifact
            .duration_s
            .or_else(|| probe_media_duration_s(&tools.ffmpeg, &wav_path));
        if source_duration_s.is_some_and(|d| d > f64::from(cap_s)) {
            let capped = PathBuf::from(&artifact.work_dir).join("capped.wav");
            trim_wav_to_seconds(&tools.ffmpeg, &wav_path, &capped, f64::from(cap_s))?;
            wav_path = capped;
            truncated_at_s = Some(f64::from(cap_s));
        }
    }

    emit(
        sink,
        id,
        Stage::Transcribing,
        60,
        Some(crate::text().jobs.stage_transcribing),
        EmitOpts::default(),
    );
    // Speech runs only in HeardRight; with no service the job fails with the host's `speech_unavailable`.
    let out = crate::asr::transcribe(wav_path.as_path(), cancel_token, &|pct, msg| {
        emit(
            sink,
            id,
            Stage::Transcribing,
            pct,
            Some(msg),
            EmitOpts::default(),
        );
    })
    .map_err(ExtractionError::other)?;
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }

    emit(
        sink,
        id,
        Stage::Writing,
        90,
        Some(crate::text().jobs.stage_saving),
        EmitOpts::default(),
    );
    write_asr_outputs(
        &out_dir,
        job,
        fetch_title.as_deref(),
        fetch_duration_s,
        &out,
        entitlements,
        truncated_at_s,
    )?;
    if let Some(media) = persisted_media.as_ref() {
        persist_media_history(
            &out_dir,
            job,
            fetch_title.as_deref(),
            fetch_duration_s,
            media,
        )?;
    }
    if settings.keep_media {
        work_guard.disarm();
    }
    Ok(())
}

/// Files this run placed in the output folder, with the backup of any file it
/// replaced. Rollback touches only these; nothing else is ever deleted.
struct PublishedMedia {
    placed: Vec<(PathBuf, Option<PathBuf>)>,
}

impl PublishedMedia {
    fn commit(self) {
        for (_, backup) in self.placed {
            if let Some(backup) = backup {
                let _ = std::fs::remove_file(backup);
            }
        }
    }

    fn rollback(self) {
        for (destination, backup) in self.placed.into_iter().rev() {
            let _ = std::fs::remove_file(&destination);
            if let Some(backup) = backup {
                restore_backup(&backup, &destination);
            }
        }
    }
}

/// Puts back the file a failed run had moved aside.
fn restore_backup(backup: &Path, destination: &Path) {
    if let Err(error) = rightkit_fs::publish_replacing(backup, destination) {
        tracing::error!(
            target: "rightkit_ingest_engine::extraction",
            backup = %backup.display(), %error,
            "the replaced file could not be put back"
        );
    }
}

/// Windows `ERROR_SHARING_VIOLATION` and `ERROR_LOCK_VIOLATION`: the file is
/// open in another process. Compared by number so no `cfg` is needed; no other
/// platform produces these codes from a rename.
const WINDOWS_ERROR_SHARING_VIOLATION: i32 = 32;
const WINDOWS_ERROR_LOCK_VIOLATION: i32 = 33;

/// A rename refused because the file is held open elsewhere.
fn is_file_in_use_error(error: &std::io::Error) -> bool {
    // Windows only: elsewhere these raw codes mean other things and a denied
    // rename is a real permission problem, reported as such.
    cfg!(windows)
        && (error.kind() == std::io::ErrorKind::PermissionDenied
            || matches!(
                error.raw_os_error(),
                Some(WINDOWS_ERROR_SHARING_VIOLATION | WINDOWS_ERROR_LOCK_VIOLATION)
            ))
}

fn discard_staged(tmps: &[(PathBuf, PathBuf)]) {
    for (tmp, _) in tmps {
        let _ = std::fs::remove_file(tmp);
    }
}

/// Publish last and atomically per file: copy/move into hidden `.part` names
/// beside the destinations, then gate-check and rename into place, backing up
/// any file being replaced. A closed gate rolls back what this run placed.
/// The gap between the last gate check and each rename is not lockable; it is
/// kept to a single rename, as in the compute-stage writers.
fn publish_staged_media(
    staged: &StagedMedia,
    job_id: &str,
) -> Result<PublishedMedia, ExtractionError> {
    let mut tmps: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (source, destination) in &staged.items {
        if persist_gate_closed() {
            discard_staged(&tmps);
            return Err(ExtractionError::cancelled());
        }
        let dir = destination.parent().unwrap_or_else(|| Path::new("."));
        let name = destination
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let tmp = dir.join(format!(".{name}.{job_id}.part"));
        let staged_ok = std::fs::create_dir_all(dir)
            .map_err(|e| ExtractionError::other(e.to_string()))
            .and_then(
                |()| match rightkit_fs::atomic::rename_exclusive(source, &tmp) {
                    Ok(()) => Ok(()),
                    Err(e) if e.target_replaced() || !source.exists() => Err(
                        ExtractionError::other(format!("save downloaded media: {e}")),
                    ),
                    Err(_) => {
                        rightkit_fs::verified::copy_verified(
                            source,
                            &tmp,
                            rightkit_fs::atomic::AtomicWriteOptions::default(),
                            None,
                        )
                        .map_err(|e| {
                            ExtractionError::other(format!("save downloaded media: {e}"))
                        })?;
                        std::fs::remove_file(source).map_err(|e| {
                            ExtractionError::other(format!("clean downloaded media: {e}"))
                        })
                    }
                },
            );
        tmps.push((tmp, destination.clone()));
        if let Err(err) = staged_ok {
            discard_staged(&tmps);
            return Err(err);
        }
    }
    let mut published = PublishedMedia { placed: Vec::new() };
    for (index, (tmp, destination)) in tmps.iter().enumerate() {
        if persist_gate_closed() {
            discard_staged(&tmps[index..]);
            published.rollback();
            return Err(ExtractionError::cancelled());
        }
        let backup = if destination.exists() {
            let name = destination
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let backup = destination.with_file_name(format!(".{name}.{job_id}.bak"));
            if let Err(e) = rightkit_fs::publish_file(destination, &backup) {
                discard_staged(&tmps[index..]);
                published.rollback();
                if matches!(&e, rightkit_fs::FsError::Io { source, .. } if is_file_in_use_error(source))
                {
                    return Err(ExtractionError::other(
                        rightkit_ingest_protocol::host::host()
                            .text
                            .existing_file_in_use,
                    ));
                }
                return Err(ExtractionError::other(format!(
                    "save downloaded media: {e}"
                )));
            }
            Some(backup)
        } else {
            None
        };
        if let Err(e) = rightkit_fs::publish_replacing(tmp, destination) {
            if let Some(backup) = &backup {
                restore_backup(backup, destination);
            }
            discard_staged(&tmps[index..]);
            published.rollback();
            return Err(ExtractionError::other(format!(
                "save downloaded media: {e}"
            )));
        }
        published.placed.push((destination.clone(), backup));
    }
    Ok(published)
}

fn persist_media_history(
    out_dir: &Path,
    job: &JobInfo,
    title: Option<&str>,
    duration_s: Option<f64>,
    media: &PersistedMedia,
) -> Result<(), ExtractionError> {
    // Removed or cancelled while computing: no media-only history row either.
    if persist_gate_closed() {
        return Err(ExtractionError::cancelled());
    }
    let shared = crate::history::shared_store(&out_dir.join("history.db"))
        .map_err(|e| ExtractionError::other(format!("open history for download: {e}")))?;
    let store = shared.lock();
    let mut record = store
        .get(&job.id)
        .map_err(|e| ExtractionError::other(format!("read download history: {e}")))?
        .unwrap_or_else(|| HistoryRecord {
            id: job.id.clone(),
            url: job.input.clone(),
            kind: job.kind.as_str().to_string(),
            title: title.map(|value| value.chars().take(80).collect()),
            lang: None,
            duration_s,
            created_at: now_epoch_secs().to_string(),
            txt_path: None,
            md_path: None,
            srt_path: None,
            slide_dir: None,
            tags: None,
            snippet: None,
            media_path: None,
            media_meta: None,
            media_action: None,
            srt_text: None,
            truncated_at_s: None,
        });
    record.media_path = Some(path_to_string(&media.path));
    record.media_meta = Some(media.meta.clone());
    record.media_action = Some(media.action.clone());
    // Re-check immediately before the write; history must stay the last step.
    if persist_gate_closed() {
        return Err(ExtractionError::cancelled());
    }
    let saved = store
        .upsert(&record)
        .map_err(|e| ExtractionError::other(format!("save download history: {e}")));
    saved
}

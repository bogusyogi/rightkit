//! Drive handlers of the workspace group (split out to keep the file under budget).

use super::*;

req!(DriveList { folder_id: Option<String>, query: Option<String>, page_token: Option<String>, shelf: Option<String>, mime_filter: Option<String> });

pub(super) fn list_drive_files(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(LIST_DRIVE_FILES, ctx, params, |ctx, p: DriveList| {
        let (c, s, r) = workspace_creds(ctx, &p.account_id)?;
        block_on(crate::drive::list_files(
            &c,
            &s,
            &r,
            p.folder_id.as_deref(),
            p.query.as_deref(),
            p.page_token.as_deref(),
            p.shelf.as_deref(),
            p.mime_filter.as_deref(),
        ))
    })
}

pub(super) fn drive_storage_quota(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(DRIVE_STORAGE_QUOTA, ctx, params, |ctx, p: Acct| {
        let (c, s, r) = workspace_creds(ctx, &p.account_id)?;
        block_on(crate::drive::storage_quota(&c, &s, &r))
    })
}

req!(DriveFileRef {
    file_id: String,
    mime_type: String,
    filename: String
});

pub(super) fn drive_download(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(DRIVE_DOWNLOAD, ctx, params, |ctx, p: DriveFileRef| {
        let (c, s, r) = workspace_creds(ctx, &p.account_id)?;
        let bytes = block_on(crate::drive::download_file(
            &c,
            &s,
            &r,
            &p.file_id,
            &p.mime_type,
        ))?;
        crate::engine_api::attachments::save_download(
            &p.filename,
            "drive_file",
            &bytes,
            "save drive file",
        )
    })
}

const MAX_DRIVE_ATTACH_BYTES: u64 = 20 * 1024 * 1024;

/// The stored size of a binary Drive file (the API sends it as a string).
async fn drive_file_size(
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
    file_id: &str,
) -> Result<u64, String> {
    #[derive(Deserialize)]
    struct Meta {
        size: String,
    }
    let google = crate::google::Google::new(
        client_id.to_string(),
        client_secret.to_string(),
        refresh_token.to_string(),
    );
    let url = format!(
        "https://www.googleapis.com/drive/v3/files/{}",
        rightkit_http::percent_encode_component(file_id)
    );
    let meta: Meta = google
        .get_json(
            &url,
            &[
                ("fields", "size".to_string()),
                ("supportsAllDrives", "true".to_string()),
            ],
        )
        .await
        .map_err(String::from)?;
    meta.size
        .parse()
        .map_err(|e| format!("drive file size: {e}"))
}

pub(super) fn drive_attach_file(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(DRIVE_ATTACH_FILE, ctx, params, |ctx, p: DriveFileRef| {
        let (c, s, r) = workspace_creds(ctx, &p.account_id)?;
        let (filename, attachment_mime) =
            crate::drive::attachment_name_and_mime(&p.filename, &p.mime_type);
        let too_large = || format!("{filename} is too large (max 20 MB).");
        // Refuse from the stored size before downloading. Google-native files
        // have none; their export is capped by Google.
        if !p.mime_type.starts_with("application/vnd.google-apps")
            && block_on(drive_file_size(&c, &s, &r, &p.file_id))? > MAX_DRIVE_ATTACH_BYTES
        {
            return Err(too_large());
        }
        let bytes = block_on(crate::drive::download_file(
            &c,
            &s,
            &r,
            &p.file_id,
            &p.mime_type,
        ))?;
        if bytes.len() as u64 > MAX_DRIVE_ATTACH_BYTES {
            return Err(too_large());
        }
        Ok(crate::gmail::OutgoingAttachment {
            filename,
            mime_type: attachment_mime,
            data_b64: rightkit_crypto::base64_encode(&bytes),
        })
    })
}

req!(DriveUpload { filename: String, mime_type: String, data_b64: String, parent_id: Option<String> });

pub(super) fn drive_upload(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(DRIVE_UPLOAD, ctx, params, |ctx, p: DriveUpload| {
        need(&p.filename, "file needs a name")?;
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "drive_upload", &p.account_id)?;
        let mime = if p.mime_type.trim().is_empty() {
            "application/octet-stream"
        } else {
            p.mime_type.trim()
        };
        let data =
            rightkit_crypto::base64_decode(&p.data_b64).map_err(|e| format!("upload data: {e}"))?;
        block_on(crate::drive::upload_file(
            &c,
            &s,
            &r,
            p.filename.trim(),
            mime,
            data,
            p.parent_id.as_deref(),
        ))
    })
}

req!(DriveFolder { name: String, parent_id: Option<String> });

pub(super) fn drive_create_folder(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(DRIVE_CREATE_FOLDER, ctx, params, |ctx, p: DriveFolder| {
        need(&p.name, "folder needs a name")?;
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "drive_create_folder", &p.account_id)?;
        block_on(crate::drive::create_folder(
            &c,
            &s,
            &r,
            p.name.trim(),
            p.parent_id.as_deref(),
        ))
    })
}

req!(DriveRename {
    file_id: String,
    new_name: String
});

pub(super) fn drive_rename(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(DRIVE_RENAME, ctx, params, |ctx, p: DriveRename| {
        need(&p.new_name, "name cannot be empty")?;
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "drive_rename", &p.account_id)?;
        block_on(crate::drive::rename_file(
            &c,
            &s,
            &r,
            &p.file_id,
            p.new_name.trim(),
        ))
    })
}

req!(DriveMove { file_id: String, new_parent: String, old_parent: Option<String> });

pub(super) fn drive_move(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(DRIVE_MOVE, ctx, params, |ctx, p: DriveMove| {
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "drive_move", &p.account_id)?;
        block_on(crate::drive::move_file(
            &c,
            &s,
            &r,
            &p.file_id,
            &p.new_parent,
            p.old_parent.as_deref(),
        ))
    })
}

req!(DriveFileOnly { file_id: String });

pub(super) fn drive_trash(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(DRIVE_TRASH, ctx, params, |ctx, p: DriveFileOnly| {
        let (c, s, r) = guard_and_creds(ctx, ReversibleMutation, "drive_trash", &p.account_id)?;
        block_on(crate::drive::trash_file(&c, &s, &r, &p.file_id))
    })
}

req!(DriveShare {
    file_id: String,
    email: String,
    role: String
});

pub(super) fn drive_share(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(DRIVE_SHARE, ctx, params, |ctx, p: DriveShare| {
        need(&p.email, "an email address is required to share")?;
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "drive_share", &p.account_id)?;
        block_on(crate::drive::share_file(
            &c,
            &s,
            &r,
            &p.file_id,
            p.email.trim(),
            &p.role,
        ))
    })
}

pub(super) fn drive_list_permissions(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(
        DRIVE_LIST_PERMISSIONS,
        ctx,
        params,
        |ctx, p: DriveFileOnly| {
            let (c, s, r) = workspace_creds(ctx, &p.account_id)?;
            block_on(crate::drive::list_permissions(&c, &s, &r, &p.file_id))
        },
    )
}

req!(DriveRevoke {
    file_id: String,
    permission_id: String
});

pub(super) fn drive_revoke_permission(
    ctx: &EngineCtx,
    params: Value,
) -> Result<Value, EngineError> {
    run(
        DRIVE_REVOKE_PERMISSION,
        ctx,
        params,
        |ctx, p: DriveRevoke| {
            let (c, s, r) = guard_and_creds(
                ctx,
                ReversibleMutation,
                "drive_revoke_permission",
                &p.account_id,
            )?;
            block_on(crate::drive::revoke_permission(
                &c,
                &s,
                &r,
                &p.file_id,
                &p.permission_id,
            ))
        },
    )
}

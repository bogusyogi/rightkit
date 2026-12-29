use super::*;

pub(super) async fn list_skills_handler(
    State(state): State<DaemonState>,
) -> Json<serde_json::Value> {
    let skills = discover_skill_items(&state.skill_dirs);
    Json(serde_json::json!({
        "skillDirs": state.skill_dirs.iter().map(|dir| dir.display().to_string()).collect::<Vec<_>>(),
        "skills": skills.iter().map(skill_item_json).collect::<Vec<_>>(),
    }))
}

pub(super) async fn read_skill_handler(
    State(state): State<DaemonState>,
    Path(slug): Path<String>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let slug = normalize_skill_slug(&slug).ok_or(StatusCode::BAD_REQUEST)?;
    let (item, content) = find_skill_item(&state.skill_dirs, &slug).ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(skill_with_content_json(&item, &content)))
}

pub(super) async fn save_skill_handler(
    State(state): State<DaemonState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    Json(body): Json<SaveSkillRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    let slug = normalize_skill_slug(&slug).ok_or(StatusCode::BAD_REQUEST)?;
    if body.content.trim().is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let _changes = lock_skill_changes(&state.skill_dirs)?;
    let (item, current) = find_skill_item(&state.skill_dirs, &slug).ok_or(StatusCode::NOT_FOUND)?;
    ensure_skill_path_is_managed(&state.skill_dirs, &item.path)?;
    let fingerprint = rightkit_fs::digest::sha256_bytes(current.as_bytes());
    if !fingerprint.eq_ignore_ascii_case(body.expected_fingerprint.trim()) {
        let mut newer = skill_with_content_json(&item, &current);
        newer["error"] = json!("the skill changed on disk since it was read");
        return Ok((StatusCode::CONFLICT, Json(newer)));
    }
    let content = if let Some(enabled) = body.enabled {
        set_skill_enabled_in_content(&body.content, enabled)
    } else {
        body.content
    };
    let (item, content) = write_changed_skill(&state.skill_dirs, &item, &current, &content)?;
    let mut saved = skill_with_content_json(&item, &content);
    saved["saved"] = json!(true);
    Ok((StatusCode::OK, Json(saved)))
}

pub(super) async fn delete_skill_handler(
    State(state): State<DaemonState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    let slug = normalize_skill_slug(&slug).ok_or(StatusCode::BAD_REQUEST)?;
    let _changes = lock_skill_changes(&state.skill_dirs)?;
    let (item, _) = find_skill_item(&state.skill_dirs, &slug).ok_or(StatusCode::NOT_FOUND)?;
    ensure_skill_path_is_managed(&state.skill_dirs, &item.path)?;
    // First, so that a failure leaves the user's own text. Without it the product's would come back.
    hide_bundled_skill(&state.skill_dirs, &slug).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if is_bundled_skills_dir(&item.directory) {
        // Hidden above.
    } else if item.kind == "directory" {
        let skill_dir = item.path.parent().ok_or(StatusCode::BAD_REQUEST)?;
        ensure_skill_path_is_managed(&state.skill_dirs, skill_dir)?;
        std::fs::remove_dir_all(skill_dir).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    } else {
        std::fs::remove_file(&item.path).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    Ok(Json(serde_json::json!({
        "deleted": true,
        "slug": slug,
        "path": item.path.display().to_string(),
    })))
}

pub(super) async fn install_skill_handler(
    State(state): State<DaemonState>,
    headers: HeaderMap,
    Json(body): Json<InstallSkillRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    let slug = normalize_skill_slug(&body.slug).ok_or(StatusCode::BAD_REQUEST)?;
    if body.content.trim().is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let dir = managed_skill_dir(&state.skill_dirs)?;
    std::fs::create_dir_all(&dir).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    ensure_skill_path_is_managed(std::slice::from_ref(&dir), &dir.join(format!("{slug}.md")))?;
    let _changes = lock_skill_changes(&state.skill_dirs)?;
    refuse_hiding_a_skill(&state.skill_dirs, &dir, &slug)?;
    let path = create_skill_file(&dir, &slug, &render_installed_skill(&slug, body))?;
    let (item, _) = load_skill_item(&slug, &path, &dir, "file").ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(serde_json::json!({
        "installed": true,
        "skillDir": dir.display().to_string(),
        "skill": skill_item_json(&item),
    })))
}

pub(super) async fn review_skill_provenance_handler(
    Json(body): Json<SkillProvenanceReviewRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let response = review_skill_provenance(&body.source_url, &body.content);
    let status = if response.ok {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    (status, Json(serde_json::to_value(response).unwrap()))
}

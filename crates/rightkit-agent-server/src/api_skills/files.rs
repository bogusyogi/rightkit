use super::*;

pub(super) fn ensure_skill_path_is_managed(
    dirs: &[PathBuf],
    path: &FsPath,
) -> Result<(), StatusCode> {
    let target = path
        .canonicalize()
        .or_else(|_| {
            path.parent()
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
                .and_then(|parent| parent.canonicalize())
        })
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    for dir in dirs {
        let Ok(root) = dir.canonicalize() else {
            continue;
        };
        if target.starts_with(root) {
            return Ok(());
        }
    }
    Err(StatusCode::BAD_REQUEST)
}

pub(super) fn set_skill_enabled_in_content(content: &str, enabled: bool) -> String {
    set_skill_frontmatter_bool(content, "+++", "enabled", " = ", enabled)
        .or_else(|| set_skill_frontmatter_bool(content, "---", "enabled", ": ", enabled))
        .unwrap_or_else(|| {
            format!(
                "+++\nenabled = {}\n+++\n\n{}",
                enabled,
                content.trim_start()
            )
        })
}

pub(super) fn set_skill_lifecycle_in_content(content: &str, lifecycle: SkillLifecycle) -> String {
    let value = skill_lifecycle_value(lifecycle);
    set_skill_frontmatter_scalar(content, "+++", "lifecycle", " = ", &format!("\"{value}\""))
        .or_else(|| set_skill_frontmatter_scalar(content, "---", "lifecycle", ": ", value))
        .or_else(|| {
            set_skill_frontmatter_scalar(content, "+++", "status", " = ", &format!("\"{value}\""))
        })
        .or_else(|| set_skill_frontmatter_scalar(content, "---", "status", ": ", value))
        .unwrap_or_else(|| {
            format!(
                "+++\nlifecycle = \"{}\"\n+++\n\n{}",
                value,
                content.trim_start()
            )
        })
}

pub(super) fn skill_lifecycle_value(lifecycle: SkillLifecycle) -> &'static str {
    match lifecycle {
        SkillLifecycle::Proposed => "proposed",
        SkillLifecycle::Quarantined => "quarantined",
        SkillLifecycle::Benchmarked => "benchmarked",
        SkillLifecycle::Approved => "approved",
        SkillLifecycle::Active => "active",
        SkillLifecycle::Retired => "retired",
    }
}

pub(super) fn set_skill_frontmatter_bool(
    content: &str,
    delimiter: &str,
    key: &str,
    separator: &str,
    enabled: bool,
) -> Option<String> {
    let mut lines = content.lines().collect::<Vec<_>>();
    if lines.first().map(|line| line.trim()) != Some(delimiter) {
        return None;
    }
    let close_index = lines
        .iter()
        .enumerate()
        .skip(1)
        .find_map(|(index, line)| (line.trim() == delimiter).then_some(index))?;
    let mut replaced = false;
    for line in lines.iter_mut().take(close_index).skip(1) {
        let trimmed = line.trim_start();
        if trimmed.starts_with(key)
            && trimmed[key.len()..]
                .trim_start()
                .starts_with(separator.trim())
        {
            *line = if separator.trim() == "=" {
                if delimiter == "+++" {
                    if enabled {
                        "enabled = true"
                    } else {
                        "enabled = false"
                    }
                } else if enabled {
                    "enabled: true"
                } else {
                    "enabled: false"
                }
            } else if enabled {
                "enabled: true"
            } else {
                "enabled: false"
            };
            replaced = true;
            break;
        }
    }
    if !replaced {
        let line = if delimiter == "+++" {
            if enabled {
                "enabled = true"
            } else {
                "enabled = false"
            }
        } else if enabled {
            "enabled: true"
        } else {
            "enabled: false"
        };
        lines.insert(close_index, line);
    }
    let mut out = lines.join("\n");
    if content.ends_with('\n') {
        out.push('\n');
    }
    Some(out)
}

pub(super) fn set_skill_frontmatter_scalar(
    content: &str,
    delimiter: &str,
    key: &str,
    separator: &str,
    rendered_value: &str,
) -> Option<String> {
    let mut lines = content.lines().map(str::to_string).collect::<Vec<_>>();
    if lines.first().map(|line| line.trim()) != Some(delimiter) {
        return None;
    }
    let close_index = lines
        .iter()
        .enumerate()
        .skip(1)
        .find_map(|(index, line)| (line.trim() == delimiter).then_some(index))?;
    let mut replaced = false;
    for line in lines.iter_mut().take(close_index).skip(1) {
        let trimmed = line.trim_start();
        if trimmed.starts_with(key)
            && trimmed[key.len()..]
                .trim_start()
                .starts_with(separator.trim())
        {
            *line = format!("{key}{separator}{rendered_value}");
            replaced = true;
            break;
        }
    }
    if !replaced {
        lines.insert(close_index, format!("{key}{separator}{rendered_value}"));
    }
    let mut out = lines.join("\n");
    if content.ends_with('\n') {
        out.push('\n');
    }
    Some(out)
}

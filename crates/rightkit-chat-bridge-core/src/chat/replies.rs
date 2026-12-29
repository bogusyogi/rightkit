use super::*;

/// Header lines that say where this computer saved the files sent ahead of `env`, from
/// this computer's own record of that send (`<state>/agent-files/<reference>.json`, written by
/// the engine when the batch completed), never from the envelope. The record must name the
/// device the device link proved sent the message (`env.mesh`) and the chat it is for; a message
/// that did not come over the device link is not matched. Paths are JSON strings, so a file name
/// cannot end the header. Empty when the message names no files.
pub fn attachment_note(env: &Envelope) -> String {
    let Some(attachment) = env.attachment.as_ref().filter(|a| a.valid()) else {
        return String::new();
    };
    let failed = |why: &str| {
        format!(
            "\n[{}: the sender sent {} file(s), {} bytes, ahead of this message, but {why}]",
            brand::product(),
            attachment.count,
            attachment.bytes
        )
    };
    if env.mesh.is_empty() || env.mesh != env.from.device_id {
        return failed(&brand::branded(
            "the message did not come over the device link, so @product@ could not match it to a \
            received send; ask the sender",
        ));
    }
    let Some(root) = rightkit_app_host::state_root() else {
        return failed(&brand::branded("@product@ could not read its state folder"));
    };
    let record: Option<serde_json::Value> = std::fs::read(
        root.join("agent-files")
            .join(format!("{}.json", attachment.reference)),
    )
    .ok()
    .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let Some(record) = record else {
        return failed(
            "no completed send with that reference is on this computer (it was refused or did not finish)",
        );
    };
    if record["deviceId"].as_str() != Some(env.mesh.as_str())
        || record["chat"].as_str() != Some(env.to.session.as_str())
    {
        return failed(
            "the send with that reference came from another computer or for another chat",
        );
    }
    let files: Vec<(String, u64)> = record["files"]
        .as_array()
        .map(|all| {
            all.iter()
                .filter_map(|f| {
                    Some((
                        f["path"].as_str()?.to_string(),
                        f["size"].as_u64().unwrap_or(0),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut out = brand::branded(
        "\n[@product@: files the sender sent ahead of this message, saved on this computer by @product@:",
    );
    for (path, size) in &files {
        let there = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
        out.push_str(&format!(
            "\n{} ({size} bytes){}",
            serde_json::to_string(path).unwrap_or_default(),
            if there { "" } else { " (no longer there)" }
        ));
    }
    if files.len() != attachment.count as usize {
        out.push_str(&format!(
            "\n({} of the {} files the sender named arrived)",
            files.len(),
            attachment.count
        ));
    }
    out.push(']');
    out
}

//! Shaping one tool call's result before a model reads it.

use serde_json::{json, Value};

/// Takes the base64 picture out of a result (`screenshot.base64`, or `content` with `encoding`
/// base64 and an `image/` mime), returning `(mime, data)` to send as image content. A picture over
/// `max_b64` bytes is dropped. Either way the result says what happened under `image`.
pub fn split_image(value: &mut Value, max_b64: usize) -> Option<(String, String)> {
    let (holder, key) = if value["screenshot"]["base64"].is_string() {
        (value.get_mut("screenshot")?, "base64")
    } else if value["encoding"] == "base64"
        && value["mime"]
            .as_str()
            .is_some_and(|m| m.starts_with("image/"))
        && value["content"].is_string()
    {
        (value, "content")
    } else {
        return None;
    };
    let mime = holder["mime"].as_str().unwrap_or("image/png").to_string();
    let data = holder.as_object_mut()?.remove(key)?.as_str()?.to_string();
    if data.len() > max_b64 {
        holder["image"] = json!("too large to show; not sent to the model");
        return None;
    }
    holder["image"] = json!("sent to the model as image content");
    Some((mime, data))
}

/// `text` cut at a character boundary at or below `max` bytes, saying that it was.
pub fn cap_text(mut text: String, max: usize) -> String {
    if text.len() <= max {
        return text;
    }
    let mut cut = max;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text.truncate(cut);
    text.push_str(&format!(
        " ...[cut: the result was longer than {} KiB]",
        max / 1024
    ));
    text
}

//! Read-only conversion of `rightkit.composition.v1` documents to v2.
//!
//! The conversion rewrites a JSON value in place, then the normal v2
//! deserialiser runs. Rules:
//!
//! - Every millisecond field `X_ms` becomes `X_ticks` with the value times
//!   705,600, which is exact. This covers timing, keyframes, durations, cursor
//!   samples, click effects, webcam source offsets and asset durations.
//! - `canvas.frame_rate_num` and `frame_rate_den` move to `fps`.
//! - A video's `source_start_ms` (default 0) and `speed` (default 1) become one
//!   retime segment spanning the layer. Forward speed becomes `Play` with
//!   `source_out = source_start + ceil(speed * span)`. Negative speed becomes
//!   `Reverse` ending at `source_start`. Both have output duration at least the
//!   layer span, so validation accepts them.
//!
//! The conversion is one-way. Writing a composition always emits v2.

use serde_json::{json, Map, Value};

use crate::ticks::TICKS_PER_MS;

pub(crate) fn migrate_v1(doc: &mut Value) -> Result<(), String> {
    let root = doc.as_object_mut().ok_or("composition must be an object")?;
    root.insert(
        "schema".into(),
        Value::String(crate::model::SCHEMA.to_string()),
    );
    convert_key(root, "duration_ms", "duration_ticks")?;

    let canvas = root
        .get_mut("canvas")
        .and_then(Value::as_object_mut)
        .ok_or("canvas must be an object")?;
    let num = canvas
        .remove("frame_rate_num")
        .ok_or("missing frame_rate_num")?;
    let den = canvas
        .remove("frame_rate_den")
        .ok_or("missing frame_rate_den")?;
    root.insert("fps".into(), json!({ "num": num, "den": den }));

    let layers = root
        .get_mut("layers")
        .and_then(Value::as_array_mut)
        .ok_or("layers must be an array")?;
    for layer in layers {
        migrate_layer(layer)?;
    }
    Ok(())
}

fn migrate_layer(layer: &mut Value) -> Result<(), String> {
    let obj = layer.as_object_mut().ok_or("layer must be an object")?;
    let timing = obj
        .get_mut("timing")
        .and_then(Value::as_object_mut)
        .ok_or("layer timing must be an object")?;
    convert_key(timing, "start_ms", "start_ticks")?;
    convert_key(timing, "end_ms", "end_ticks")?;
    let span = {
        let start = timing["start_ticks"].as_u64().ok_or("start_ticks")?;
        let end = timing["end_ticks"].as_u64().ok_or("end_ticks")?;
        end.checked_sub(start).ok_or("layer end precedes start")?
    };

    for key in ["transform", "opacity"] {
        if let Some(track) = obj.get_mut(key) {
            migrate_track(track)?;
        }
    }

    let content = obj
        .get_mut("content")
        .and_then(Value::as_object_mut)
        .ok_or("layer content must be an object")?;
    let kind = content
        .get("kind")
        .and_then(Value::as_str)
        .ok_or("content kind missing")?
        .to_string();
    match kind.as_str() {
        "video" => {
            migrate_asset(content.get_mut("asset"))?;
            if let Some(crop) = content.get_mut("crop") {
                migrate_track(crop)?;
            }
            let source_start = take_ms(content, "source_start_ms", 0)?;
            let speed = content
                .remove("speed")
                .map(|v| v.as_f64().ok_or("speed must be a number"))
                .transpose()?
                .unwrap_or(1.0);
            content.insert(
                "retime".into(),
                Value::Array(vec![retime_for(source_start, speed, span)?]),
            );
        }
        "still" => {
            migrate_asset(content.get_mut("asset"))?;
            if let Some(crop) = content.get_mut("crop") {
                migrate_track(crop)?;
            }
        }
        "webcam" => {
            migrate_asset(content.get_mut("asset"))?;
            convert_key(content, "source_start_ms", "source_start_ticks")?;
        }
        "cursor" => {
            if let Some(sprite) = content.get_mut("sprite").and_then(Value::as_object_mut) {
                migrate_asset(sprite.get_mut("asset"))?;
            }
            if let Some(samples) = content.get_mut("samples").and_then(Value::as_array_mut) {
                for sample in samples {
                    if let Some(s) = sample.as_object_mut() {
                        convert_key(s, "at_ms", "at_ticks")?;
                    }
                }
            }
        }
        "click_effect" => {
            convert_key(content, "onset_ms", "onset_ticks")?;
            convert_key(content, "duration_ms", "duration_ticks")?;
        }
        _ => {}
    }
    Ok(())
}

/// The retime segment equivalent to `source(L) = source_start + speed * L` for
/// local time `L` in `0..span`.
fn retime_for(source_start: u64, speed: f64, span: u64) -> Result<Value, String> {
    if !speed.is_finite() || speed == 0.0 {
        return Err("legacy speed must be finite and non-zero".into());
    }
    let travel = (speed.abs() * span as f64).ceil() as u64;
    if speed > 0.0 {
        let source_out = source_start
            .checked_add(travel)
            .ok_or("legacy source range overflows")?;
        Ok(json!({
            "kind": "play",
            "source_in_ticks": source_start,
            "source_out_ticks": source_out,
            "speed": speed,
        }))
    } else {
        let source_in = source_start
            .checked_sub(travel)
            .ok_or("legacy reverse speed reads before source time zero")?;
        Ok(json!({
            "kind": "reverse",
            "source_in_ticks": source_in,
            "source_out_ticks": source_start,
            "speed": -speed,
        }))
    }
}

fn migrate_asset(asset: Option<&mut Value>) -> Result<(), String> {
    let asset = asset
        .and_then(Value::as_object_mut)
        .ok_or("asset must be an object")?;
    if asset.contains_key("duration_ms") {
        convert_key(asset, "duration_ms", "duration_ticks")?;
    }
    Ok(())
}

fn migrate_track(track: &mut Value) -> Result<(), String> {
    let keyframes = track.as_array_mut().ok_or("track must be an array")?;
    for keyframe in keyframes {
        let obj = keyframe
            .as_object_mut()
            .ok_or("keyframe must be an object")?;
        convert_key(obj, "at_ms", "at_ticks")?;
    }
    Ok(())
}

/// Moves `from` (milliseconds) to `to` (ticks), failing on a non-integer or
/// overflowing value.
fn convert_key(obj: &mut Map<String, Value>, from: &str, to: &str) -> Result<(), String> {
    if let Some(ms_value) = obj.remove(from) {
        let ms = ms_value
            .as_u64()
            .ok_or_else(|| format!("{from} must be a non-negative integer"))?;
        let ticks = ms
            .checked_mul(TICKS_PER_MS)
            .ok_or_else(|| format!("{from} overflows the tick range"))?;
        obj.insert(to.into(), Value::from(ticks));
    }
    Ok(())
}

fn take_ms(obj: &mut Map<String, Value>, key: &str, default: u64) -> Result<u64, String> {
    match obj.remove(key) {
        None => Ok(default),
        Some(v) => {
            let ms = v
                .as_u64()
                .ok_or_else(|| format!("{key} must be a non-negative integer"))?;
            ms.checked_mul(TICKS_PER_MS)
                .ok_or_else(|| format!("{key} overflows the tick range"))
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::*;

    const V1_SPEED_2: &str = r#"{
  "schema": "rightkit.composition.v1",
  "canvas": {"width": 1920, "height": 1080, "frame_rate_num": 30000, "frame_rate_den": 1001},
  "duration_ms": 3000,
  "layers": [
    {
      "id": "screen",
      "timing": {"start_ms": 1000, "end_ms": 3000},
      "transform": [{"at_ms": 0, "value": {"dx": 0, "dy": 0, "scale": 1}}, {"at_ms": 1000, "value": {"dx": 0, "dy": 0, "scale": 2}}],
      "content": {
        "kind": "video",
        "asset": {"id": "src", "blake3": "b3", "width": 1920, "height": 1080, "duration_ms": 8000},
        "placement": {"x": 0, "y": 0, "width": 1, "height": 1},
        "source_start_ms": 500,
        "speed": 2.0
      }
    },
    {
      "id": "click",
      "timing": {"start_ms": 0, "end_ms": 3000},
      "content": {
        "kind": "click_effect",
        "anchor": {"x": 0.5, "y": 0.5},
        "effect": {"shape": "ripple", "max_radius": 0.05, "stroke_width": 0.005},
        "style": {"foreground": {"r": 1, "g": 1, "b": 1, "a": 1}, "background": {"r": 0, "g": 0, "b": 0, "a": 0}},
        "onset_ms": 500,
        "duration_ms": 1000
      }
    }
  ]
}"#;

    #[test]
    fn legacy_document_converts_timing_fields_exactly() {
        let c = Composition::from_json_str(V1_SPEED_2).expect("v1 reads");
        assert_eq!(c.schema, SCHEMA);
        assert_eq!(c.fps, Rational::new(30000, 1001));
        assert_eq!(c.duration, Ticks::from_ms(3000));
        let screen = &c.layers[0];
        assert_eq!(screen.timing.start, Ticks::from_ms(1000));
        assert_eq!(screen.timing.end, Ticks::from_ms(3000));
        // The transform keyframe at 1000 ms becomes exactly 705,600,000 ticks.
        assert_eq!(screen.transform[1].at, Ticks(705_600_000));
        match &screen.content {
            Content::Video { asset, retime, .. } => {
                assert_eq!(asset.duration, Some(Ticks::from_ms(8000)));
                // source(L) = 500 + 2 * L over a 2000 ms layer: Play 500..4500 ms at 2x.
                assert_eq!(
                    retime,
                    &vec![RetimeSegment::Play {
                        source_in: Ticks::from_ms(500),
                        source_out: Ticks::from_ms(4500),
                        speed: 2.0,
                    }]
                );
            }
            other => panic!("video expected, got {other:?}"),
        }
        match &c.layers[1].content {
            Content::ClickEffect {
                onset, duration, ..
            } => {
                assert_eq!(*onset, Ticks::from_ms(500));
                assert_eq!(*duration, Ticks::from_ms(1000));
            }
            other => panic!("click effect expected, got {other:?}"),
        }
    }

    #[test]
    fn legacy_speed_keeps_its_frames() {
        let c = Composition::from_json_str(V1_SPEED_2).expect("v1 reads");
        // At local 500 ms the old model read 500 + 2 * 500 = 1500 ms of source.
        let frame = evaluate_ms(&c, 1500).expect("evaluates");
        let source = frame
            .layers
            .iter()
            .find_map(|l| match &l.payload {
                Payload::Video { source, .. } if l.id == "screen" => Some(*source),
                _ => None,
            })
            .expect("screen active");
        assert_eq!(source, Ticks::from_ms(1500));
    }

    #[test]
    fn legacy_negative_speed_becomes_a_reverse_segment() {
        let doc = V1_SPEED_2
            .replace("\"source_start_ms\": 500", "\"source_start_ms\": 2000")
            .replace("\"speed\": 2.0", "\"speed\": -1.0")
            .replace(
                "\"timing\": {\"start_ms\": 1000, \"end_ms\": 3000}",
                "\"timing\": {\"start_ms\": 1000, \"end_ms\": 2000}",
            );
        let c = Composition::from_json_str(&doc).expect("v1 reads");
        match &c.layers[0].content {
            Content::Video { retime, .. } => assert_eq!(
                retime,
                &vec![RetimeSegment::Reverse {
                    source_in: Ticks::from_ms(1000),
                    source_out: Ticks::from_ms(2000),
                    speed: 1.0,
                }]
            ),
            other => panic!("video expected, got {other:?}"),
        }
        // Local 500 ms reads 2000 - 500 = 1500 ms of source.
        let frame = evaluate_ms(&c, 1500).expect("evaluates");
        let source = frame
            .layers
            .iter()
            .find_map(|l| match &l.payload {
                Payload::Video { source, .. } if l.id == "screen" => Some(*source),
                _ => None,
            })
            .expect("screen active");
        assert_eq!(source, Ticks::from_ms(1500));
    }

    #[test]
    fn legacy_reverse_before_source_zero_is_refused() {
        let doc = V1_SPEED_2
            .replace("\"source_start_ms\": 500", "\"source_start_ms\": 100")
            .replace("\"speed\": 2.0", "\"speed\": -1.0");
        assert!(matches!(
            Composition::from_json_str(&doc),
            Err(CompositionError::Legacy(_))
        ));
    }

    #[test]
    fn malformed_json_is_reported_not_panicked() {
        assert!(matches!(
            Composition::from_json_str("{not json"),
            Err(CompositionError::Json(_))
        ));
    }
}

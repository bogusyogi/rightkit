use super::testing::*;
use super::*;

fn entry(v: Value) -> Result<Entry, String> {
    let e: Entry = serde_json::from_value(v).map_err(|e| e.to_string())?;
    e.validate().map(|_| e)
}

fn rejects(v: Value, needle: &str) {
    let e = entry(v).unwrap_err();
    assert!(e.contains(needle), "{e:?} lacks {needle:?}");
}

fn with(mutate: impl FnOnce(&mut Value)) -> Value {
    let mut v = sample("fal", "fal-ai/x/y");
    mutate(&mut v);
    v
}

fn scratch(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("rightkit-catalogue-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn catalogue_rejects_each_invalid_entry() {
    rejects(
        with(|v| v["surprise"] = json!(1)),
        "unknown field `surprise`",
    );
    rejects(
        with(|v| v["inputs"][1]["colour"] = json!("red")),
        "unknown field `colour`",
    );
    rejects(
        with(|v| v["endpoint"] = json!("fal-ai/../admin")),
        "field `endpoint`",
    );
    rejects(
        with(|v| v["endpoint"] = json!("https://evil.example/x")),
        "field `endpoint`",
    );
    rejects(
        with(|v| v["endpoint"] = json!("/fal-ai/x")),
        "field `endpoint`",
    );
    rejects(with(|v| v["endpoint"] = json!("a//b")), "field `endpoint`");
    rejects(with(|v| v["endpoint"] = json!("")), "field `endpoint`");
    rejects(
        with(|v| v["provider"] = json!("elevenlabs")),
        "field `provider`",
    );
    rejects(
        with(|v| {
            v.as_object_mut().unwrap().remove("priced_at");
        }),
        "missing field `priced_at`",
    );
    rejects(
        with(|v| v["priced_at"] = json!("2026-13-40")),
        "field `priced_at`",
    );
    rejects(
        with(|v| {
            v.as_object_mut().unwrap().remove("price_source");
        }),
        "missing field `price_source`",
    );
    rejects(
        with(|v| v["price_source"] = json!("ftp://x")),
        "field `price_source`",
    );
    rejects(
        with(|v| {
            v["inputs"][3]
                .as_object_mut()
                .unwrap()
                .remove("default")
                .map(drop)
                .unwrap()
        }),
        "pricing depends on \"duration\", which has no default",
    );
    rejects(
        with(|v| {
            v["inputs"][4]
                .as_object_mut()
                .unwrap()
                .remove("default")
                .map(drop)
                .unwrap()
        }),
        "pricing depends on \"resolution\"",
    );
    rejects(
        with(|v| v["pricing"]["seconds_param"] = json!("missing")),
        "not a declared input",
    );
    rejects(
        with(|v| v["inputs"][1]["default"] = json!("http://plain.example/v.mp4")),
        "field `inputs[1].default`: must be an https URL",
    );
    rejects(
        with(|v| v["inputs"][3]["default"] = json!(99)),
        "field `inputs[3].default`",
    );
    rejects(
        with(|v| v["inputs"][4]["enum"] = json!(["720p", "4k"])),
        "no price for allowed value",
    );
    rejects(
        with(|v| v["inputs"][2]["role"] = json!("backdrop")),
        "unknown variant",
    );
    rejects(
        with(|v| v["inputs"][3]["role"] = json!("video")),
        "a role needs type url or url_list",
    );
    rejects(
        with(|v| v["inputs"][5]["json_key"] = json!("prompt")),
        "sent more than once",
    );
    rejects(
        with(|v| v["constants"]["duration"] = json!(5)),
        "sent more than once",
    );
    rejects(
        with(|v| v["pricing"] = json!({"kind": "flat", "usd": -1})),
        "field `pricing.usd`",
    );
    rejects(
        with(|v| v["pricing"] = json!({"kind": "flat", "usd": 1, "extra": 1})),
        "unknown field `extra`",
    );
}

#[test]
fn catalogue_prices_each_kind() {
    let price = |pricing: Value, params: Value| {
        let mut v = sample("fal", "fal-ai/x/y");
        v["pricing"] = pricing;
        let e = entry(v).unwrap();
        let req = GenRequest {
            kind: Kind::MotionControl,
            provider: "fal".into(),
            model: e.model.clone(),
            prompt: "p".into(),
            params,
        };
        let p = e.prepare(&req).unwrap();
        (e.price(&p.values).unwrap(), e.default_estimate())
    };
    let ok = json!({"video_url": "https://x/v.mp4", "image_urls": ["https://x/a.png"]});
    let mut with_duration = ok.clone();
    with_duration["duration"] = json!(8);
    assert_eq!(
        price(json!({"kind": "flat", "usd": 0.75}), ok.clone()),
        (0.75, 0.75)
    );
    assert_eq!(
        price(
            json!({"kind": "per_second", "usd": 0.125, "seconds_param": "duration"}),
            with_duration.clone()
        ),
        (1.0, 0.625)
    );
    let by = json!({"kind": "per_second", "usd": 9.0, "seconds_param": "duration",
            "by": {"param": "resolution", "values": {"720p": 0.1, "1080p": 0.2}}});
    with_duration["resolution"] = json!("1080p");
    assert_eq!(price(by, with_duration).0, 1.6);
    assert_eq!(
        price(
            json!({"kind": "per_item", "usd": 0.04, "count_param": "duration"}),
            ok.clone()
        )
        .0,
        0.04 * 5.0
    );
    assert_eq!(
        price(
            json!({"kind": "per_megapixel", "usd": 0.006, "megapixels": 1.05}),
            ok
        )
        .0,
        0.006 * 1.05
    );
}

#[test]
fn catalogue_staleness_boundary_is_sixty_days() {
    let mut v = sample("fal", "fal-ai/x/y");
    let today = today();
    for (age, stale) in [
        (0, false),
        (59, false),
        (60, false),
        (61, true),
        (400, true),
    ] {
        v["priced_at"] = json!(days_ago(age));
        let e = entry(v.clone()).unwrap();
        assert_eq!(e.is_stale_on(today), stale, "{age} days old");
        assert_eq!(e.describe(today)["pricing"]["stale"], stale);
    }
    v["priced_at"] = json!(days_ago(61));
    let e = entry(v).unwrap();
    let req = GenRequest {
        kind: Kind::MotionControl,
        provider: "fal".into(),
        model: e.model.clone(),
        prompt: "p".into(),
        params: json!({"video_url": "https://x/v.mp4", "image_urls": ["https://x/a.png"]}),
    };
    let err = e.prepare(&req).unwrap_err();
    assert_eq!(err.code, "price_stale");
    assert!(
        err.message.contains("fal-ai/x/y") && err.message.contains(&e.priced_at),
        "{}",
        err.message
    );
}

// ---- extended entry format: enum_seconds, adjust, unsent inputs, per_minute,
// ---- tiered megapixels, required `by`, fractional durations, json inputs ----

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} is not {b}");
}

fn merge(mut base: Value, extra: Value) -> Value {
    for (k, v) in extra.as_object().unwrap() {
        base[k.as_str()] = v.clone();
    }
    base
}

fn prompt_in() -> Value {
    json!({"param": "prompt", "json_key": "prompt", "type": "string", "required": true})
}

fn mini(inputs: Value, pricing: Value) -> Value {
    json!({
        "provider": "fal", "model": "fal-ai/t/m", "kind": "video", "label": "Test", "endpoint": "fal-ai/t/m",
        "inputs": inputs, "pricing": pricing, "priced_at": days_ago(1), "price_source": "https://example.com/p"
    })
}

fn req(e: &Entry, params: Value) -> GenRequest {
    GenRequest {
        kind: Kind::Video,
        provider: "fal".into(),
        model: e.model.clone(),
        prompt: "p".into(),
        params,
    }
}

/// Prepare then price one request, as the adapters do.
fn quote(e: &Entry, params: Value) -> Result<(Prepared, f64), ProviderError> {
    let p = e.prepare(&req(e, params))?;
    let usd = e.price(&p.values)?;
    Ok((p, usd))
}

fn seconds_in(en: Value) -> Value {
    json!({"param": "duration", "json_key": "duration", "type": "enum_seconds", "enum": en, "default": "5"})
}

fn per_s() -> Value {
    json!({"kind": "per_second", "usd": 0.1, "seconds_param": "duration"})
}

fn audio_inputs() -> Value {
    json!([
        prompt_in(),
        seconds_in(json!(["5", "10"])),
        {"param": "generate_audio", "json_key": "generate_audio", "type": "boolean", "default": false},
        {"param": "ref_url", "json_key": "ref_url", "type": "url"},
        {"param": "quality", "json_key": "quality", "type": "string", "enum": ["fast", "best"]},
        {"param": "mode", "json_key": "mode", "type": "string", "enum": ["std", "pro"], "default": "std"}
    ])
}

#[test]
fn catalogue_adjust_applies_in_order_on_defaults_and_requests() {
    let timed = |adjust: Value| {
        entry(mini(audio_inputs(), json!({"kind": "per_second", "usd": 0.112, "seconds_param": "duration", "adjust": adjust}))).unwrap()
    };
    let e = timed(json!([{"when": {"param": "generate_audio", "equals": true}, "multiply": 1.5}]));
    near(quote(&e, json!({})).unwrap().1, 0.56);
    near(quote(&e, json!({"generate_audio": true})).unwrap().1, 0.84);
    near(
        quote(&e, json!({"generate_audio": true, "duration": 10}))
            .unwrap()
            .1,
        1.68,
    );
    near(e.default_estimate(), 0.56);
    // An omitted input counts at its default.
    let e = timed(json!([{"when": {"param": "generate_audio", "equals": false}, "multiply": 3}]));
    near(quote(&e, json!({})).unwrap().1, 1.68);
    near(quote(&e, json!({"generate_audio": true})).unwrap().1, 0.56);

    let flat = |adjust: Value| {
        entry(mini(
            audio_inputs(),
            json!({"kind": "flat", "usd": 1.0, "adjust": adjust}),
        ))
        .unwrap()
    };
    let on = json!({"param": "generate_audio", "equals": true});
    let e = flat(json!([{"when": on, "add_usd": 0.5}, {"when": on, "multiply": 2}]));
    near(quote(&e, json!({"generate_audio": true})).unwrap().1, 3.0);
    let e = flat(json!([{"when": on, "multiply": 2}, {"when": on, "add_usd": 0.5}]));
    near(quote(&e, json!({"generate_audio": true})).unwrap().1, 2.5);
    near(quote(&e, json!({})).unwrap().1, 1.0);

    let e = flat(json!([{"when": {"param": "mode", "equals": "pro"}, "add_usd": 0.25}]));
    near(quote(&e, json!({})).unwrap().1, 1.0);
    near(quote(&e, json!({"mode": "pro"})).unwrap().1, 1.25);
    // An enum_seconds condition matches the string, whether the request gave "10" or 10.
    let e = flat(json!([{"when": {"param": "duration", "equals": "10"}, "multiply": 2}]));
    near(quote(&e, json!({})).unwrap().1, 1.0);
    near(quote(&e, json!({"duration": "10"})).unwrap().1, 2.0);
    near(quote(&e, json!({"duration": 10})).unwrap().1, 2.0);
    // Reference inputs: present means a non-empty value was supplied.
    let e = flat(json!([{"when": {"param": "ref_url", "present": true}, "add_usd": 0.25}]));
    near(quote(&e, json!({})).unwrap().1, 1.0);
    near(
        quote(&e, json!({"ref_url": "https://x/r.png"})).unwrap().1,
        1.25,
    );
    let refs = json!([prompt_in(), {"param": "refs", "json_key": "refs", "type": "url_list"}]);
    let list = json!({"kind": "flat", "usd": 1.0, "adjust": [{"when": {"param": "refs", "present": true}, "multiply": 2}]});
    let e = entry(mini(refs, list)).unwrap();
    near(quote(&e, json!({})).unwrap().1, 1.0);
    near(
        quote(&e, json!({"refs": ["https://x/a.png"]})).unwrap().1,
        2.0,
    );
}

#[test]
fn catalogue_rejects_inconsistent_adjust_by_field() {
    let mult = json!({"multiply": 2});
    let item = |when: Value, extra: &Value| {
        mini(
            audio_inputs(),
            json!({"kind": "flat", "usd": 1.0, "adjust": [merge(json!({"when": when}), extra.clone())]}),
        )
    };
    let on = json!({"param": "generate_audio", "equals": true});
    rejects(
        item(on.clone(), &json!({})),
        "field `pricing.adjust[0].multiply`: give exactly one of multiply and add_usd",
    );
    rejects(
        item(on.clone(), &json!({"multiply": 2, "add_usd": 1})),
        "give exactly one of multiply and add_usd",
    );
    rejects(
        item(on.clone(), &json!({"multiply": -1})),
        "field `pricing.adjust[0].multiply`: must be a finite number of at least 0",
    );
    rejects(
        item(on.clone(), &json!({"add_usd": -0.5})),
        "field `pricing.adjust[0].add_usd`",
    );
    for (when, needle) in [
        (
            json!({"param": "nope", "equals": true}),
            "\"nope\" is not a declared input",
        ),
        (
            json!({"param": "prompt", "equals": "x"}),
            "is not a declared input",
        ),
        (
            json!({"param": "quality", "equals": "fast"}),
            "which has no default and is not required",
        ),
        (
            json!({"param": "generate_audio", "equals": "yes"}),
            "does not fit the boolean input",
        ),
        (
            json!({"param": "mode", "equals": "turbo"}),
            "is not one of the values",
        ),
        (
            json!({"param": "duration", "equals": "7"}),
            "does not fit the enum_seconds input",
        ),
        (
            json!({"param": "generate_audio", "present": true}),
            "present needs a url or url_list input",
        ),
        (
            json!({"param": "ref_url", "equals": "https://x"}),
            "cannot be tested with equals",
        ),
        (
            json!({"param": "generate_audio"}),
            "give exactly one of equals and present",
        ),
        (
            json!({"param": "generate_audio", "equals": true, "present": true}),
            "give exactly one of equals and present",
        ),
        (
            json!({"param": "generate_audio", "equals": true, "colour": 1}),
            "unknown field `colour`",
        ),
    ] {
        rejects(item(when, &mult), needle);
    }
}

fn src_inputs(extra: Value) -> Value {
    let src = merge(
        json!({"param": "source_seconds", "type": "number", "send": false, "required": true, "min": 1, "max": 600}),
        extra,
    );
    json!([prompt_in(), {"param": "video_url", "json_key": "video_url", "type": "url", "role": "video", "required": true}, src])
}

fn src_price(extra: Value) -> Value {
    merge(
        json!({"kind": "per_second", "usd": 1.0, "seconds_param": "source_seconds"}),
        extra,
    )
}

#[test]
fn catalogue_billed_seconds_are_rounded_raised_and_capped() {
    let price = |pricing: Value, secs: f64| {
        let e = entry(mini(src_inputs(json!({})), src_price(pricing))).unwrap();
        quote(
            &e,
            json!({"video_url": "https://x/v.mp4", "source_seconds": secs}),
        )
        .unwrap()
        .1
    };
    near(price(json!({"min_billed_s": 3}), 1.0), 3.0);
    near(price(json!({"min_billed_s": 3}), 4.0), 4.0);
    near(price(json!({"max_billed_s": 10}), 25.0), 10.0);
    near(price(json!({"round_up_to_s": 5}), 5.0), 5.0);
    near(price(json!({"round_up_to_s": 5}), 5.1), 10.0);
    near(price(json!({"round_up_to_s": 0.5}), 1.2), 1.5);
    near(price(json!({"round_up_to_s": 0.2}), 1.2), 1.2);
    near(
        price(
            json!({"round_up_to_s": 5, "min_billed_s": 3, "max_billed_s": 10}),
            1.0,
        ),
        5.0,
    );
    near(
        price(json!({"round_up_to_s": 5, "max_billed_s": 10}), 12.0),
        10.0,
    );
}

#[test]
fn catalogue_rejects_unsent_input_and_billing_misuse() {
    for (extra, needle) in [
        (json!({"default": 5}), "the caller states its length"),
        (
            json!({"required": false, "default": 5}),
            "the caller states its length",
        ),
        (
            json!({"required": false}),
            "which has no default and is not required",
        ),
    ] {
        rejects(mini(src_inputs(extra), src_price(json!({}))), needle);
    }
    let mut unused = src_inputs(json!({}));
    unused
        .as_array_mut()
        .unwrap()
        .push(json!({"param": "note", "type": "number", "send": false, "default": 1}));
    rejects(
        mini(unused, src_price(json!({}))),
        "field `inputs[3].send`: an input that is not sent must be read by pricing",
    );
    rejects(
        mini(
            json!([{"param": "prompt", "type": "string", "send": false}]),
            json!({"kind": "flat", "usd": 1}),
        ),
        "the prompt input must be sent",
    );
    rejects(
        mini(
            json!([prompt_in(), {"param": "n", "type": "number"}]),
            json!({"kind": "flat", "usd": 1}),
        ),
        "field `inputs[1].json_key`: must not be empty",
    );
    for (extra, needle) in [
        (
            json!({"round_up_to_s": 0}),
            "field `pricing.round_up_to_s`: must be above 0",
        ),
        (
            json!({"min_billed_s": 9, "max_billed_s": 3}),
            "is above max_billed_s",
        ),
        (
            json!({"min_billed_s": -1}),
            "field `pricing.min_billed_s`: must be a finite amount",
        ),
    ] {
        rejects(mini(src_inputs(json!({})), src_price(extra)), needle);
    }
    rejects(
        mini(
            audio_inputs(),
            json!({"kind": "per_item", "usd": 1, "count_param": "duration", "min_billed_s": 3}),
        ),
        "unknown field `min_billed_s`",
    );
    // An unsent input that pricing reads through `adjust` is legitimate.
    let ins = json!([prompt_in(), {"param": "premium", "type": "boolean", "send": false, "default": false}]);
    let pr = json!({"kind": "flat", "usd": 1.0, "adjust": [{"when": {"param": "premium", "equals": true}, "multiply": 2}]});
    let e = entry(mini(ins, pr)).unwrap();
    let (p, usd) = quote(&e, json!({"premium": true})).unwrap();
    near(usd, 2.0);
    assert!(p.body.get("premium").is_none());
}

// ---- derived billed seconds (2026-10-12): the engine measures the source, or reserves a cap ----

fn derived_inputs(hint: Value) -> Value {
    let hint = merge(
        json!({"param": "source_seconds", "type": "number", "send": false, "min": 1, "max": 600}),
        hint,
    );
    json!([prompt_in(), {"param": "video_url", "json_key": "video_url", "type": "url", "role": "video", "required": true}, hint])
}

fn derived_price(extra: Value) -> Value {
    json!({"kind": "per_second", "usd": 1.0, "seconds_param": "source_seconds", "derived": merge(json!({"source_param": "video_url"}), extra)})
}

fn derived_entry(derived: Value) -> Entry {
    entry(mini(derived_inputs(json!({})), derived_price(derived))).unwrap()
}

const CLIP: &str = "https://x/v.mp4";

/// Prepare, then price with the length the engine measured (None: an https URL it cannot measure).
fn price_probed(e: &Entry, params: Value, measured: Option<f64>) -> Result<f64, ProviderError> {
    let p = e.prepare(&req(e, params))?;
    e.price_with(&p.values, measured)
}

/// A WAV file of `bytes` data bytes at 16000 bytes per second, so its length is `bytes / 16000` s.
fn wav_file(dir: &Path, name: &str, bytes: usize) -> PathBuf {
    let mut b = b"RIFF".to_vec();
    b.extend_from_slice(&(36 + bytes as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    for v in [1u16, 1] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&8000u32.to_le_bytes());
    b.extend_from_slice(&16000u32.to_le_bytes());
    for v in [2u16, 16] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(bytes as u32).to_le_bytes());
    b.extend(std::iter::repeat_n(0u8, bytes));
    let path = dir.join(name);
    std::fs::write(&path, b).unwrap();
    path
}

#[test]
fn catalogue_derived_seconds_bill_the_probed_local_file_rounded_up() {
    let dir = scratch("derived-local");
    let e = derived_entry(json!({"reserve_cap_seconds": 600, "reserve_cap_basis": "assumed"}));
    // 196000 bytes at 16000 bytes per second is 12.25 s of media: billed as 13 whole seconds.
    let clip = wav_file(&dir, "clip.wav", 196_000);
    let secs = rightkit_ffmpeg::quickprobe::probe_file(&clip)
        .unwrap()
        .duration_s
        .expect("the engine measures the file");
    near(secs, 12.25);
    near(
        price_probed(&e, json!({"video_url": CLIP}), Some(secs)).unwrap(),
        13.0,
    );
    // The stated hint is checked against the measurement, within 1 s, and never priced.
    near(
        price_probed(
            &e,
            json!({"video_url": CLIP, "source_seconds": 12}),
            Some(secs),
        )
        .unwrap(),
        13.0,
    );
    near(
        price_probed(
            &e,
            json!({"video_url": CLIP, "source_seconds": 13}),
            Some(secs),
        )
        .unwrap(),
        13.0,
    );
    for wrong in [1, 3, 11, 14] {
        let err = price_probed(
            &e,
            json!({"video_url": CLIP, "source_seconds": wrong}),
            Some(secs),
        )
        .unwrap_err();
        assert_eq!(err.code, "invalid_request");
        assert!(
            err.message.contains("the engine measured 12.250 s"),
            "{}",
            err.message
        );
    }
    // An unreadable measurement is refused, never guessed.
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(
            price_probed(&e, json!({"video_url": CLIP}), Some(bad))
                .unwrap_err()
                .code,
            "invalid_request",
            "{bad}"
        );
    }
    // The entry's own rounding step and bounds apply to the measured length.
    let stepped = entry(mini(
        derived_inputs(json!({})),
        derived_price(json!({"reserve_cap_seconds": 60, "reserve_cap_basis": "stated"})),
    ))
    .unwrap();
    near(
        price_probed(&stepped, json!({"video_url": CLIP}), Some(0.2)).unwrap(),
        1.0,
    );
    let mut v = mini(
        derived_inputs(json!({})),
        derived_price(json!({"reserve_cap_seconds": 60, "reserve_cap_basis": "stated"})),
    );
    v["pricing"]["round_up_to_s"] = json!(5);
    v["pricing"]["min_billed_s"] = json!(10);
    let bounded = entry(v).unwrap();
    near(
        price_probed(&bounded, json!({"video_url": CLIP}), Some(12.2)).unwrap(),
        15.0,
    );
    near(
        price_probed(&bounded, json!({"video_url": CLIP}), Some(2.0)).unwrap(),
        10.0,
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn catalogue_derived_seconds_reserve_the_cap_for_a_remote_url_whatever_the_caller_states() {
    let e = derived_entry(json!({"reserve_cap_seconds": 30, "reserve_cap_basis": "stated"}));
    near(
        price_probed(&e, json!({"video_url": CLIP}), None).unwrap(),
        30.0,
    );
    // A lower stated number cannot lower the estimate; neither can a higher one raise it.
    for stated in [1, 5, 29, 30, 600] {
        near(
            price_probed(
                &e,
                json!({"video_url": CLIP, "source_seconds": stated}),
                None,
            )
            .unwrap(),
            30.0,
        );
    }
    // `price` (what the adapters call) is the unmeasured case.
    let p = e
        .prepare(&req(&e, json!({"video_url": CLIP, "source_seconds": 1})))
        .unwrap();
    near(e.price(&p.values).unwrap(), 30.0);
    assert!(
        p.body.get("source_seconds").is_none(),
        "the hint is never sent: {}",
        p.body
    );
    // The hint keeps its own range checks; the number is optional.
    assert_eq!(
        price_probed(&e, json!({"video_url": CLIP, "source_seconds": 0.5}), None)
            .unwrap_err()
            .code,
        "invalid_request"
    );
    near(e.default_estimate(), 30.0);
    assert_eq!(e.derived_source_param(), Some("video_url"));
    // A per_minute entry reserves its cap per minute.
    let mut v = mini(
        derived_inputs(json!({})),
        derived_price(json!({"reserve_cap_seconds": 600, "reserve_cap_basis": "assumed"})),
    );
    v["pricing"]["kind"] = json!("per_minute");
    v["pricing"]["usd"] = json!(5.0);
    near(
        price_probed(&entry(v).unwrap(), json!({"video_url": CLIP}), None).unwrap(),
        50.0,
    );
    // The entry's billing maximum bounds the reservation.
    let mut v = mini(
        derived_inputs(json!({})),
        derived_price(json!({"reserve_cap_seconds": 30, "reserve_cap_basis": "stated"})),
    );
    v["pricing"]["max_billed_s"] = json!(20);
    near(
        price_probed(&entry(v).unwrap(), json!({"video_url": CLIP}), None).unwrap(),
        20.0,
    );
}

#[test]
fn catalogue_derived_seconds_without_a_cap_refuse_a_remote_url_and_stated_caps_refuse_longer_media()
{
    let none = derived_entry(json!({}));
    let err =
        price_probed(&none, json!({"video_url": CLIP, "source_seconds": 5}), None).unwrap_err();
    assert_eq!(err.code, "invalid_request");
    assert!(
        err.message.contains("declares no maximum billable length"),
        "{}",
        err.message
    );
    near(none.default_estimate(), 0.0); // unknown, never a guess
    near(
        price_probed(&none, json!({"video_url": CLIP}), Some(7.5)).unwrap(),
        8.0,
    ); // a measured source needs no cap
       // A stated cap is the provider's limit: media past it is refused. An assumed cap never refuses measured media.
    let stated = derived_entry(json!({"reserve_cap_seconds": 30, "reserve_cap_basis": "stated"}));
    near(
        price_probed(&stated, json!({"video_url": CLIP}), Some(30.0)).unwrap(),
        30.0,
    );
    let err = price_probed(&stated, json!({"video_url": CLIP}), Some(30.5)).unwrap_err();
    assert!(
        err.message.contains("the provider accepts at most 30 s"),
        "{}",
        err.message
    );
    let assumed = derived_entry(json!({"reserve_cap_seconds": 30, "reserve_cap_basis": "assumed"}));
    near(
        price_probed(&assumed, json!({"video_url": CLIP}), Some(95.0)).unwrap(),
        95.0,
    );
}

#[test]
fn catalogue_per_minute_honours_by_adjust_and_bounds() {
    let plain = entry(mini(
        src_inputs(json!({})),
        merge(
            src_price(json!({})),
            json!({"kind": "per_minute", "usd": 5.0}),
        ),
    ))
    .unwrap();
    near(
        quote(
            &plain,
            json!({"video_url": "https://x/v.mp4", "source_seconds": 90}),
        )
        .unwrap()
        .1,
        7.5,
    );
    near(plain.default_estimate(), 5.0 / 60.0);

    let mut ins = src_inputs(json!({}));
    ins.as_array_mut().unwrap().push(json!({"param": "resolution", "json_key": "resolution", "type": "string", "enum": ["480p", "720p"], "required": true}));
    let pricing = merge(
        src_price(json!({})),
        json!({"kind": "per_minute", "usd": 6.0, "by": {"param": "resolution", "values": {"480p": 3.0, "720p": 6.0}},
                "min_billed_s": 60, "round_up_to_s": 15,
                "adjust": [{"when": {"param": "video_url", "present": true}, "add_usd": 0.5}]}),
    );
    let e = entry(mini(ins, pricing)).unwrap();
    let v = "https://x/v.mp4";
    near(
        quote(
            &e,
            json!({"video_url": v, "source_seconds": 100, "resolution": "720p"}),
        )
        .unwrap()
        .1,
        11.0,
    );
    near(
        quote(
            &e,
            json!({"video_url": v, "source_seconds": 30, "resolution": "480p"}),
        )
        .unwrap()
        .1,
        3.5,
    );
    near(e.default_estimate(), 3.5);
    let err = quote(&e, json!({"video_url": v, "source_seconds": 30})).unwrap_err();
    assert_eq!(err.code, "invalid_request");
    assert!(
        err.message.contains("params.resolution is required"),
        "{}",
        err.message
    );
}

fn mp_inputs() -> Value {
    json!([prompt_in(), {"param": "megapixels", "type": "number", "send": false, "default": 1, "min": 0.1, "max": 4}])
}

#[test]
fn catalogue_per_megapixel_tiered_flat_and_constant() {
    let tier = json!({"kind": "per_megapixel", "first_usd": 0.07, "additional_usd": 0.03, "megapixels_param": "megapixels"});
    let e = entry(mini(mp_inputs(), tier)).unwrap();
    for (mp, want) in [
        (1.0, 0.07),
        (2.0, 0.10),
        (4.0, 0.16),
        (0.1, 0.07),
        (2.5, 0.115),
    ] {
        near(quote(&e, json!({"megapixels": mp})).unwrap().1, want);
    }
    near(quote(&e, json!({})).unwrap().1, 0.07);
    near(e.default_estimate(), 0.07);
    assert!(quote(&e, json!({"megapixels": 2}))
        .unwrap()
        .0
        .body
        .get("megapixels")
        .is_none());
    assert_eq!(
        quote(&e, json!({"megapixels": 5})).unwrap_err().code,
        "invalid_request"
    );

    let flat = entry(mini(
        mp_inputs(),
        json!({"kind": "per_megapixel", "usd": 0.006, "megapixels_param": "megapixels"}),
    ))
    .unwrap();
    near(quote(&flat, json!({})).unwrap().1, 0.006);
    near(quote(&flat, json!({"megapixels": 2})).unwrap().1, 0.012);
    let fixed = entry(mini(
        json!([prompt_in()]),
        json!({"kind": "per_megapixel", "usd": 0.006, "megapixels": 1.05}),
    ))
    .unwrap();
    near(quote(&fixed, json!({})).unwrap().1, 0.0063);
    near(fixed.default_estimate(), 0.0063);

    let text_in =
        json!([prompt_in(), {"param": "s", "json_key": "s", "type": "string", "default": "a"}]);
    let no_default = json!([prompt_in(), {"param": "megapixels", "type": "number", "send": false}]);
    for (inputs, pricing, needle) in [
        (
            mp_inputs(),
            json!({"kind": "per_megapixel", "usd": 0.006}),
            "needs megapixels_param or a megapixels constant",
        ),
        (
            mp_inputs(),
            json!({"kind": "per_megapixel", "usd": 0.006, "megapixels_param": "megapixels", "megapixels": 1}),
            "not both",
        ),
        (
            mp_inputs(),
            json!({"kind": "per_megapixel", "first_usd": 0.07, "additional_usd": 0.03, "megapixels": 1}),
            "an input that is not sent must be read by pricing",
        ),
        (
            mp_inputs(),
            json!({"kind": "per_megapixel", "first_usd": 0.07, "additional_usd": 0.03, "megapixels_param": "megapixels", "megapixels": 1}),
            "not both",
        ),
        (
            mp_inputs(),
            json!({"kind": "per_megapixel", "first_usd": 0.07, "additional_usd": 0.03}),
            "a tiered per_megapixel price needs megapixels_param",
        ),
        (
            mp_inputs(),
            json!({"kind": "per_megapixel", "first_usd": 0.07, "megapixels_param": "megapixels"}),
            "either `usd` or both",
        ),
        (
            mp_inputs(),
            json!({"kind": "per_megapixel", "usd": 0.006, "first_usd": 0.07, "additional_usd": 0.03, "megapixels_param": "megapixels"}),
            "either `usd` or both",
        ),
        (
            mp_inputs(),
            json!({"kind": "per_megapixel", "usd": 0.006, "megapixels_param": "ghost"}),
            "not a declared input",
        ),
        (
            mp_inputs(),
            json!({"kind": "per_megapixel", "usd": 0.006, "megapixels_param": "prompt"}),
            "not a declared input",
        ),
        (
            text_in,
            json!({"kind": "per_megapixel", "usd": 0.006, "megapixels_param": "s"}),
            "must be an integer or number",
        ),
        (
            no_default,
            json!({"kind": "per_megapixel", "usd": 0.006, "megapixels_param": "megapixels"}),
            "which has no default and is not required",
        ),
        (
            mp_inputs(),
            json!({"kind": "per_megapixel", "usd": 0.006, "megapixels": -1}),
            "field `pricing.megapixels`: must be a finite amount",
        ),
    ] {
        rejects(mini(inputs, pricing), needle);
    }
}

fn json_in(extra: Value) -> Value {
    merge(
        json!({"param": "extra", "json_key": "extra", "type": "json", "max_bytes": 64}),
        extra,
    )
}

#[test]
fn catalogue_json_input_is_never_priced_conditioned_or_given_a_role() {
    let flat = json!({"kind": "flat", "usd": 1.0});
    let mut missing = json_in(json!({}));
    missing.as_object_mut().unwrap().remove("max_bytes");
    rejects(
        mini(json!([prompt_in(), missing]), flat.clone()),
        "needs max_bytes from 1 to 65536",
    );
    for (extra, needle) in [
        (
            json!({"max_bytes": 65537}),
            "needs max_bytes from 1 to 65536",
        ),
        (json!({"max_bytes": 0}), "needs max_bytes from 1 to 65536"),
        (
            json!({"role": "video"}),
            "a role needs type url or url_list",
        ),
        (
            json!({"enum": [{"a": 1}]}),
            "url and json inputs take no enum",
        ),
        (json!({"min": 1}), "min and max need type integer or number"),
        (
            json!({"default": {"k": "x".repeat(100)}}),
            "field `inputs[1].default`",
        ),
        (json!({"send": false}), "must be read by pricing"),
    ] {
        rejects(
            mini(json!([prompt_in(), json_in(extra)]), flat.clone()),
            needle,
        );
    }
    let string_with_bytes =
        json!({"param": "s", "json_key": "s", "type": "string", "max_bytes": 10});
    rejects(
        mini(json!([prompt_in(), string_with_bytes]), flat.clone()),
        "only json inputs take max_bytes",
    );
    let ins = json!([prompt_in(), json_in(json!({"default": {"a": 1}}))]);
    rejects(
        mini(
            ins.clone(),
            json!({"kind": "per_second", "usd": 1, "seconds_param": "extra"}),
        ),
        "must be an integer, number or enum_seconds",
    );
    rejects(
        mini(
            ins.clone(),
            json!({"kind": "per_item", "usd": 1, "count_param": "extra"}),
        ),
        "must be an integer or number",
    );
    rejects(
        mini(
            ins.clone(),
            json!({"kind": "flat", "usd": 1, "adjust": [{"when": {"param": "extra", "equals": {"a": 1}}, "multiply": 2}]}),
        ),
        "cannot be tested with equals",
    );
    // `present` is allowed on a json input (non-empty array or object); the value is still never priced by equality.
    let e = entry(mini(ins, json!({"kind": "flat", "usd": 1, "adjust": [{"when": {"param": "extra", "present": true}, "multiply": 2}]}))).unwrap();
    near(quote(&e, json!({})).unwrap().1, 2.0);
    near(quote(&e, json!({"extra": {}})).unwrap().1, 1.0);
    near(quote(&e, json!({"extra": []})).unwrap().1, 1.0);
    near(quote(&e, json!({"extra": [1]})).unwrap().1, 2.0);
}

#[test]
fn catalogue_non_finite_and_negative_amounts_are_refused_at_load_and_at_price() {
    let base = entry(mini(
        json!([prompt_in(), seconds_in(json!(["5"]))]),
        per_s(),
    ))
    .unwrap();
    let check = |pricing: Pricing| {
        let mut e = base.clone();
        e.pricing = pricing;
        e.validate().unwrap_err()
    };
    let flat = |usd: f64, adjust: Vec<Adjust>| Pricing::Flat { usd, adjust };
    for usd in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.01] {
        assert!(
            check(flat(usd, vec![])).contains("finite amount of at least 0"),
            "{usd}"
        );
    }
    let adj = |multiply: Option<f64>, add_usd: Option<f64>| Adjust {
        when: When {
            param: "duration".into(),
            equals: Some(json!("5")),
            present: None,
        },
        multiply,
        add_usd,
    };
    for bad in [f64::NAN, f64::INFINITY, -1.0] {
        assert!(
            check(flat(1.0, vec![adj(Some(bad), None)])).contains("multiply"),
            "{bad}"
        );
        assert!(
            check(flat(1.0, vec![adj(None, Some(bad))])).contains("add_usd"),
            "{bad}"
        );
    }
    let timed = |min: Option<f64>, max: Option<f64>, round: Option<f64>| Pricing::PerSecond {
        usd: 1.0,
        seconds_param: "duration".into(),
        by: None,
        min_billed_s: min,
        max_billed_s: max,
        round_up_to_s: round,
        derived: None,
        adjust: vec![],
    };
    assert!(check(timed(Some(f64::NAN), None, None)).contains("min_billed_s"));
    assert!(check(timed(None, Some(f64::INFINITY), None)).contains("max_billed_s"));
    assert!(check(timed(None, None, Some(f64::NAN))).contains("round_up_to_s"));
    assert!(check(timed(None, None, Some(0.0))).contains("round_up_to_s"));
    let mp = |usd: Option<f64>, megapixels: Option<f64>| Pricing::PerMegapixel {
        usd,
        first_usd: None,
        additional_usd: None,
        megapixels_param: None,
        megapixels,
        derived: None,
        adjust: vec![],
    };
    assert!(check(mp(Some(f64::NAN), Some(1.0))).contains("pricing.usd"));
    assert!(check(mp(Some(1.0), Some(f64::INFINITY))).contains("pricing.megapixels"));

    // At price time a value that is negative, or that overflows the amount, is refused.
    let num_in =
        json!({"param": "duration", "json_key": "duration", "type": "number", "default": 5});
    let e = entry(mini(
        json!([prompt_in(), num_in]),
        json!({"kind": "per_second", "usd": 10.0, "seconds_param": "duration"}),
    ))
    .unwrap();
    assert_eq!(
        quote(&e, json!({"duration": -5})).unwrap_err().code,
        "invalid_request"
    );
    assert_eq!(
        quote(&e, json!({"duration": 1e308})).unwrap_err().code,
        "invalid_request"
    );
    near(quote(&e, json!({"duration": 0})).unwrap().1, 0.0);
    assert_eq!(
        e.price(&BTreeMap::new()).unwrap_err().code,
        "invalid_request"
    );
}

// ---- derived price bases (2026-10-12): characters, megapixels from the sent size, nested size ----

/// Prepare then price one request with an explicit prompt, in the entry's own kind.
fn say(e: &Entry, text: &str, params: Value) -> Result<(Prepared, f64), ProviderError> {
    let r = GenRequest {
        kind: e.kind,
        provider: e.provider.clone(),
        model: e.model.clone(),
        prompt: text.into(),
        params,
    };
    let p = e.prepare(&r)?;
    let usd = e.price(&p.values)?;
    Ok((p, usd))
}

fn obj(k: &str, v: Value) -> Value {
    let mut o = json!({});
    o[k] = v;
    o
}

fn tts(max_len: Value, pricing_extra: Value) -> Value {
    let mut prompt =
        json!({"param": "prompt", "json_key": "text", "type": "string", "required": true});
    if !max_len.is_null() {
        prompt["max_len"] = max_len;
    }
    let style = json!({"param": "style", "json_key": "style", "type": "string", "max_len": 3});
    let pricing = merge(
        json!({"kind": "per_character", "usd": 0.01, "text_param": "prompt"}),
        pricing_extra,
    );
    let mut v = mini(json!([prompt, style]), pricing);
    v["kind"] = json!("voice");
    v
}

#[test]
fn catalogue_per_character_prices_the_sent_text_in_unicode_scalars() {
    let e = entry(tts(json!(2000), json!({}))).unwrap();
    let (p, usd) = say(&e, &"a".repeat(1000), json!({})).unwrap();
    near(usd, 0.01);
    assert_eq!(
        p.body["text"].as_str().unwrap().len(),
        1000,
        "the priced text is the sent text"
    );
    near(say(&e, "a", json!({})).unwrap().1, 0.00001);
    near(say(&e, &"a".repeat(2000), json!({})).unwrap().1, 0.02);
    // Characters are Unicode scalar values, not bytes: 2-byte and 4-byte characters count once.
    near(say(&e, &"\u{e9}".repeat(1000), json!({})).unwrap().1, 0.01);
    near(
        say(&e, &"\u{1f600}".repeat(500), json!({})).unwrap().1,
        0.005,
    );
    near(say(&e, "e\u{301}", json!({})).unwrap().1, 0.00002);
    // Over the cap is refused before submit, counted in scalars (2001 four-byte characters, 8004 bytes).
    for text in ["a".repeat(2001), "\u{1f600}".repeat(2001)] {
        let err = say(&e, &text, json!({})).unwrap_err();
        assert_eq!(err.code, "invalid_request");
        assert!(
            err.message
                .contains("params.prompt is 2001 characters; the limit is 2000"),
            "{}",
            err.message
        );
    }
    // Any string input may carry a cap, not only the prompt.
    say(&e, "x", obj("style", json!("abc"))).unwrap();
    let err = say(&e, "x", obj("style", json!("abcd"))).unwrap_err();
    assert!(
        err.message
            .contains("params.style is 4 characters; the limit is 3"),
        "{}",
        err.message
    );
    // A caller cannot state a length or a count: no such input exists.
    for k in ["thousand_chars", "chars", "characters", "count"] {
        let err = say(&e, "x", obj(k, json!(0.001))).unwrap_err();
        assert!(
            err.message.contains("is not an input of this model"),
            "{k}: {}",
            err.message
        );
    }
    // Empty text is never priced as free.
    assert_eq!(say(&e, "", json!({})).unwrap_err().code, "invalid_request");
    assert_eq!(
        e.price(&BTreeMap::new()).unwrap_err().code,
        "invalid_request"
    );
    // The advertised estimate assumes 1000 characters, `est_chars` when given, never above the cap.
    near(e.default_estimate(), 0.01);
    near(
        entry(tts(json!(2000), json!({"est_chars": 250})))
            .unwrap()
            .default_estimate(),
        0.0025,
    );
    near(
        entry(tts(json!(400), json!({})))
            .unwrap()
            .default_estimate(),
        0.004,
    );
    rejects(
        tts(json!(400), json!({"est_chars": 401})),
        "field `pricing.est_chars`",
    );
    rejects(
        tts(json!(400), json!({"est_chars": 0})),
        "field `pricing.est_chars`",
    );
    // Reported by `media modalities`.
    let d = e.describe(today());
    assert_eq!(d["pricing"]["kind"], "per_character");
    assert_eq!(
        (
            d["pricing"]["chars_param"].clone(),
            d["pricing"]["unit_chars"].clone(),
            d["pricing"]["chars_counted_as"].clone(),
            d["pricing"]["chars_stated_by_caller"].clone()
        ),
        (
            json!("prompt"),
            json!(1000),
            json!("unicode_scalar_values"),
            json!(false)
        )
    );
    assert_eq!(d["prompt_max_len"], 2000);
    assert_eq!(
        d["settings"][0],
        json!({"param": "style", "type": "string", "required": false, "max_len": 3})
    );
}

#[test]
fn catalogue_derived_seconds_load_rules_and_report() {
    let cap = json!({"reserve_cap_seconds": 30, "reserve_cap_basis": "stated"});
    let edit = |hint: Value, derived: Value| mini(derived_inputs(hint), derived_price(derived));
    entry(edit(json!({}), cap.clone())).unwrap();
    rejects(edit(json!({"required": true}), cap.clone()), "only a hint");
    rejects(
        edit(json!({"send": true, "json_key": "s"}), cap.clone()),
        "only a hint",
    );
    rejects(edit(json!({"default": 5}), cap.clone()), "only a hint");
    rejects(
        edit(
            json!({"type": "string", "min": null, "max": null}),
            cap.clone(),
        ),
        "must be an integer or number",
    );
    rejects(
        edit(json!({}), json!({"source_param": "ghost"})),
        "is not a declared input",
    );
    rejects(
        edit(json!({}), json!({"reserve_cap_seconds": 30})),
        "needs its basis",
    );
    rejects(
        edit(json!({}), json!({"reserve_cap_basis": "assumed"})),
        "a basis without reserve_cap_seconds",
    );
    rejects(
        edit(
            json!({}),
            json!({"reserve_cap_seconds": 0, "reserve_cap_basis": "assumed"}),
        ),
        "above 0",
    );
    rejects(
        edit(
            json!({}),
            json!({"reserve_cap_seconds": 30, "reserve_cap_basis": "guessed"}),
        ),
        "unknown variant",
    );
    rejects(
        edit(
            json!({}),
            json!({"reserve_cap_seconds": 30, "reserve_cap_basis": "stated", "seconds": 5}),
        ),
        "unknown field",
    );
    let source = |patch: Value| {
        let mut v = edit(json!({}), cap.clone());
        let s = merge(v["inputs"][1].clone(), patch);
        v["inputs"][1] = s;
        v
    };
    rejects(source(json!({"required": false})), "is not required");
    rejects(source(json!({"role": "mask"})), "role video or audio");
    rejects(
        source(json!({"type": "string", "role": null})),
        "role video or audio",
    );
    let e = entry(source(json!({"role": "audio"}))).unwrap();
    near(
        price_probed(&e, json!({"video_url": CLIP}), None).unwrap(),
        30.0,
    );
    // The hint may be dropped from the entry's inputs only if pricing no longer reads it, which it always does.
    let mut gone = edit(json!({}), cap.clone());
    gone["inputs"].as_array_mut().unwrap().pop();
    rejects(gone, "is not a declared input");

    let d = derived_entry(cap).describe(today());
    let p = &d["pricing"];
    assert_eq!(p["seconds_stated_by_caller"], false);
    assert_eq!(p["seconds_derived_from"], "video_url");
    assert_eq!(
        (
            p["seconds_hint_param"].clone(),
            p["seconds_hint_priced"].clone()
        ),
        (json!("source_seconds"), json!(false))
    );
    assert_eq!(
        (
            p["reserve_cap_seconds"].clone(),
            p["reserve_cap_basis"].clone()
        ),
        (json!(30.0), json!("stated"))
    );
    assert_eq!(
        (
            p["unmeasured_source_reserves"].clone(),
            p["measured_source_rounds_up_to_s"].clone()
        ),
        (json!("reserve_cap_seconds"), json!(1.0))
    );
    let hint = d["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["param"] == "source_seconds")
        .unwrap();
    assert_eq!(
        (hint["required"].clone(), hint["sent"].clone()),
        (json!(false), json!(false))
    );
    let d = derived_entry(json!({"reserve_cap_seconds": 600, "reserve_cap_basis": "assumed"}))
        .describe(today());
    assert_eq!(d["pricing"]["reserve_cap_basis"], "assumed");
    let d = derived_entry(json!({})).describe(today());
    assert_eq!(
        (
            d["pricing"]["unmeasured_source_reserves"].clone(),
            d["pricing"]["reserve_cap_seconds"].clone()
        ),
        (json!("refused"), Value::Null)
    );
}

#[test]
fn catalogue_embedded_derived_entries_declare_their_caps() {
    let c = Catalogue::load(
        EMBEDDED,
        &scratch("embedded-derived").join("models.json"),
        &crate::providers::is_builtin,
    );
    assert!(c.errors().is_empty(), "{:?}", c.errors());
    // (provider, model, source input, cap seconds, where the cap comes from)
    let table = [
        (
            "fal",
            "fal-ai/kling-video/v3/pro/motion-control",
            "video_url",
            30.0,
            "stated",
        ),
        (
            "fal",
            "fal-ai/kling-video/v3/standard/motion-control",
            "video_url",
            30.0,
            "stated",
        ),
        (
            "wavespeed",
            "kwaivgi/kling-v3.0-std/motion-control",
            "video",
            30.0,
            "stated",
        ),
        (
            "wavespeed",
            "kwaivgi/kling-v3.0-pro/motion-control",
            "video",
            30.0,
            "stated",
        ),
        (
            "wavespeed",
            "wavespeed-ai/wan-2.2/animate-2",
            "video",
            120.0,
            "stated",
        ),
        (
            "fal",
            "fal-ai/sync-lipsync/v2/pro",
            "video_url",
            600.0,
            "assumed",
        ),
        (
            "fal",
            "fal-ai/bytedance/omnihuman/v1.5",
            "audio_url",
            60.0,
            "assumed",
        ),
        (
            "fal",
            "bytedance/omnihuman/v2",
            "audio_url",
            60.0,
            "assumed",
        ),
        ("fal", "veed/fabric-1.0", "audio_url", 60.0, "assumed"),
        ("fal", "veed/fabric-1.0/fast", "audio_url", 60.0, "assumed"),
        (
            "wavespeed",
            "bytedance/avatar-omni-human-1.5",
            "audio",
            60.0,
            "assumed",
        ),
        ("wavespeed", "veed/fabric-1.0", "audio", 60.0, "assumed"),
        (
            "wavespeed",
            "wavespeed-ai/seedvr2/video",
            "video",
            600.0,
            "stated",
        ),
    ];
    for (provider, model, source, cap, basis) in table {
        let e = c.find(provider, model).unwrap();
        let p = e.describe(today())["pricing"].clone();
        assert_eq!(e.derived_source_param(), Some(source), "{model}");
        assert_eq!(
            (
                p["reserve_cap_seconds"].clone(),
                p["reserve_cap_basis"].clone()
            ),
            (json!(cap), json!(basis)),
            "{model}"
        );
        assert_eq!(p["seconds_stated_by_caller"], false, "{model}");
        // The stated hint is the only unsent input, it is optional, and it is never part of the body.
        let hint = e.input("source_seconds").unwrap();
        assert!(
            !hint.send && !hint.required && hint.default.is_none(),
            "{model}"
        );
    }
    // The stated caps equal the largest length the entry's own hint accepts.
    for (model, max) in [
        ("fal-ai/kling-video/v3/pro/motion-control", 30.0),
        ("wavespeed-ai/wan-2.2/animate-2", 120.0),
    ] {
        let e = c.entries().iter().find(|e| e.model == model).unwrap();
        assert_eq!(e.input("source_seconds").unwrap().max, Some(max), "{model}");
    }
}

fn sized(images: bool) -> Value {
    let dim = |p: &str| json!({"param": p, "json_key": p, "nest": "image_size", "type": "integer", "default": 1024, "min": 512, "max": 2048});
    let mut derived = json!({"size": {"from": "width_height", "width_param": "width", "height_param": "height"}, "rounding": "assumed"});
    if images {
        derived["input_images"] = json!({"param": "image_urls", "megapixels_each": 1.0});
    }
    let inputs = json!([
        prompt_in(),
        {"param": "image_urls", "json_key": "image_urls", "type": "url_list", "role": "reference", "max_items": 4},
        dim("width"),
        dim("height"),
        {"param": "loras", "json_key": "loras", "type": "json", "max_bytes": 512}
    ]);
    let pricing = json!({"kind": "per_megapixel", "usd": 0.021, "derived": derived,
            "adjust": [{"when": {"param": "loras", "present": true}, "multiply": 2.5}]});
    let mut v = mini(inputs, pricing);
    v["kind"] = json!("image");
    v
}

#[test]
fn catalogue_per_megapixel_derives_megapixels_from_the_sent_size() {
    let e = entry(sized(false)).unwrap();
    // 1024 x 1024 = 1.048576 MP, rounded up to 0.01 MP = 1.05 MP, at $0.021.
    let (p, usd) = say(&e, "p", json!({})).unwrap();
    near(usd, 0.02205);
    near(e.default_estimate(), 0.02205);
    assert_eq!(
        p.body["image_size"],
        json!({"width": 1024, "height": 1024}),
        "the size is sent nested, as the provider takes it"
    );
    assert!(p.body.get("width").is_none() && p.body.get("height").is_none());
    for (w, h, mp) in [
        (2048, 2048, 4.20),
        (512, 512, 0.27),
        (1000, 1000, 1.00),
        (1920, 1080, 2.08),
        (1536, 1024, 1.58),
        (512, 2048, 1.05),
    ] {
        let (p, usd) = say(&e, "p", json!({"width": w, "height": h})).unwrap();
        near(usd, 0.021 * mp);
        assert_eq!(p.body["image_size"], json!({"width": w, "height": h}));
    }
    // A size the provider would refuse is refused here, so the priced size is always the sent size.
    for (k, v, needle) in [
        ("width", json!(3000), "must be at most 2048"),
        ("height", json!(511), "must be at least 512"),
        ("width", json!(1024.5), "must be an integer"),
        ("width", json!("1024"), "must be an integer"),
    ] {
        let err = say(&e, "p", obj(k, v)).unwrap_err();
        assert!(err.message.contains(needle), "{k}: {}", err.message);
    }
    // No number the caller states can move the price.
    for k in ["megapixels", "lora_size_class", "thousand_chars"] {
        let err = say(&e, "p", obj(k, json!(0.001))).unwrap_err();
        assert!(
            err.message.contains("is not an input of this model"),
            "{k}: {}",
            err.message
        );
    }
    // A LoRA's file size is unknowable: any LoRA reserves at the highest multiplier (2.5), none at 1.
    near(
        say(
            &e,
            "p",
            obj(
                "loras",
                json!([{"path": "https://x/l.safetensors", "scale": 1}]),
            ),
        )
        .unwrap()
        .1,
        0.02205 * 2.5,
    );
    near(
        say(
            &e,
            "p",
            obj("loras", json!({"path": "https://x/l.safetensors"})),
        )
        .unwrap()
        .1,
        0.02205 * 2.5,
    );
    near(say(&e, "p", obj("loras", json!([]))).unwrap().1, 0.02205);
    let err = say(
        &e,
        "p",
        json!({"lora_size_class": "up_to_2gb", "loras": [{"path": "x"}]}),
    )
    .unwrap_err();
    assert!(
        err.message.contains("is not an input of this model"),
        "{}",
        err.message
    );

    // Input images: a declared megapixel each, counted from the URLs actually sent, then the LoRA multiplier.
    let e = entry(sized(true)).unwrap();
    let urls = |n: usize| {
        json!((0..n)
            .map(|i| format!("https://x/{i}.png"))
            .collect::<Vec<_>>())
    };
    near(say(&e, "p", json!({})).unwrap().1, 0.021 * 1.05);
    near(
        say(&e, "p", obj("image_urls", urls(3))).unwrap().1,
        0.021 * (1.05 + 3.0),
    );
    near(
        say(
            &e,
            "p",
            json!({"image_urls": urls(2), "loras": [{"path": "x"}], "width": 1536, "height": 1024}),
        )
        .unwrap()
        .1,
        0.021 * (1.58 + 2.0) * 2.5,
    );
    assert_eq!(
        say(&e, "p", obj("image_urls", urls(5))).unwrap_err().code,
        "invalid_request",
        "over max_items"
    );

    // A stated step replaces the default; the marking is reported.
    let mut v = sized(false);
    v["pricing"]["derived"]["round_up_to_mp"] = json!(0.5);
    v["pricing"]["derived"]["rounding"] = json!("stated");
    let e = entry(v).unwrap();
    near(say(&e, "p", json!({})).unwrap().1, 0.021 * 1.5);
    near(
        say(&e, "p", json!({"width": 1000, "height": 1000}))
            .unwrap()
            .1,
        0.021 * 1.0,
    );
    let d = e.describe(today());
    assert_eq!(
        (
            d["pricing"]["rounding"].clone(),
            d["pricing"]["round_up_to_mp"].clone()
        ),
        (json!("stated"), json!(0.5))
    );

    // Tiered rates work on the derived total: 2048 x 2048 = 4.20 MP.
    let mut v = sized(false);
    v["pricing"] = json!({"kind": "per_megapixel", "first_usd": 0.07, "additional_usd": 0.03,
            "derived": {"size": {"from": "width_height", "width_param": "width", "height_param": "height"}, "rounding": "assumed"}});
    let e = entry(v).unwrap();
    near(
        say(&e, "p", json!({"width": 2048, "height": 2048}))
            .unwrap()
            .1,
        0.07 + 0.03 * 3.2,
    );

    // Reported by `media modalities`: derived, never caller-stated, and the rounding is assumed.
    let d = entry(sized(true)).unwrap().describe(today());
    assert_eq!(d["pricing"]["kind"], "per_megapixel");
    assert_eq!(d["pricing"]["megapixels_stated_by_caller"], false);
    assert_eq!(
        d["pricing"]["megapixels_derived_from"],
        json!({"width": "width", "height": "height"})
    );
    assert_eq!(
        (
            d["pricing"]["rounding"].clone(),
            d["pricing"]["round_up_to_mp"].clone()
        ),
        (json!("assumed"), json!(0.01))
    );
    assert_eq!(
        d["pricing"]["input_images"],
        json!({"param": "image_urls", "megapixels_each": 1.0})
    );
    // The older caller-stated form says so.
    let d = entry(mini(
        mp_inputs(),
        json!({"kind": "per_megapixel", "usd": 0.006, "megapixels_param": "megapixels"}),
    ))
    .unwrap()
    .describe(today());
    assert_eq!(
        (
            d["pricing"]["megapixels_param"].clone(),
            d["pricing"]["megapixels_stated_by_caller"].clone()
        ),
        (json!("megapixels"), json!(true))
    );
}

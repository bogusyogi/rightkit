# Changelog

## 0.2.4

- **Changed:** the `rightkit_dictation_kws_*` functions forward to `rightkit_asr::kws_ffi` (same settings). The library also exports the `rightkit_asr_kws_*` symbols, and the not-bound error names `rightkit_asr_kws_runtime_init`. Not compiled. (RightKit audit C5)

- `configure_brand_homophones`: a Rust host installs its static brand table without encoding it as JSON. Additive. Written, not compiled.
- On iOS, `rightkit_dictation_kws_runtime_init` returns an error when ort already holds another API binding, instead of ignoring the refusal. Needs the `rightkit-asr` release that adds `static_ort`.
- New off-by-default feature `session`: a UniFFI `DictationCore` for Kotlin shells (model load, bounded 16 kHz PCM session, conditioning and greedy Parakeet TDT decode, BYOK polish over the `rightkit-llm` preset table; model id, instruction and user agent come from the host). Kotlin package `com.orthiclabs.rightkit.dictation.core`. Not compiled or run yet.
- The wake-word result call is documented as it behaves: it returns the oldest unreported detection, so call until `keyword` is empty (#1529).

- `rightkit-asr` requirement raised to 0.6.0.

## 0.2.2

- `polish_with_brand` and `strip_kws_onset_cut_residue`: Rust entry points for hosts that export their own C symbols. (bogusyogi/heardright#349)

## 0.2.1

- ABI delta for the HeardRight iOS adoption (no existing symbol or layout changed):
  - New `rightkit_dictation_configure_brand_homophones_json`: installs a process-wide brand homophone table that `rightkit_dictation_polish` applies (HeardRight's L0 polish repairs its product name; 0.2.0 had no way to). Without a call, polish is byte-identical to 0.2.0.
  - New cargo feature `kws` (default on): gates `kws` module & direct optional `rightkit-onnx` dependency. `default-features = false` omits `rightkit_dictation_kws_*` exports; detokenization still requires `rightkit-asr` with transitive `rightkit-onnx/session` & `ort` dependencies.
  - New source-reviewed header `include/rightkit_dictation.h` (proposed `cbindgen.toml`; reproduction unverified), shipped in the package: KWS declarations sit under `RIGHTKIT_DICTATION_KWS`, pointers carry `_Nullable`, ownership and return codes are documented. Shells use this header instead of keeping their own copy.

- Configuration validates complete owned input before retaining one table; malformed or losing concurrent attempts release temporary allocations.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-asr` 0.4 -> 0.5, `rightkit-dictation-core` 0.2 -> 0.3, `rightkit-onnx` 0.2 -> 0.3. 0.1.0 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.0 in place (#1572). No source change in this crate since 0.1.0.

## Unreleased

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from HeardRight. C symbols renamed to `rightkit_dictation_*`.
- `kws` module: C surface for streaming keyword spotting, moved from HeardRight `heardright_core::kws_ffi`. Env switches for its asset-gated test are `RIGHTKIT_TEST_KWS_DIR`, `RIGHTKIT_TEST_ORT_DYLIB`, `RIGHTKIT_TEST_KWS_KEYWORDS`, `RIGHTKIT_TEST_KWS_WAV`, `RIGHTKIT_TEST_KWS_EXPECT`.

# rightkit-kws

Streaming keyword spotting on a Zipformer2 transducer, run on ONNX Runtime through
`rightkit-onnx`. A Rust port of the Sherpa-ONNX keyword spotter. `rightkit-asr`
re-exports it as `rightkit_asr::kws`.

## Use

`KeywordSpotter` holds the three model sessions and the keyword graph;
`KeywordStream` holds one audio stream. See the crate documentation for a full example.
Bind ONNX Runtime through `rightkit-onnx` before creating a spotter.

## Cargo features

| Feature | Default | Enables |
|---|---|---|
| `kws-ffi` | no | C ABI (`kws_ffi`, `rightkit_asr_kws_*` symbols). The header ships in `rightkit-asr` as `include/rightkit_asr_kws.h`. |

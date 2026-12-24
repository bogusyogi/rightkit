# rightkit-reframe

Tracked 9:16 reframe for Right Suite video apps: ONNX face detection (YuNet; CoreML, DirectML or CPU), subject tracking, a smoothed crop path, and approval-gated crop plans.

Moved into RightKit from `cutright-reframe` (CutRight) on 2026-11-01.

A project keeps one plan file per source and target aspect (`store`). With the `engine-commands` feature, `cmd` serves the `reframe.*` commands and the framing step of a delivery render; the host supplies its engine environment, model folder, app id and saved framing policy.

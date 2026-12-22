export const RENAMED_AWAY = new Map([
  ["rightkit-shell", "rightkit-tauri-shell"],
  ["rightkit-tauri", "rightkit-device"],
  // `rightkit-control` was the QA driver's first name (later `rightkit-qa-driver`, since deleted). Since ADR-0005 revision 6 the name is
  // the control service every app ships (public door, owner door), so it is a live crate, not a renamed one.
  ["rightkit-jobs", "rightkit-job-queue"],
  ["rightkit-process", "rightkit-child-process"],
  ["rightkit-framed-sidecar", "rightkit-sidecar"],
  ["rightkit-secrets", "rightkit-credentials"],
  ["rightkit-settings", "rightkit-app-settings"],
  ["rightkit-ort", "rightkit-onnx"],
  ["rightkit-media", "rightkit-ffmpeg"],
  ["rightkit-watch", "rightkit-file-watch"],
  ["rightkit-scenario", "rightkit-workflow"],
  ["rightkit-qts", "rightkit-tts-qwen"],
  ["rightkit-qts-ggml-sys", "rightkit-tts-qwen-sys"],
  ["rightkit-qts-ggml", null],
  ["rightkit-qa-driver", null], // the old QA driver, deleted 23 December 2026: no app used it
]);

export const RENAMED_AWAY_NPM = new Map([
  ["@rightkit/git", "@rightkit/ci"],
  ["@rightkit/updates", "@rightkit/app-update"],
  ["@rightkit/shell", "@rightkit/tauri-shell"],
  ["@rightkit/app-shell", "@rightkit/react-shell"],
]);

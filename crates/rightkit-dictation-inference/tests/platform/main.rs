//! Checks of what one operating system does differently, in one test program.
//! `mac_vad_startup` is the only one that sets up ONNX Runtime, which a process can do once.
mod mac_vad_startup;
mod windows_detok_parity;

//! One program for the tests that change nothing shared by their process, so the crate links once for them all.
mod atomic_create_parents;
mod owned_temp_sweep;
mod owner_append;
mod owner_executable;
mod owner_read;
mod owner_report;
mod owner_sweep;
mod owner_verified;
mod publish_download_e2e;
mod publish_download_threat;
mod publish_file;
mod publish_first_free;

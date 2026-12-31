use crate::api::AutomationCtx;
use rightkit_bot_messaging::RemoteChannelAdapter;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::warn;

use super::execution::sanitize_id;
use super::model::{DeliveryOutcome, DeliveryTarget, ScheduleEntry};
use super::time::current_epoch_millis;

#[path = "delivery/targets.rs"]
mod targets;
pub(super) use targets::*;
#[path = "delivery/remote.rs"]
mod remote;
use remote::*;
#[path = "delivery/files.rs"]
mod files;
pub(super) use files::*;
// Last: its test module must come after every other item in this file.
#[path = "delivery/telegram.rs"]
mod telegram;
pub(super) use telegram::*;

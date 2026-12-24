//! The per-OS backend contract. The engine (ids, freshness guard, tier ladder,
//! safety, evidence, delivery) is generic over this trait; `macos` and `windows` implement it with
//! the real accessibility, event, capture, and clipboard APIs.

use crate::keys::Chord;
use crate::model::*;
use crate::proof::FieldText;
use crate::secret::{FieldOrigin, Secret};
use std::path::Path;

/// A low-level input event for tiers 3 and 4.
#[derive(Debug, Clone, PartialEq)]
pub enum InputEvent {
    /// Unicode text, delivered as key events (never the clipboard).
    Text(String),
    Key(Chord),
    Click {
        x: f64,
        y: f64,
        button: Button,
        count: u32,
    },
    Scroll {
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
    },
    /// Left button down at `from`, `steps` evenly spaced moves with it held (the last lands on
    /// `to`), button up at `to`. `steps` is already within `1..=MAX_DRAG_STEPS`.
    Drag {
        from: (f64, f64),
        to: (f64, f64),
        steps: u32,
    },
}

/// Clipboard state held across a paste transaction. `lossless` is false when
/// the clipboard carries formats this snapshot cannot restore, in which case a
/// destructive paste must be refused.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipSnapshot {
    pub text: Option<String>,
    pub lossless: bool,
    pub change: u64,
    pub formats: usize,
}

pub trait Platform: Send + Sync + 'static {
    /// A retained accessibility element (AXUIElement / IUIAutomationElement).
    type El: Clone + Send + Sync;

    fn kind(&self) -> PlatformKind;
    fn status(&self) -> Status;

    // ---- observe
    fn apps(&self) -> Vec<AppInfo>;
    fn app(&self, pid: i32) -> Option<AppInfo> {
        self.apps().into_iter().find(|a| a.pid == pid)
    }
    fn windows(&self, on_screen_only: bool) -> Vec<WindowInfo>;
    fn frontmost(&self) -> Option<FrontApp>;
    /// Wake web/Electron accessibility trees (macOS AXManualAccessibility).
    fn wake(&self, _pid: i32) {}
    fn root(&self, target: &Target) -> Result<Self::El>;
    /// `None` when the element no longer exists.
    fn read(&self, el: &Self::El) -> Option<RawNode>;
    /// [`Platform::read`] for a node of a passive snapshot (`Automation::snapshot_passive`,
    /// `screenshot_report_passive`). The default is `read`; macOS also surfaces `AXHelp` (never
    /// for a secure node) and Windows fails closed on any unreadable property.
    fn read_passive(&self, el: &Self::El) -> Option<RawNode> {
        self.read(el)
    }
    fn children(&self, el: &Self::El) -> Vec<Self::El>;
    /// [`Platform::children`] for the walk of a passive snapshot: `None` when the children
    /// cannot be listed, which the walk reports as truncated rather than as a leaf. The default
    /// is `children`, which cannot tell the two apart; Windows overrides it.
    fn children_passive(&self, el: &Self::El) -> Option<Vec<Self::El>> {
        Some(self.children(el))
    }
    /// Deepest focused element of the app, resolved to an editable editor when
    /// the focus sits on a container.
    fn focused(&self, pid: i32) -> Result<Option<Self::El>>;
    fn same(&self, a: &Self::El, b: &Self::El) -> bool;
    fn window_of(&self, el: &Self::El) -> Option<u64>;
    fn capture(&self, window_id: u64, path: &Path) -> Result<()>;

    // ---- tier 1: semantic
    /// Perform `Press`, `SetValue`, `Scroll`, or `Focus` semantically. Returns a
    /// short detail naming the API used. `Unsupported` means "go up a tier".
    fn semantic(&self, el: &Self::El, action: &Action) -> Result<String>;
    fn menu_press(&self, pid: i32, path: &[String]) -> Result<()>;

    // ---- text proof and native write (delivery)
    fn field_text(&self, el: &Self::El) -> Option<FieldText>;
    /// Selection-exact native write is possible for this element: a real
    /// native text control, not web/rich-editor content, value readable.
    fn native_write_capable(&self, el: &Self::El) -> bool;
    fn native_write(&self, el: &Self::El, text: &str) -> Result<()>;

    // ---- secret fill (`Action::FillSecret`)
    /// Where the field lives: the web origin of its document, a native control, or unknown.
    /// Read-only. The default is `Unknown`, which the engine refuses.
    fn field_origin(&self, _el: &Self::El) -> FieldOrigin {
        FieldOrigin::Unknown
    }
    /// Write `secret` into the field's value through the accessibility API, replacing the whole
    /// value. Never keystrokes or the clipboard. Does not read the value back.
    fn secret_write(&self, _el: &Self::El, _secret: &Secret) -> Result<()> {
        Err(Error::Unsupported("no secret write on this platform"))
    }

    // ---- tier 3: targeted events (never the global queue)
    fn post(&self, pid: i32, window: Option<u64>, ev: &InputEvent) -> Result<()>;

    // ---- tier 4: foreground
    fn activate(&self, pid: i32) -> bool;
    /// Bring the app forward with this one of its windows on top.
    fn activate_window(&self, pid: i32, window: u64) -> bool;
    fn foreground(&self, pid: i32, ev: &InputEvent) -> Result<()>;

    // ---- clipboard transaction (tier 4 paste)
    fn clip_snapshot(&self) -> Option<ClipSnapshot>;
    /// True when the clipboard's writer marked it concealed or transient, so no copy of it may
    /// outlive the paste. Windows marks are formats a snapshot already counts as lossy.
    fn clip_marked_private(&self) -> bool {
        false
    }
    /// Stage text; returns the change token after the write.
    fn clip_write(&self, text: &str) -> Option<u64>;
    /// Restore only if nobody wrote since `expected_change`.
    fn clip_restore(&self, snapshot: &ClipSnapshot, expected_change: u64) -> bool;
    fn clip_change(&self) -> u64;

    // ---- lifecycle
    /// Launch without activation. `spec` is a bundle id / app path (macOS) or exe path (Windows).
    fn launch(&self, spec: &str) -> Result<i32>;
    fn terminate(&self, pid: i32) -> Result<()>;
    /// The app id `spec` will run as, decided WITHOUT running anything, so the
    /// allowlist and admission precede the first effect. Errors (fail closed) when
    /// the spec cannot be resolved; the default treats the spec as the id.
    fn resolve_launch(&self, spec: &str) -> Result<String> {
        Ok(spec.to_string())
    }
    /// Hard stop for a process this platform launched and owns (job kill on Windows).
    /// Unsupported where the platform has no owned-process handle.
    fn kill_owned(&self, _pid: i32) -> Result<()> {
        Err(Error::Unsupported("no owned-process kill on this platform"))
    }
}

/// True for a path Windows reads as a network or device path: it starts with two slashes, in any mix
/// (`\\server\share`, `//server/share`, `\/server`, `\\?\UNC\..`, `\\.\..`). Merely looking at such a file
/// contacts that server and can send it the user's login, so the text decides before the disk is asked.
pub(crate) fn network_or_device_path(spec: &str) -> bool {
    let slash = |c: char| c == '/' || c == '\\';
    spec.chars().take_while(|c| slash(*c)).count() > 1
}

#[cfg(test)]
mod tests {
    use super::network_or_device_path;

    #[test]
    fn a_network_or_device_path_is_known_in_every_slash_form() {
        for path in [
            r"\\server\share\notepad.exe",
            "//server/share/notepad.exe",
            r"\/server\share\notepad.exe",
            r"/\server\share\notepad.exe",
            r"\\?\UNC\server\share\notepad.exe",
            r"\/?\UNC\server\share\notepad.exe",
            r"\\.\C:\Windows\notepad.exe",
        ] {
            assert!(network_or_device_path(path), "{path}");
        }
        for path in [
            r"C:\Windows\notepad.exe",
            "C:/Windows/notepad.exe",
            "notepad.exe",
            "com.apple.TextEdit",
            "/Applications/TextEdit.app",
        ] {
            assert!(!network_or_device_path(path), "{path}");
        }
    }
}

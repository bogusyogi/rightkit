//! Windows of one known application bundle. A window's title and owner name can be copied, so each
//! answer also needs the bundle identifier and the path the process really runs from.

use std::path::{Path, PathBuf};

use crate::engine::Automation;
use crate::model::AppInfo;
use crate::policy::Policy;

use super::MacPlatform;

pub struct BundleWindows {
    app_id: String,
    bundle: PathBuf,
    reader: Automation<MacPlatform>,
}

impl BundleWindows {
    /// `None` when there is no such bundle.
    pub fn new(app_id: &str, bundle: &Path) -> Option<Self> {
        Some(Self {
            app_id: app_id.to_owned(),
            bundle: bundle.canonicalize().ok()?,
            reader: crate::native(Policy::new(vec![app_id.to_owned()])),
        })
    }

    fn app(&self, pid: i32) -> Option<AppInfo> {
        let app = self.reader.platform().bundle_app(pid)?;
        let ours = app.app_id == self.app_id
            && Path::new(app.path.as_deref()?).canonicalize().ok()? == self.bundle;
        ours.then_some(app)
    }

    /// The process and number of the bundle's window on screen that is titled `title`.
    pub fn titled(&self, title: &str) -> Option<(u32, isize)> {
        self.reader
            .windows(false)
            .into_iter()
            .filter(|w| w.on_screen && w.title == title)
            .find_map(|w| {
                self.app(w.pid)?;
                Some((
                    u32::try_from(w.pid).ok()?,
                    isize::try_from(w.window_id).ok()?,
                ))
            })
    }

    /// Window `number`, only when it alone has that number and belongs to process `pid`, which runs
    /// `program`, the bundle's own file `inside`.
    pub fn numbered(&self, program: &Path, inside: &str, pid: u32, number: u32) -> Option<isize> {
        if self.bundle.join(inside).canonicalize().ok()? != program.canonicalize().ok()? {
            return None;
        }
        let pid = i32::try_from(pid).ok()?;
        let app = self.app(pid)?;
        if app.pid != pid || app.started.unwrap_or_default() == 0 {
            return None;
        }
        let mut found = self
            .reader
            .windows(false)
            .into_iter()
            .filter(|w| w.window_id == u64::from(number));
        if found.next()?.pid != pid || found.next().is_some() {
            return None;
        }
        isize::try_from(number).ok()
    }
}

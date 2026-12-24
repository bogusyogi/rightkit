//! A posted insertion that the read-back does not see may still land later. It is reported as
//! sent and nothing follows it. The platform here is a target that applies input too late.
use rightkit_automation::model::*;
use rightkit_automation::platform::{ClipSnapshot, InputEvent, Platform};
use rightkit_automation::policy::Policy;
use rightkit_automation::proof::FieldText;
use rightkit_automation::{Automation, DeliveryOptions, DeliveryOutcome, Error, Result, Tier};
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct SlowTarget {
    refuses_targeted: bool,
    private_clipboard: bool,
    effects: Arc<Mutex<Vec<&'static str>>>,
}

impl SlowTarget {
    fn did(&self, what: &'static str) {
        self.effects.lock().unwrap().push(what);
    }
}

impl Platform for SlowTarget {
    type El = ();

    fn kind(&self) -> PlatformKind {
        PlatformKind::MacOs
    }
    fn status(&self) -> Status {
        Status {
            platform: PlatformKind::MacOs,
            accessibility: true,
            screen_capture: true,
            notes: vec![],
        }
    }
    fn apps(&self) -> Vec<AppInfo> {
        vec![AppInfo {
            pid: 7,
            app_id: "editor".into(),
            name: "editor".into(),
            path: None,
            started: Some(1),
        }]
    }
    fn windows(&self, _: bool) -> Vec<WindowInfo> {
        vec![]
    }
    fn frontmost(&self) -> Option<FrontApp> {
        Some(FrontApp {
            pid: 7,
            window_id: None,
        })
    }
    fn root(&self, _: &Target) -> Result<()> {
        Ok(())
    }
    fn read(&self, _: &()) -> Option<RawNode> {
        Some(RawNode::default())
    }
    fn children(&self, _: &()) -> Vec<()> {
        vec![]
    }
    fn focused(&self, _: i32) -> Result<Option<()>> {
        Ok(Some(()))
    }
    fn same(&self, _: &(), _: &()) -> bool {
        true
    }
    fn window_of(&self, _: &()) -> Option<u64> {
        None
    }
    fn capture(&self, _: u64, _: &Path) -> Result<()> {
        Err(Error::Unsupported("capture"))
    }
    fn semantic(&self, _: &(), _: &Action) -> Result<String> {
        Err(Error::Unsupported("semantic"))
    }
    fn menu_press(&self, _: i32, _: &[String]) -> Result<()> {
        Err(Error::Unsupported("menu"))
    }
    fn field_text(&self, _: &()) -> Option<FieldText> {
        Some(FieldText {
            text: "before".into(),
            source: None,
            selection: None,
        })
    }
    fn native_write_capable(&self, _: &()) -> bool {
        false
    }
    fn native_write(&self, _: &(), _: &str) -> Result<()> {
        Err(Error::Unsupported("native write"))
    }
    fn post(&self, _: i32, _: Option<u64>, _: &InputEvent) -> Result<()> {
        if self.refuses_targeted {
            return Err(Error::Unsupported("targeted"));
        }
        self.did("post");
        Ok(())
    }
    fn activate(&self, _: i32) -> bool {
        true
    }
    fn activate_window(&self, _: i32, _: u64) -> bool {
        true
    }
    fn foreground(&self, _: i32, _: &InputEvent) -> Result<()> {
        self.did("foreground");
        Ok(())
    }
    fn clip_snapshot(&self) -> Option<ClipSnapshot> {
        Some(ClipSnapshot {
            text: Some("old".into()),
            lossless: true,
            change: 1,
            formats: 1,
        })
    }
    fn clip_marked_private(&self) -> bool {
        self.private_clipboard
    }
    fn clip_write(&self, _: &str) -> Option<u64> {
        self.did("clip_write");
        Some(2)
    }
    fn clip_restore(&self, _: &ClipSnapshot, _: u64) -> bool {
        self.did("clip_restore");
        true
    }
    fn clip_change(&self) -> u64 {
        2
    }
    fn launch(&self, _: &str) -> Result<i32> {
        Err(Error::Unsupported("launch"))
    }
    fn terminate(&self, _: i32) -> Result<()> {
        Err(Error::Unsupported("terminate"))
    }
}

fn deliver(refuses_targeted: bool, private: bool) -> (DeliveryOutcome, Vec<&'static str>) {
    let effects: Arc<Mutex<Vec<&'static str>>> = Arc::default();
    let target = SlowTarget {
        refuses_targeted,
        private_clipboard: private,
        effects: effects.clone(),
    };
    let automation = Automation::new(target, Policy::new(["editor"]));
    let pin = automation.capture_pin(Some(7)).unwrap();
    let options = DeliveryOptions {
        max_tier: Tier::Foreground,
        fallback_copy: true,
        readback_ms: 10,
        ..DeliveryOptions::default()
    };
    let record = automation.deliver_text(&pin, "after", &options);
    // Only a paste replaces the clipboard; what was there can be given back unless marked private.
    assert_eq!(
        record.held_clipboard.is_some(),
        refuses_targeted && !private
    );
    if let Some(held) = record.held_clipboard {
        assert!(held.restore(automation.platform()));
    }
    let effects = effects.lock().unwrap().clone();
    (record.outcome, effects)
}

#[test]
fn a_post_the_read_back_does_not_see_is_sent_unconfirmed_and_nothing_follows_it() {
    let sent = |tier| DeliveryOutcome::SentUnconfirmed {
        tier,
        reason: "nothing_landed".into(),
    };
    assert_eq!(deliver(false, false), (sent(Tier::Targeted), vec!["post"]));
    // The paste leaves the staged text, so a late paste cannot put in the old clipboard. The
    // last effect is the test's own call of `restore`.
    assert_eq!(
        deliver(true, false),
        (
            sent(Tier::Foreground),
            vec!["clip_write", "foreground", "clip_restore"]
        )
    );
    assert_eq!(
        deliver(true, true),
        (sent(Tier::Foreground), vec!["clip_write", "foreground"])
    );
}

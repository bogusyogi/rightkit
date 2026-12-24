//! `projects.list {roots}`: one card per project directly in, or directly under, each root. A
//! rebuildable SQLite index under the app root spares reopening an unchanged project; the project
//! files stay authoritative.

use std::cell::{Cell, OnceCell};
use std::path::{Path, PathBuf};

use rightkit_db::rusqlite::config::DbConfig;
use rightkit_db::rusqlite::{params, Connection, Error, ErrorCode};
use rightkit_db::{
    DbOptions, IntegrityCheck, MigrateOptions, Migration, RecoveryPolicy, StoreLock,
};
use rightkit_engine_host::env::Env;
use rightkit_timeline::{Fps, TimelineStore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::engine::{bad, read_json};
use crate::project::{PROJECT_FILE, TIMELINE_FILE};
use crate::{Access, Project, ProjectError, ProjectMeta};

pub fn m_projects_list(params: &Value, env: &Env, dry_run: bool) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        roots: Option<Vec<PathBuf>>,
    }
    let p: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let index = OnceCell::new();
    let mut out = Vec::new();
    for root in p.roots.unwrap_or_default() {
        let mut dirs = vec![root.clone()];
        if let Ok(rd) = std::fs::read_dir(&root) {
            dirs.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
        }
        for d in dirs {
            if d.join(PROJECT_FILE).is_file() {
                let index = if dry_run {
                    None
                } else {
                    index.get_or_init(|| ProjectCardIndex::open(env)).as_ref()
                };
                out.push(project_card(&d, index));
            }
        }
    }
    if let Some(Some(index)) = index.into_inner() {
        index.recover_if_damaged();
    }
    Ok(json!({"projects": out}))
}

struct ProjectCardIndex {
    conn: Connection,
    options: DbOptions,
    damaged: Cell<bool>,
    // Close the connection before releasing the lock. Recovery can rename the store.
    _lock: StoreLock,
}

const PROJECT_CARD_MIGRATIONS: &[Migration] = &[Migration::sql(
    1,
    "project_cards",
    "CREATE TABLE project_cards (
        generation INTEGER PRIMARY KEY,
        platform TEXT NOT NULL,
        directory BLOB NOT NULL,
        project_digest TEXT NOT NULL,
        timeline_digest TEXT NOT NULL,
        basis TEXT NOT NULL,
        UNIQUE (platform, directory)
    );
    CREATE TRIGGER project_cards_trim AFTER INSERT ON project_cards BEGIN
        DELETE FROM project_cards WHERE generation <= NEW.generation - 4096;
    END;",
)];

impl ProjectCardIndex {
    fn open(env: &Env) -> Option<Self> {
        env.app_root.data_dir("projects-index").ok()?;
        let path = env.app_root.path("projects-index/projects.sqlite3").ok()?;
        let lock = StoreLock::exclusive(&path, &rightkit_fs::LockOptions::default()).ok()?;
        let mut options = DbOptions::new(path).without_optimize_on_open();
        options.busy_timeout = std::time::Duration::ZERO;
        options.secure_delete = Some(true);
        let conn = Self::open_store(&options)?;
        Some(Self {
            conn,
            options,
            damaged: Cell::new(false),
            _lock: lock,
        })
    }

    fn open_store(options: &DbOptions) -> Option<Connection> {
        let migrations = MigrateOptions {
            backup: false,
            ..MigrateOptions::default()
        };
        let recovery = RecoveryPolicy {
            quarantine_corrupt: true,
            ..RecoveryPolicy::default()
        };
        options
            .open_writer_migrated_or_degrade(PROJECT_CARD_MIGRATIONS, &migrations, recovery)
            .ok()
            .map(|open| open.conn)
    }

    fn note_storage_error(&self, error: &Error) {
        if matches!(
            error.sqlite_error_code(),
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
        ) {
            self.damaged.set(true);
        }
    }

    fn recover_if_damaged(self) {
        if self.damaged.get() {
            let Self {
                conn,
                mut options,
                _lock,
                ..
            } = self;
            let _ = conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true);
            drop(conn);
            // Corruption can first show up when SQLite reads a table or index page.
            // Check those pages only after a damage signal, with the recovery lock held.
            options.integrity = IntegrityCheck::Full;
            drop(Self::open_store(&options));
        }
    }

    fn load(&self, dir: &Path, revision: &ProjectCardRevision) -> Option<ProjectCardBasis> {
        if self.damaged.get() {
            return None;
        }
        let basis: String = self
            .conn
            .query_row(
                "SELECT basis FROM project_cards
                 WHERE platform = ?1 AND directory = ?2
                   AND project_digest = ?3 AND timeline_digest = ?4",
                params![
                    std::env::consts::OS,
                    dir.as_os_str().as_encoded_bytes(),
                    revision.project,
                    revision.timeline,
                ],
                |row| row.get(0),
            )
            .inspect_err(|error| self.note_storage_error(error))
            .ok()?;
        serde_json::from_str(&basis).ok()
    }

    fn store(&self, dir: &Path, revision: &ProjectCardRevision, basis: &ProjectCardBasis) {
        if self.damaged.get() {
            return;
        }
        if let Ok(basis) = serde_json::to_string(basis) {
            // A fill gets a fresh generation. The trigger bounds retained paths even
            // when roots change, and cache hits stay read-only.
            let _ = self
                .conn
                .execute(
                    "INSERT OR REPLACE INTO project_cards
                        (platform, directory, project_digest, timeline_digest, basis)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        std::env::consts::OS,
                        dir.as_os_str().as_encoded_bytes(),
                        revision.project,
                        revision.timeline,
                        basis,
                    ],
                )
                .inspect_err(|error| self.note_storage_error(error));
        }
    }
}

#[derive(PartialEq, Eq)]
struct ProjectCardRevision {
    project: String,
    timeline: String,
}

impl ProjectCardRevision {
    fn read(dir: &Path) -> Option<Self> {
        fn digest(path: &Path) -> Option<String> {
            if !path.is_file() {
                return None;
            }
            rightkit_fs::digest::blake3_file(path).ok()
        }
        Some(Self {
            project: digest(&dir.join(PROJECT_FILE))?,
            timeline: digest(&dir.join(TIMELINE_FILE))?,
        })
    }

    fn matches_opened(&self, project: &Project) -> bool {
        fn snapshot(dir: &Path, name: &str, expected: &str) -> Option<Vec<u8>> {
            let path = dir.join(name);
            if !path.is_file() {
                return None;
            }
            let bytes = std::fs::read(path).ok()?;
            (rightkit_fs::digest::blake3_bytes(&bytes) == expected).then_some(bytes)
        }

        // Compare the opened data as well as the digests. A concurrent writer can
        // replace a file and restore the original bytes while Project::open reads it.
        let meta_matches =
            snapshot(&project.dir, PROJECT_FILE, &self.project).is_some_and(|meta| {
                serde_json::from_slice::<ProjectMeta>(&meta).is_ok_and(|meta| meta == project.meta)
            });
        meta_matches
            && snapshot(&project.dir, TIMELINE_FILE, &self.timeline).is_some_and(|timeline| {
                timeline == project.store.to_canonical_json()
                    || TimelineStore::from_canonical_json(&timeline)
                        .is_ok_and(|store| store.timeline() == project.timeline())
            })
    }
}

#[derive(Serialize, Deserialize)]
struct ProjectCardBasis {
    id: String,
    name: String,
    created: String,
    fps: Fps,
    source_paths: Vec<PathBuf>,
    duration_ms: i64,
    has_frames: bool,
    video_aspect: Option<String>,
    video_source: Option<String>,
}

impl ProjectCardBasis {
    fn from_project(project: Project) -> Self {
        let timeline = project.timeline();
        let frames = timeline.total_frames();
        let timeline_ms = timeline.fps.frame_to_ticks(frames).to_units(1000);
        let sources_ms = timeline
            .sources
            .iter()
            .map(|s| s.duration.to_units(1000))
            .sum();
        let video = timeline
            .sources
            .iter()
            .find_map(|s| s.video.as_ref().map(|v| (s, v)));
        let video_aspect = video.map(|(_, v)| aspect_label(v.width, v.height));
        let video_source = video.map(|(s, _)| s.id.as_str().to_owned());
        let source_paths = project
            .meta
            .sources
            .iter()
            .map(|record| project.source_path(record))
            .collect();
        Self {
            id: project.meta.id,
            name: project.meta.name,
            created: project.meta.created,
            fps: project.meta.fps,
            source_paths,
            duration_ms: if timeline_ms > 0 {
                timeline_ms
            } else {
                sources_ms
            },
            has_frames: frames > 0,
            video_aspect,
            video_source,
        }
    }

    /// One row of `projects.list` with current filesystem state.
    fn into_card(self, dir: &Path, supplied_dir: &Path) -> Value {
        let edited = std::fs::metadata(supplied_dir.join(PROJECT_FILE))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(Value::Null, |s| json!(s.as_secs()));
        let missing = self
            .source_paths
            .iter()
            .filter(|path| !path.is_file())
            .count();
        let latest_render = latest_render(dir);
        let render_aspect = latest_render.as_ref().and_then(|(name, _)| {
            let mut record = dir.join("renders").join(name).into_os_string();
            record.push(".render.json");
            let value = read_json::<Value>(&PathBuf::from(record)).ok()?;
            render_preset_aspect(value["preset"].as_str()?)
        });
        let status = if missing > 0 {
            "missing_media"
        } else if latest_render.is_some() {
            "finished"
        } else if self.has_frames {
            "needs_review"
        } else {
            "media_only"
        };
        let thumb = match latest_render {
            Some((name, _)) => json!({"render": name}),
            None => self
                .video_source
                .map_or(Value::Null, |source| json!({"source": source})),
        };
        json!({
            "dir": dir.display().to_string(),
            "id": self.id,
            "name": self.name,
            "created": self.created,
            "edited": edited,
            "fps": self.fps,
            "sources": self.source_paths.len(),
            "missing_sources": missing,
            "duration_ms": self.duration_ms,
            "aspect": render_aspect.or(self.video_aspect),
            "status": status,
            "thumb": thumb,
        })
    }
}

fn project_card(dir: &Path, index: Option<&ProjectCardIndex>) -> Value {
    let indexed = index
        .filter(|index| !index.damaged.get())
        .and_then(|index| {
            let absolute = std::path::absolute(dir).ok()?;
            let revision = ProjectCardRevision::read(&absolute)?;
            Some((index, absolute, revision))
        });
    let cached = indexed.as_ref().and_then(|(index, absolute, revision)| {
        index
            .load(absolute, revision)
            .filter(|_| ProjectCardRevision::read(absolute).as_ref() == Some(revision))
            .map(|basis| basis.into_card(absolute, dir))
    });
    if let Some(card) = cached {
        return card;
    }

    let project = match Project::open(dir, Access::Read) {
        Ok(project) => project,
        Err(error) => {
            return json!({
                "dir": dir.display().to_string(),
                "error": error.to_string(),
                "status": "missing_media",
            });
        }
    };
    let verified = indexed.filter(|(index, indexed_dir, revision)| {
        !index.damaged.get() && indexed_dir == &project.dir && revision.matches_opened(&project)
    });
    let absolute = project.dir.clone();
    let basis = ProjectCardBasis::from_project(project);
    if let Some((index, _, revision)) = verified {
        index.store(&absolute, &revision, &basis);
    }
    basis.into_card(&absolute, dir)
}

/// Newest mp4 under `renders/` as (file name, mtime secs).
fn latest_render(dir: &Path) -> Option<(String, u64)> {
    let mut best: Option<(String, u64)> = None;
    for entry in std::fs::read_dir(dir.join("renders")).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".mp4") {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |s| s.as_secs());
        if best.as_ref().is_none_or(|(_, t)| mtime >= *t) {
            best = Some((name, mtime));
        }
    }
    best
}

fn render_preset_aspect(preset: &str) -> Option<String> {
    Some(
        match preset {
            "youtube" => "16:9",
            "reels" | "shorts" | "tiktok" => "9:16",
            "square" => "1:1",
            _ => return None,
        }
        .to_string(),
    )
}

fn aspect_label(w: u32, h: u32) -> String {
    if w == 0 || h == 0 {
        return "16:9".to_string();
    }
    let g = gcd(w, h);
    let (aw, ah) = (w / g, h / g);
    format!("{aw}:{ah}")
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a.max(1)
    } else {
        gcd(b, a % b)
    }
}

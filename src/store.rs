//! Reads threads and projects from T3's state database and lists T3's worktree
//! folders.

use anyhow::{Context, Result};
use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};

/// A T3 thread that references a worktree.
#[derive(Debug, Clone)]
pub struct ThreadRow {
    pub thread_id: String,
    pub title: String,
    pub project_id: String,
    pub project_title: String,
    pub project_root: PathBuf,
    pub worktree_path: PathBuf,
    pub settled_at: Option<String>,
    pub activity_at: Timestamp,
}

/// Activity follows T3's own cleanup clock: thread creation, the latest user
/// message and run request, start and completion times. Renames, settling and
/// PR refreshes do not count. Timestamps are ISO-8601 UTC strings, so string
/// `max` orders them correctly.
const THREADS_QUERY: &str = "
WITH runs AS (
  SELECT thread_id,
         max(max(requested_at,
                 coalesce(json_extract(payload_json, '$.startedAt'), ''),
                 coalesce(completed_at, ''))) AS run_at
  FROM orchestration_v2_projection_runs
  GROUP BY thread_id
),
user_messages AS (
  SELECT thread_id, max(updated_at) AS message_at
  FROM orchestration_v2_projection_messages
  WHERE role = 'user'
  GROUP BY thread_id
)
SELECT t.thread_id,
       t.title,
       t.project_id,
       p.title,
       p.workspace_root,
       json_extract(t.payload_json, '$.worktreePath'),
       json_extract(t.payload_json, '$.settledAt'),
       max(t.created_at, coalesce(m.message_at, ''), coalesce(r.run_at, ''))
FROM orchestration_v2_projection_threads t
JOIN projection_projects p ON p.project_id = t.project_id
LEFT JOIN runs r ON r.thread_id = t.thread_id
LEFT JOIN user_messages m ON m.thread_id = t.thread_id
WHERE json_extract(t.payload_json, '$.worktreePath') IS NOT NULL
";

fn open(base_dir: &Path) -> Result<Connection> {
    let db = base_dir.join("userdata").join("statev2.sqlite");
    Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("cannot open T3 state database {}", db.display()))
}

/// Returns every thread with a worktree path, including deleted and archived ones.
pub fn read_threads(base_dir: &Path) -> Result<Vec<ThreadRow>> {
    let connection = open(base_dir)?;
    let mut statement = connection
        .prepare(THREADS_QUERY)
        .context("T3 state database has an unexpected schema")?;
    let rows = statement.query_map([], |row| {
        Ok((
            ThreadRow {
                thread_id: row.get(0)?,
                title: row.get(1)?,
                project_id: row.get(2)?,
                project_title: row.get(3)?,
                project_root: PathBuf::from(row.get::<_, String>(4)?),
                worktree_path: PathBuf::from(row.get::<_, String>(5)?),
                settled_at: row.get(6)?,
                activity_at: Timestamp::MIN,
            },
            row.get::<_, String>(7)?,
        ))
    })?;
    rows.map(|row| {
        let (mut thread, activity_at) = row?;
        thread.activity_at = activity_at.parse().with_context(|| {
            format!(
                "thread {} has an invalid timestamp {activity_at:?}",
                thread.thread_id
            )
        })?;
        Ok(thread)
    })
    .collect()
}

/// A T3 project, whose repository may hold worktrees that no thread uses.
#[derive(Debug, Clone)]
pub struct ProjectRow {
    pub id: String,
    pub title: String,
    pub root: PathBuf,
}

/// Returns every project, including deleted and archived ones.
pub fn read_projects(base_dir: &Path) -> Result<Vec<ProjectRow>> {
    let connection = open(base_dir)?;
    let mut statement = connection
        .prepare("SELECT project_id, title, workspace_root FROM projection_projects")
        .context("T3 state database has an unexpected schema")?;
    let rows = statement.query_map([], |row| {
        Ok(ProjectRow {
            id: row.get(0)?,
            title: row.get(1)?,
            root: PathBuf::from(row.get::<_, String>(2)?),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// A folder where T3 created a worktree, `<base>/worktrees/<project>/<name>`.
#[derive(Debug)]
pub struct WorktreeFolder {
    pub path: PathBuf,
    /// The `<base>/worktrees/<project>` folder that holds the project's worktrees.
    pub project_dir: PathBuf,
    /// The project folder's name.
    pub project: String,
}

/// Every folder under `<base>/worktrees/<project>/`.
pub fn worktree_folders(base_dir: &Path) -> Vec<WorktreeFolder> {
    let subdirs = |dir: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            // Symlinks are skipped, so deleting an orphan never follows one.
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path())
            .collect()
    };
    subdirs(&base_dir.join("worktrees"))
        .into_iter()
        .flat_map(|project_dir| {
            let project = project_dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            subdirs(&project_dir)
                .into_iter()
                .map(move |path| WorktreeFolder {
                    path,
                    project_dir: project_dir.clone(),
                    project: project.clone(),
                })
        })
        .collect()
}

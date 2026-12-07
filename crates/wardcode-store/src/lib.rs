//! WardCode SQLite storage: projects, chat, findings, credentials, settings (D-022).
//!
//! Credentials are stored the way OpenCode does it (D-008): in the local SQLite
//! database; on Unix the file is readable by the owner only.

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::Row;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

/// Errors returned by the store.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("cannot determine the user data directory")]
    NoDataDir,
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// A credential as shown to the user: the secret is always masked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialInfo {
    pub provider: String,
    pub label: String,
    pub masked: String,
    pub active: bool,
}

/// One external MCP server as it is stored (item 9).
///
/// Deliberately plain: the store knows nothing about roles or the protocol, so role
/// ids travel as strings and are turned into roles by the caller.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct McpServerRow {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    /// Environment variable the secret is passed in, if the server needs one.
    pub secret_env: Option<String>,
    /// Granted role ids, e.g. `["boss", "worker"]`. Empty means nobody.
    pub roles: Vec<String>,
    /// Whether granted roles may call tools that change something outside.
    pub write_ok: bool,
    pub enabled: bool,
}

fn row_to_mcp_server(row: &sqlx::sqlite::SqliteRow) -> McpServerRow {
    let args: String = row.get("args");
    let roles: String = row.get("roles");
    McpServerRow {
        name: row.get("name"),
        command: row.get("command"),
        args: serde_json::from_str(&args).unwrap_or_default(),
        secret_env: row.get("secret_env"),
        roles: roles.split(',').filter(|s| !s.is_empty()).map(str::to_string).collect(),
        write_ok: row.get::<i64, _>("write_ok") != 0,
        enabled: row.get::<i64, _>("enabled") != 0,
    }
}

/// One recorded call to an external MCP tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpCall {
    pub id: i64,
    pub server: String,
    pub tool: String,
    /// Role id: `boss`, `worker` or `security`.
    pub role: String,
    pub arguments: String,
    pub ok: bool,
    pub result: String,
    pub created_at: i64,
}

/// One call about to be recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewMcpCall<'a> {
    pub server: &'a str,
    pub tool: &'a str,
    /// Role id: `boss`, `worker` or `security`.
    pub role: &'a str,
    pub arguments: &'a str,
    pub ok: bool,
    pub result: &'a str,
}

/// How much of a call's arguments or result the trail keeps.
const LOG_CHARS: usize = 400;

/// Cut a long value for the trail, saying how much was dropped rather than
/// pretending the short version is all there was.
fn trim_for_log(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= LOG_CHARS {
        return text.to_string();
    }
    let kept: String = chars[..LOG_CHARS].iter().collect();
    format!("{kept}… (+{} characters)", chars.len() - LOG_CHARS)
}

/// One chat message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMessage {
    pub id: i64,
    pub author: String,
    pub kind: String,
    pub content: String,
}

/// Default database location (DL-03): `WARDCODE_DB` or `<data dir>/wardcode/wardcode.db`.
pub fn default_db_path() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("WARDCODE_DB") {
        return Ok(PathBuf::from(p));
    }
    let base = dirs::data_dir().ok_or(StoreError::NoDataDir)?;
    Ok(db_path_in(&base))
}

/// `<base>/wardcode/wardcode.db`. The product was called CodeCrew before (D-049): when
/// only the old `<base>/codecrew/codecrew.db` exists, it is copied here once, so saved
/// keys and sessions are kept. The old file stays where it was.
pub fn db_path_in(base: &std::path::Path) -> PathBuf {
    let new = base.join("wardcode").join("wardcode.db");
    let old = base.join("codecrew").join("codecrew.db");
    if !new.exists() && old.exists() && std::fs::create_dir_all(base.join("wardcode")).is_ok() {
        for suffix in ["", "-wal", "-shm"] {
            let from = old.with_file_name(format!("codecrew.db{suffix}"));
            if from.exists() {
                let _ = std::fs::copy(&from, new.with_file_name(format!("wardcode.db{suffix}")));
            }
        }
    }
    new
}

/// Mask a secret for display: first 6 and last 4 characters only.
pub fn mask_key(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.len() < 12 {
        return "****".to_string();
    }
    let head: String = chars[..6].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Handle to the WardCode database.
#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    /// Open (and create if needed) the database file, applying migrations.
    pub async fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let options = SqliteConnectOptions::from_str("sqlite:")?
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await?;
        restrict_to_owner(path)?;
        Self::init(pool).await
    }

    /// In-memory database (tests, previews).
    pub async fn open_in_memory() -> Result<Self> {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
        // One connection: each in-memory connection would otherwise be a separate database.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        Self::init(pool).await
    }

    async fn init(pool: SqlitePool) -> Result<Self> {
        sqlx::migrate!("./migrations").run(&pool).await?;
        Ok(Self { pool })
    }

    /// Close all connections.
    pub async fn close(&self) {
        self.pool.close().await;
    }

    // ---------- credentials ----------

    /// Save (or replace) a credential and make it the active one for its provider.
    pub async fn save_credential(&self, provider: &str, label: &str, secret: &str) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("UPDATE credentials SET active = 0 WHERE provider = ?")
            .bind(provider)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO credentials (provider, label, secret, active, created_at)
             VALUES (?, ?, ?, 1, ?)
             ON CONFLICT (provider, label)
             DO UPDATE SET secret = excluded.secret, active = 1, created_at = excluded.created_at",
        )
        .bind(provider)
        .bind(label)
        .bind(secret)
        .bind(now())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// The active secret for a provider, if any.
    pub async fn active_secret(&self, provider: &str) -> Result<Option<String>> {
        let row = sqlx::query("SELECT secret FROM credentials WHERE provider = ? AND active = 1")
            .bind(provider)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| r.get::<String, _>("secret")))
    }

    /// All credentials, masked.
    pub async fn list_credentials(&self) -> Result<Vec<CredentialInfo>> {
        let rows = sqlx::query(
            "SELECT provider, label, secret, active FROM credentials ORDER BY provider, id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| CredentialInfo {
                provider: r.get("provider"),
                label: r.get("label"),
                masked: mask_key(&r.get::<String, _>("secret")),
                active: r.get::<i64, _>("active") == 1,
            })
            .collect())
    }

    /// Delete a credential. Returns false when it did not exist. If the active
    /// credential is removed, the newest remaining one becomes active.
    pub async fn delete_credential(&self, provider: &str, label: &str) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let deleted = sqlx::query("DELETE FROM credentials WHERE provider = ? AND label = ?")
            .bind(provider)
            .bind(label)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            > 0;
        let has_active: Option<i64> =
            sqlx::query_scalar("SELECT id FROM credentials WHERE provider = ? AND active = 1")
                .bind(provider)
                .fetch_optional(&mut *tx)
                .await?;
        if has_active.is_none() {
            sqlx::query(
                "UPDATE credentials SET active = 1 WHERE id =
                 (SELECT id FROM credentials WHERE provider = ?
                  ORDER BY created_at DESC, id DESC LIMIT 1)",
            )
            .bind(provider)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(deleted)
    }

    // ---------- settings ----------

    pub async fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?)
    }

    pub async fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?, ?)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // ---------- external MCP servers ----------

    /// Add a server, or replace one of the same name, keeping its grants if the
    /// caller passed them. The secret belongs in [`Store::save_credential`] under
    /// provider `mcp:<name>`, never in this table.
    pub async fn save_mcp_server(&self, server: &McpServerRow) -> Result<()> {
        let args = serde_json::to_string(&server.args).unwrap_or_else(|_| "[]".into());
        sqlx::query(
            "INSERT INTO mcp_servers (name, command, args, secret_env, roles, write_ok, enabled, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT (name) DO UPDATE SET
                command    = excluded.command,
                args       = excluded.args,
                secret_env = excluded.secret_env,
                roles      = excluded.roles,
                write_ok   = excluded.write_ok,
                enabled    = excluded.enabled",
        )
        .bind(&server.name)
        .bind(&server.command)
        .bind(args)
        .bind(&server.secret_env)
        .bind(server.roles.join(","))
        .bind(server.write_ok as i64)
        .bind(server.enabled as i64)
        .bind(now())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Every configured server, enabled or not, oldest first.
    pub async fn mcp_servers(&self) -> Result<Vec<McpServerRow>> {
        let rows = sqlx::query(
            "SELECT name, command, args, secret_env, roles, write_ok, enabled
             FROM mcp_servers ORDER BY created_at, name",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(row_to_mcp_server).collect())
    }

    pub async fn mcp_server(&self, name: &str) -> Result<Option<McpServerRow>> {
        let row = sqlx::query(
            "SELECT name, command, args, secret_env, roles, write_ok, enabled
             FROM mcp_servers WHERE name = ?",
        )
        .bind(name)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.as_ref().map(row_to_mcp_server))
    }

    /// Replace the granted roles. An empty list takes the server away from everyone.
    pub async fn set_mcp_roles(&self, name: &str, roles: &[String]) -> Result<bool> {
        let done = sqlx::query("UPDATE mcp_servers SET roles = ? WHERE name = ?")
            .bind(roles.join(","))
            .bind(name)
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Allow or forbid tools that change something outside.
    pub async fn set_mcp_write_ok(&self, name: &str, write_ok: bool) -> Result<bool> {
        let done = sqlx::query("UPDATE mcp_servers SET write_ok = ? WHERE name = ?")
            .bind(write_ok as i64)
            .bind(name)
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected() > 0)
    }

    pub async fn set_mcp_enabled(&self, name: &str, enabled: bool) -> Result<bool> {
        let done = sqlx::query("UPDATE mcp_servers SET enabled = ? WHERE name = ?")
            .bind(enabled as i64)
            .bind(name)
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Forget a server. Its secret, if any, is a separate credential and is not
    /// touched here: the caller deletes that too.
    pub async fn delete_mcp_server(&self, name: &str) -> Result<bool> {
        let done = sqlx::query("DELETE FROM mcp_servers WHERE name = ?")
            .bind(name)
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Record one call to an external tool: the owner's audit trail.
    ///
    /// Long arguments and results are cut, because this is a trail and not a copy of
    /// the traffic. Not the `notes` table on purpose: notes are project memory and
    /// go to every agent.
    pub async fn log_mcp_call(&self, project: &str, call: &NewMcpCall<'_>) -> Result<i64> {
        let id = sqlx::query_scalar(
            "INSERT INTO mcp_calls (project, server, tool, role, arguments, ok, result, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(project)
        .bind(call.server)
        .bind(call.tool)
        .bind(call.role)
        .bind(trim_for_log(call.arguments))
        .bind(call.ok as i64)
        .bind(trim_for_log(call.result))
        .bind(now())
        .fetch_one(&self.pool)
        .await?;
        Ok(id)
    }

    /// The calls of a project, oldest first.
    pub async fn mcp_calls(&self, project: &str) -> Result<Vec<McpCall>> {
        let rows = sqlx::query(
            "SELECT id, server, tool, role, arguments, ok, result, created_at
             FROM mcp_calls WHERE project = ? ORDER BY id",
        )
        .bind(project)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|row| McpCall {
                id: row.get("id"),
                server: row.get("server"),
                tool: row.get("tool"),
                role: row.get("role"),
                arguments: row.get("arguments"),
                ok: row.get::<i64, _>("ok") != 0,
                result: row.get("result"),
                created_at: row.get("created_at"),
            })
            .collect())
    }

    // ---------- projects and chat ----------

    /// Create a project record and return its id.
    pub async fn create_project(&self, name: &str, path: &str, mode: &str) -> Result<String> {
        let base = format!("p{}", now());
        let mut id = base.clone();
        let mut n = 1;
        loop {
            let exists: Option<String> = sqlx::query_scalar("SELECT id FROM projects WHERE id = ?")
                .bind(&id)
                .fetch_optional(&self.pool)
                .await?;
            if exists.is_none() {
                break;
            }
            n += 1;
            id = format!("{base}-{n}");
        }
        sqlx::query(
            "INSERT INTO projects (id, name, path, mode, created_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(name)
        .bind(path)
        .bind(mode)
        .bind(now())
        .execute(&self.pool)
        .await?;
        Ok(id)
    }

    pub async fn add_message(
        &self,
        project: &str,
        author: &str,
        kind: &str,
        content: &str,
    ) -> Result<i64> {
        let res = sqlx::query(
            "INSERT INTO messages (project_id, author, kind, content, created_at)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(project)
        .bind(author)
        .bind(kind)
        .bind(content)
        .bind(now())
        .execute(&self.pool)
        .await?;
        Ok(res.last_insert_rowid())
    }

    pub async fn messages(&self, project: &str) -> Result<Vec<StoredMessage>> {
        let rows = sqlx::query(
            "SELECT id, author, kind, content FROM messages WHERE project_id = ? ORDER BY id",
        )
        .bind(project)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| StoredMessage {
                id: r.get("id"),
                author: r.get("author"),
                kind: r.get("kind"),
                content: r.get("content"),
            })
            .collect())
    }
}

/// A stored task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredTask {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub status: String,
    pub rounds: i64,
    /// The Boss's estimate for model routing (D-032); `true` when not given.
    pub hard: bool,
    /// When the Worker first took the task, and when it was accepted (D-041).
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

/// A stored security finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFinding {
    pub id: i64,
    pub title: String,
    pub details: String,
    pub status: String,
    pub closed_note: Option<String>,
}

/// A project memory note (D-030).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredNote {
    pub id: i64,
    /// "architecture", "decision" or "mistake".
    pub kind: String,
    pub text: String,
    pub created_at: i64,
}

/// A stored team run.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredRun {
    pub id: i64,
    pub started_at: i64,
    pub requests: i64,
    pub tokens: i64,
    pub cost: f64,
    /// `None` while the run is still going (or if it crashed).
    pub stop_reason: Option<String>,
}

fn stored_run(r: sqlx::sqlite::SqliteRow) -> StoredRun {
    StoredRun {
        id: r.get("id"),
        started_at: r.get("started_at"),
        requests: r.get("requests"),
        tokens: r.get("tokens"),
        cost: r.get("cost"),
        stop_reason: r.get("stop_reason"),
    }
}

impl Store {
    // ---------- tasks ----------

    pub async fn insert_task(&self, project: &str, title: &str, description: &str) -> Result<i64> {
        let res = sqlx::query(
            "INSERT INTO tasks (project_id, title, description, status, rounds, created_at)
             VALUES (?, ?, ?, 'pending', 0, ?)",
        )
        .bind(project)
        .bind(title)
        .bind(description)
        .bind(now())
        .execute(&self.pool)
        .await?;
        Ok(res.last_insert_rowid())
    }

    /// The Worker took the task: the first time only.
    pub async fn mark_task_started(&self, id: i64) -> Result<()> {
        sqlx::query("UPDATE tasks SET started_at = ? WHERE id = ? AND started_at IS NULL")
            .bind(now())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// The task was accepted.
    pub async fn mark_task_finished(&self, id: i64) -> Result<()> {
        sqlx::query("UPDATE tasks SET finished_at = ? WHERE id = ?").bind(now()).bind(id).execute(&self.pool).await?;
        Ok(())
    }

    /// Mark a task easy (`false`) or hard (`true`) for model routing.
    pub async fn set_task_hard(&self, id: i64, hard: bool) -> Result<()> {
        sqlx::query("UPDATE tasks SET hard = ? WHERE id = ?").bind(hard as i64).bind(id).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn update_task(&self, id: i64, status: &str, rounds: i64) -> Result<()> {
        sqlx::query("UPDATE tasks SET status = ?, rounds = ? WHERE id = ?")
            .bind(status)
            .bind(rounds)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn tasks(&self, project: &str) -> Result<Vec<StoredTask>> {
        let rows = sqlx::query(
            "SELECT id, title, description, status, rounds, hard, started_at, finished_at FROM tasks
             WHERE project_id = ? ORDER BY id",
        )
        .bind(project)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| StoredTask {
                id: r.get("id"),
                title: r.get("title"),
                description: r.get("description"),
                status: r.get("status"),
                rounds: r.get("rounds"),
                hard: r.get::<i64, _>("hard") != 0,
                started_at: r.get("started_at"),
                finished_at: r.get("finished_at"),
            })
            .collect())
    }

    // ---------- findings ----------

    pub async fn insert_finding(&self, project: &str, title: &str, details: &str) -> Result<i64> {
        let res = sqlx::query(
            "INSERT INTO findings (project_id, title, details, status, created_at)
             VALUES (?, ?, ?, 'open', ?)",
        )
        .bind(project)
        .bind(title)
        .bind(details)
        .bind(now())
        .execute(&self.pool)
        .await?;
        Ok(res.last_insert_rowid())
    }

    pub async fn close_finding(&self, id: i64, note: &str) -> Result<()> {
        sqlx::query("UPDATE findings SET status = 'closed', closed_note = ? WHERE id = ?")
            .bind(note)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // ---------- project memory ----------

    pub async fn add_note(&self, project: &str, kind: &str, text: &str) -> Result<i64> {
        let res = sqlx::query("INSERT INTO notes (project_id, kind, text, created_at) VALUES (?, ?, ?, ?)")
            .bind(project)
            .bind(kind)
            .bind(text)
            .bind(now())
            .execute(&self.pool)
            .await?;
        Ok(res.last_insert_rowid())
    }

    /// Notes of a project, oldest first.
    pub async fn notes(&self, project: &str) -> Result<Vec<StoredNote>> {
        let rows = sqlx::query("SELECT id, kind, text, created_at FROM notes WHERE project_id = ? ORDER BY id")
            .bind(project)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| StoredNote { id: r.get("id"), kind: r.get("kind"), text: r.get("text"), created_at: r.get("created_at") })
            .collect())
    }

    /// Delete note `id` of `project`. `false` when that project has no such note.
    pub async fn delete_note(&self, project: &str, id: i64) -> Result<bool> {
        let res = sqlx::query("DELETE FROM notes WHERE project_id = ? AND id = ?")
            .bind(project)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn findings(&self, project: &str) -> Result<Vec<StoredFinding>> {
        let rows = sqlx::query(
            "SELECT id, title, details, status, closed_note FROM findings
             WHERE project_id = ? ORDER BY id",
        )
        .bind(project)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| StoredFinding {
                id: r.get("id"),
                title: r.get("title"),
                details: r.get("details"),
                status: r.get("status"),
                closed_note: r.get("closed_note"),
            })
            .collect())
    }

    // ---------- runs ----------

    pub async fn start_run(&self, project: &str) -> Result<i64> {
        let res = sqlx::query("INSERT INTO runs (project_id, started_at) VALUES (?, ?)")
            .bind(project)
            .bind(now())
            .execute(&self.pool)
            .await?;
        Ok(res.last_insert_rowid())
    }

    pub async fn finish_run(&self, id: i64, requests: i64, tokens: i64, cost: f64, reason: &str) -> Result<()> {
        sqlx::query(
            "UPDATE runs SET ended_at = ?, requests = ?, tokens = ?, cost = ?, stop_reason = ? WHERE id = ?",
        )
        .bind(now())
        .bind(requests)
        .bind(tokens)
        .bind(cost)
        .bind(reason)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn run(&self, id: i64) -> Result<Option<StoredRun>> {
        let row = sqlx::query("SELECT id, started_at, requests, tokens, cost, stop_reason FROM runs WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(stored_run))
    }

    /// Every run of a project, oldest first (for `/budget`).
    pub async fn runs(&self, project: &str) -> Result<Vec<StoredRun>> {
        let rows = sqlx::query(
            "SELECT id, started_at, requests, tokens, cost, stop_reason FROM runs
             WHERE project_id = ? ORDER BY id",
        )
            .bind(project)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(stored_run).collect())
    }

    /// Every run of every project, oldest first (`/budget` outside a session).
    pub async fn all_runs(&self) -> Result<Vec<StoredRun>> {
        let rows = sqlx::query("SELECT id, started_at, requests, tokens, cost, stop_reason FROM runs ORDER BY id")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(stored_run).collect())
    }
}

#[cfg(unix)]
fn restrict_to_owner(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(not(unix))]
fn restrict_to_owner(_path: &Path) -> Result<()> {
    // Windows: rely on the user profile directory ACLs, like OpenCode (D-008).
    Ok(())
}

/// Saved team state of a project, used to resume a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectState {
    pub language: Option<String>,
    pub test_command: Option<String>,
    pub test_approved: bool,
    /// D-085: the command that starts the program, as the customer would start it.
    pub run_command: Option<String>,
}

/// One session (project record) as listed by `/resume`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: String,
    pub name: String,
    pub path: String,
    pub mode: String,
    pub created_at: i64,
    /// First message the human wrote, or "" if none.
    pub idea: String,
    /// The short name the Boss gave the project, or "" before the first plan.
    pub title: String,
    pub tasks_done: i64,
    pub tasks_total: i64,
}

impl SessionInfo {
    /// How the session is called on screen: the Boss's name for it, else the first
    /// request, else the folder.
    pub fn label(&self) -> &str {
        [&self.title, &self.idea, &self.name].into_iter().find(|s| !s.trim().is_empty()).map_or("", |s| s.as_str())
    }
}

impl Store {
    // ---------- sessions ----------

    /// Name the project, once: a later plan does not rename it.
    pub async fn set_project_title_once(&self, project: &str, title: &str) -> Result<()> {
        sqlx::query("UPDATE projects SET title = ? WHERE id = ? AND title = ''")
            .bind(title)
            .bind(project)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_project_language(&self, project: &str, language: &str) -> Result<()> {
        sqlx::query("UPDATE projects SET language = ? WHERE id = ?")
            .bind(language)
            .bind(project)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_project_test(&self, project: &str, command: Option<&str>, approved: bool) -> Result<()> {
        sqlx::query("UPDATE projects SET test_command = ?, test_approved = ? WHERE id = ?")
            .bind(command)
            .bind(approved as i64)
            .bind(project)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_project_run(&self, project: &str, command: Option<&str>) -> Result<()> {
        sqlx::query("UPDATE projects SET run_command = ? WHERE id = ?")
            .bind(command)
            .bind(project)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Where the project lives on this machine, for reading it before the container
    /// exists (D-086).
    pub async fn project_path(&self, project: &str) -> Result<Option<String>> {
        let r = sqlx::query("SELECT path FROM projects WHERE id = ?").bind(project).fetch_optional(&self.pool).await?;
        Ok(r.map(|r| r.get("path")))
    }

    pub async fn project_state(&self, project: &str) -> Result<ProjectState> {
        let r = sqlx::query("SELECT language, test_command, test_approved, run_command FROM projects WHERE id = ?")
            .bind(project)
            .fetch_one(&self.pool)
            .await?;
        Ok(ProjectState {
            language: r.get("language"),
            test_command: r.get("test_command"),
            run_command: r.get("run_command"),
            test_approved: r.get::<i64, _>("test_approved") != 0,
        })
    }

    /// Sessions in `path` (or everywhere when `None`), newest first.
    pub async fn sessions(&self, path: Option<&str>) -> Result<Vec<SessionInfo>> {
        let rows = sqlx::query(
            "SELECT p.id, p.name, p.path, p.mode, p.created_at, p.title,
                    COALESCE((SELECT content FROM messages m
                              WHERE m.project_id = p.id AND m.author = 'human' AND m.kind = 'text'
                              ORDER BY m.id LIMIT 1), '') AS idea,
                    (SELECT COUNT(*) FROM tasks t WHERE t.project_id = p.id AND t.status = 'accepted') AS done,
                    (SELECT COUNT(*) FROM tasks t WHERE t.project_id = p.id) AS total
             FROM projects p
             WHERE ?1 IS NULL OR p.path = ?1
             ORDER BY p.created_at DESC, p.rowid DESC",
        )
        .bind(path)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| SessionInfo {
                id: r.get("id"),
                name: r.get("name"),
                path: r.get("path"),
                mode: r.get("mode"),
                created_at: r.get("created_at"),
                idea: r.get("idea"),
                title: r.get("title"),
                tasks_done: r.get("done"),
                tasks_total: r.get("total"),
            })
            .collect())
    }
}

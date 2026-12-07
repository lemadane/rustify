//! Local demonstration: SQLite transactions/migrations, cache, jobs, HTML templates.
//! Run with --migrate for migration-only mode; no authentication is installed.
use rustify_web::{
    ecosystem::{
        cache::{MemoryCache, cache},
        jobs::{JobConfig, Jobs, jobs},
        sqlite::{
            Sqlite, sqlite,
            sqlx::{
                self,
                migrate::Migrator,
                sqlite::{SqliteConnectOptions, SqlitePoolOptions},
            },
        },
        templates::{Templates, templates},
    },
    prelude::*,
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, time::Duration};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct NewNote {
    body: String,
}
#[derive(Serialize, Deserialize)]
struct Note {
    id: i64,
    body: String,
}
fn db_error(_: sqlx::Error) -> Error {
    Error::internal("SQLite operation failed")
}
async fn notes(database: Sqlite, cache: MemoryCache) -> Result<Vec<Note>> {
    if let Some(bytes) = cache.get("notes") {
        return serde_json::from_slice(&bytes).map_err(|_| Error::internal("Invalid cached notes"));
    }
    let token = cache.token();
    let rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, body FROM notes ORDER BY id DESC LIMIT 100")
            .fetch_all(&database.pool()?)
            .await
            .map_err(db_error)?;
    let notes: Vec<Note> = rows
        .into_iter()
        .map(|(id, body)| Note { id, body })
        .collect();
    let bytes = serde_json::to_vec(&notes).map_err(|_| Error::internal("Serialization failed"))?;
    // Cache failure does not make the backing database unavailable.
    let _ = cache.insert_if_current("notes", bytes, Duration::from_secs(10), &token);
    Ok(notes)
}
fn application(database: Sqlite) -> Result<Rustify> {
    let mut app = Rustify::new();
    let memory = MemoryCache::new(4, 512 * 1024)?;
    let renderer = Templates::new(
        [("index.html", include_str!("sqlite_app/index.html"))],
        512 * 1024,
        100_000,
    )?;
    let job_database = database.clone();
    let job_cache = memory.clone();
    let queue = Jobs::new(JobConfig::default(), move |_| {
        let database = job_database.clone();
        let cache = job_cache.clone();
        async move { notes(database, cache).await.map(|_| ()) }
    })?;
    app.register_with(PluginOptions::new("database"), |plugin| {
        sqlite(plugin, database)?;
        cache(plugin, memory)?;
        templates(plugin, renderer)?;
        // Child closes before its database parent, including on failed startup.
        plugin.register_with(PluginOptions::new("application"), |plugin| {
            jobs(plugin, queue)?;
            plugin.get("/", async |request, reply| {
                let database = request.state::<Sqlite>().unwrap().clone();
                let cache = request.state::<MemoryCache>().unwrap().clone();
                let templates = request.state::<Templates>().unwrap().clone();
                let notes = notes(database, cache).await?;
                reply.html(templates.render("index.html", json!({"notes": notes}))?)
            })?;
            plugin.get("/notes", async |request, reply| {
                let database = request.state::<Sqlite>().unwrap().clone();
                let cache = request.state::<MemoryCache>().unwrap().clone();
                reply.json(notes(database, cache).await?)
            })?;
            plugin.route(
                Route::new(
                    Method::POST,
                    "/notes",
                    async |request: Request, reply: Reply| {
                        let input: NewNote = request.json()?;
                        if input.body.trim().is_empty() || input.body.chars().count() > 500 {
                            return Err(Error::bad_request("body must contain 1–500 characters"));
                        }
                        let database = request.state::<Sqlite>().unwrap().clone();
                        let cache = request.state::<MemoryCache>().unwrap().clone();
                        let pool = database.pool()?;
                        let mut transaction = pool.begin().await.map_err(db_error)?;
                        let id = sqlx::query("INSERT INTO notes (body) VALUES (?)")
                            .bind(&input.body)
                            .execute(&mut *transaction)
                            .await
                            .map_err(db_error)?
                            .last_insert_rowid();
                        sqlx::query("INSERT INTO audit (note_id, action) VALUES (?, 'created')")
                            .bind(id)
                            .execute(&mut *transaction)
                            .await
                            .map_err(db_error)?;
                        transaction.commit().await.map_err(db_error)?;
                        cache.invalidate("notes");
                        reply.status(StatusCode::CREATED).json(Note {
                            id,
                            body: input.body,
                        })
                    },
                )
                .body::<NewNote>(),
            )?;
            plugin.delete("/notes/{id}", async |request, reply| {
                let id: i64 = request
                    .param("id")?
                    .parse()
                    .map_err(|_| Error::bad_request("Invalid note ID"))?;
                let database = request.state::<Sqlite>().unwrap().clone();
                let cache = request.state::<MemoryCache>().unwrap().clone();
                let pool = database.pool()?;
                let mut transaction = pool.begin().await.map_err(db_error)?;
                let deleted = sqlx::query("DELETE FROM notes WHERE id = ?")
                    .bind(id)
                    .execute(&mut *transaction)
                    .await
                    .map_err(db_error)?
                    .rows_affected();
                if deleted == 0 {
                    return reply.status(StatusCode::NOT_FOUND).text("Note not found");
                }
                sqlx::query("INSERT INTO audit (note_id, action) VALUES (?, 'deleted')")
                    .bind(id)
                    .execute(&mut *transaction)
                    .await
                    .map_err(db_error)?;
                transaction.commit().await.map_err(db_error)?;
                cache.invalidate("notes");
                reply.status(StatusCode::NO_CONTENT).bytes("")
            })?;
            plugin.post("/warm-cache", async |request, reply| {
                // Best-effort acceleration; losing this job cannot lose application data.
                let _ticket = request.state::<Jobs>().unwrap().submit(json!(null))?;
                reply
                    .status(StatusCode::ACCEPTED)
                    .json(json!({"accepted": true}))
            })?;
            Ok(())
        })?;
        Ok(())
    })?;
    Ok(app)
}
#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if !args.is_empty() && args != ["--migrate"] {
        return Err(Error::bad_request("Usage: sqlite_app [--migrate]"));
    }
    let path = std::env::var_os("RUSTIFY_SQLITE_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| "rustify-example.sqlite".into());
    let migration_path = std::env::var_os("RUSTIFY_MIGRATIONS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/sqlite_app/migrations")
        });
    let migrations = Migrator::new(migration_path.as_path())
        .await
        .map_err(|_| Error::internal("Could not load migration directory"))?;
    let database = Sqlite::new(
        SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5)),
        SqlitePoolOptions::new()
            .max_connections(4)
            .acquire_timeout(Duration::from_secs(5)),
        Some(migrations),
    );
    if args == ["--migrate"] {
        let result = database.start().await;
        database.close().await;
        result?;
        println!("SQLite migrations applied and validated.");
        return Ok(());
    }
    application(database)?.listen("127.0.0.1:3000").await
}

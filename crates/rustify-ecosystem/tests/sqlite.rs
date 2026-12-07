#![cfg(feature = "sqlite")]
use rustify_core::*;
use rustify_ecosystem::sqlite::{
    Sqlite, sqlite,
    sqlx::{
        self,
        migrate::Migrator,
        sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    },
};
use std::{path::Path, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
};
async fn database(root: &Path) -> Sqlite {
    let migrations = Migrator::new(root.join("migrations").as_path())
        .await
        .unwrap();
    Sqlite::new(
        SqliteConnectOptions::new()
            .filename(root.join("data.sqlite"))
            .create_if_missing(true)
            .foreign_keys(true),
        SqlitePoolOptions::new()
            .max_connections(2)
            .acquire_timeout(Duration::from_secs(2)),
        Some(migrations),
    )
}
fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("migrations")).unwrap();
    std::fs::write(root.path().join("migrations/1_items.sql"), "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE); CREATE TABLE audit (item_id INTEGER NOT NULL REFERENCES items(id));").unwrap();
    root
}
#[tokio::test]
async fn real_sqlite_migrations_transactions_restart_and_checksum_validation() {
    let root = fixture();
    let db = database(root.path()).await;
    assert!(db.pool().is_err());
    db.start().await.unwrap();
    db.start().await.unwrap();
    let pool = db.pool().unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO items VALUES (1, 'first')")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("INSERT INTO audit VALUES (1)")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO items VALUES (2, 'second')")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(
        sqlx::query("INSERT INTO audit VALUES (99)")
            .execute(&mut *tx)
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM items")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    db.close().await;
    assert!(pool.is_closed());
    assert!(db.pool().is_err());
    assert!(db.start().await.is_err());
    let next = database(root.path()).await;
    next.start().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM _sqlx_migrations")
            .fetch_one(&next.pool().unwrap())
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT name FROM items")
            .fetch_one(&next.pool().unwrap())
            .await
            .unwrap(),
        "first"
    );
    next.close().await;
    std::fs::write(root.path().join("migrations/1_items.sql"), "SELECT 123;").unwrap();
    let changed = database(root.path()).await;
    assert_eq!(
        changed.start().await.unwrap_err().diagnostic().code,
        "RUSTIFY_MIGRATION_001"
    );
    assert!(changed.pool().is_err());
    changed.close().await;
}
#[tokio::test]
async fn failed_migration_rolls_back_and_prevents_server_startup() {
    let root = fixture();
    std::fs::write(
        root.path().join("migrations/2_invalid.sql"),
        "CREATE TABLE partial (id INTEGER); INSERT INTO missing_table VALUES (1);",
    )
    .unwrap();
    let db = database(root.path()).await;
    let mut app = Rustify::new();
    app.register(|plugin| sqlite(plugin, db.clone())).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let result = app.serve(listener, std::future::pending::<()>()).await;
    assert!(result.is_err());
    assert!(db.pool().is_err());
    let raw = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(root.path().join("data.sqlite")))
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sqlite_master WHERE name = 'partial'")
            .fetch_one(&raw)
            .await
            .unwrap(),
        0
    );
    raw.close().await;
}
#[tokio::test]
async fn scoped_pool_is_ready_before_http_and_closed_after_shutdown() {
    let root = fixture();
    let db = database(root.path()).await;
    let mut app = Rustify::new();
    app.register_with(PluginOptions::new("database").prefix("/db"), |plugin| {
        sqlite(plugin, db.clone())?;
        plugin.get("/count", async |request, reply| {
            let pool = request.state::<Sqlite>().unwrap().pool()?;
            let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM items")
                .fetch_one(&pool)
                .await
                .map_err(|_| Error::internal("Query failed"))?;
            reply.json(json!(count))
        })?;
        Ok(())
    })
    .unwrap();
    app.get("/outside", async |request, reply| {
        assert!(request.state::<Sqlite>().is_none());
        reply.text("ok")
    })
    .unwrap();
    assert_eq!(
        app.inject().get("/outside").send().await.unwrap().status(),
        StatusCode::OK
    );
    assert_eq!(
        app.inject().get("/db/count").send().await.unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (ready_tx, ready_rx) = oneshot::channel();
    let ready = std::sync::Mutex::new(Some(ready_tx));
    app.add_application_hook(ApplicationHook::OnListen, move |_| {
        ready.lock().unwrap().take().unwrap().send(()).unwrap();
        async { Ok(()) }
    });
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(app.serve(listener, async {
        let _ = stopped.await;
    }));
    ready_rx.await.unwrap();
    let pool = db.pool().unwrap();
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(b"GET /db/count HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut output = String::new();
    stream.read_to_string(&mut output).await.unwrap();
    assert!(output.starts_with("HTTP/1.1 200"));
    assert!(output.ends_with('0'));
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    assert!(pool.is_closed());
}

#[cfg(feature = "jobs")]
#[tokio::test]
async fn dependent_jobs_drain_before_database_close_and_registration_has_no_io() {
    use rustify_ecosystem::jobs::{JobConfig, JobStatus, Jobs, jobs};
    let root = fixture();
    let db = database(root.path()).await;
    let job_db = db.clone();
    let queue = Jobs::new(JobConfig::default(), move |_| {
        let db = job_db.clone();
        async move {
            sqlx::query("INSERT INTO items VALUES (1, 'job')")
                .execute(&db.pool()?)
                .await
                .map_err(|_| Error::internal("job insert failed"))?;
            Ok(())
        }
    })
    .unwrap();
    let mut app = Rustify::new();
    assert!(
        app.register_with(PluginOptions::new("rolled-back"), |plugin| {
            sqlite(plugin, db.clone())?;
            Err(Error::internal("rollback"))
        })
        .is_err()
    );
    assert!(!root.path().join("data.sqlite").exists());
    app.register_with(PluginOptions::new("database"), |plugin| {
        sqlite(plugin, db.clone())?;
        plugin.register(|plugin| jobs(plugin, queue.clone()))?;
        Ok(())
    })
    .unwrap();
    assert!(!root.path().join("data.sqlite").exists());
    let (outcome_tx, outcome_rx) = oneshot::channel();
    let sender = std::sync::Mutex::new(Some(outcome_tx));
    let submit = queue.clone();
    app.add_application_hook(ApplicationHook::OnListen, move |_| {
        sender
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(submit.submit(json!(null)).unwrap())
            .ok()
            .unwrap();
        async { Ok(()) }
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    app.serve(listener, async {}).await.unwrap();
    assert_eq!(
        outcome_rx.await.unwrap().outcome().await.status,
        JobStatus::Completed
    );
    assert!(db.pool().is_err());
    assert!(queue.submit(json!(null)).is_err());
    let next = database(root.path()).await;
    next.start().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT name FROM items")
            .fetch_one(&next.pool().unwrap())
            .await
            .unwrap(),
        "job"
    );
    next.close().await;
}

#[tokio::test]
async fn sqlx_08_history_and_rows_survive_09_upgrade() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("migrations")).unwrap();
    std::fs::write(
        root.path().join("migrations/1_items.sql"),
        include_str!("fixtures/sqlx-08/migrations/1_items.sql"),
    )
    .unwrap();
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(root.path().join("data.sqlite"))
                .create_if_missing(true),
        )
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("fixtures/sqlx-08/database.sql"))
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let db = database(root.path()).await;
    db.start().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT name FROM items WHERE id=1")
            .fetch_one(&db.pool().unwrap())
            .await
            .unwrap(),
        "before-upgrade",
    );
    sqlx::query("INSERT INTO items VALUES (2, 'after-upgrade')")
        .execute(&db.pool().unwrap())
        .await
        .unwrap();
    db.close().await;
    let reopened = database(root.path()).await;
    reopened.start().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM items")
            .fetch_one(&reopened.pool().unwrap())
            .await
            .unwrap(),
        2,
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM _sqlx_migrations")
            .fetch_one(&reopened.pool().unwrap())
            .await
            .unwrap(),
        1,
    );
    reopened.close().await;
}

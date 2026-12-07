#![cfg(feature = "sqlite")]
use rustify_sql::{
    Result, Row, Sql, SqlInsert, SqlRow, SqlUpdate, identifier, sql, sql_file, sql_fragment,
};
#[derive(Debug, SqlRow, PartialEq)]
struct User {
    id: i64,
    name: String,
    email: Option<String>,
}
#[derive(SqlInsert)]
struct NewUser {
    name: String,
    email: Option<String>,
}
#[derive(SqlUpdate)]
struct Change {
    name: String,
}
async fn database() -> Result<Sql> {
    let db = Sql::connect("sqlite::memory:").await?;
    sql!(
        db,
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, email TEXT)"
    )
    .execute()
    .await?;
    Ok(db)
}
#[tokio::test]
async fn bindings_mapping_fragments_lists_and_files() -> Result<()> {
    let db = database().await?;
    let name = "Robert'); DROP TABLE users; --";
    let email: Option<String> = None;
    sql!(
        db,
        "INSERT INTO users (name, email) VALUES ({name}, {email})"
    )
    .execute()
    .await?;
    let id = 1_i64;
    let user = sql_file!(db, "tests/sql/user.sql", id)
        .fetch_one_as::<User>()
        .await?;
    assert_eq!(user.name, name);
    assert_eq!(user.email, None);
    let condition = sql_fragment!("WHERE name = {name}");
    let table = identifier("users");
    let ids = vec![1_i64, 2];
    let rows = sql!(
        db,
        "SELECT id, name, email FROM {table} {condition} AND id IN ({ids*})"
    )
    .fetch_all_as::<User>()
    .await?;
    assert_eq!(rows, vec![user]);
    let ids: Vec<i64> = vec![];
    assert!(
        sql!(db, "SELECT * FROM users WHERE id IN ({ids*})")
            .fetch_all()
            .await
            .is_err()
    );
    let row = sql!(
        db,
        "SELECT '{literal}' AS value /* {ignored} */ -- {ignored}\n"
    )
    .fetch_one()
    .await?;
    assert_eq!(row.try_get::<String, _>("value")?, "{literal}");
    let hostile = identifier("users\"; DROP TABLE users; --");
    assert!(
        sql!(db, "SELECT * FROM {hostile}")
            .fetch_all()
            .await
            .is_err()
    );
    assert_eq!(sql!(db, "SELECT * FROM users").fetch_all().await?.len(), 1);
    db.close().await;
    assert!(sql!(db, "SELECT 1").fetch_all().await.is_err());
    Ok(())
}
#[tokio::test]
async fn struct_writes_batched_and_atomic() -> Result<()> {
    let db = database().await?;
    db.insert(
        "users",
        &NewUser {
            name: "first".into(),
            email: Some("a@b.test".into()),
        },
    )
    .await?;
    let rows: Vec<_> = (0..1100)
        .map(|i| NewUser {
            name: format!("user-{i}"),
            email: None,
        })
        .collect();
    assert_eq!(db.insert_many("users", &rows).await?, 1100);
    let changes = Change {
        name: "changed".into(),
    };
    assert!(db.update("users", &changes).execute().await.is_err());
    assert_eq!(
        db.update("users", &changes)
            .where_eq("id", 1_i64)
            .execute()
            .await?
            .rows_affected(),
        1
    );
    let mut rows: Vec<_> = (0..600)
        .map(|i| NewUser {
            name: format!("rollback-{i}"),
            email: None,
        })
        .collect();
    rows.push(NewUser {
        name: "changed".into(),
        email: None,
    });
    assert!(db.insert_many("users", &rows).await.is_err());
    assert_eq!(
        sql!(db, "SELECT COUNT(*) AS n FROM users")
            .fetch_one()
            .await?
            .try_get::<i64, _>("n")?,
        1101
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn transactions_savepoints_errors_and_cancellation() -> Result<()> {
    let db = database().await?;
    db.transaction(async |tx| {
        let name = "committed";
        sql!(tx, "INSERT INTO users (name) VALUES ({name})")
            .execute()
            .await?;
        let mut savepoint = tx.begin().await?;
        sql!(
            savepoint,
            "INSERT INTO users (name) VALUES ('savepoint rollback')"
        )
        .execute()
        .await?;
        savepoint.rollback().await?;
        Ok(())
    })
    .await?;
    let failure: Result<()> = db
        .transaction(async |tx| {
            sql!(tx, "INSERT INTO users (name) VALUES ('rollback')")
                .execute()
                .await?;
            Err(rustify_sql::Error::RowNotFound)
        })
        .await;
    assert!(failure.is_err());
    let mut tx = db.begin().await?;
    sql!(tx, "INSERT INTO users (name) VALUES ('drop rollback')")
        .execute()
        .await?;
    drop(tx);
    assert_eq!(
        sql!(db, "SELECT name FROM users").fetch_all().await?.len(),
        1
    );
    let clone = db.clone();
    let (started, wait) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let mut tx = clone.begin().await.unwrap();
        sql!(tx, "INSERT INTO users (name) VALUES ('cancel rollback')")
            .execute()
            .await
            .unwrap();
        started.send(()).unwrap();
        std::future::pending::<()>().await;
    });
    wait.await.unwrap();
    task.abort();
    let _ = task.await;
    assert_eq!(
        sql!(db, "SELECT name FROM users").fetch_all().await?.len(),
        1
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn migrations_and_null_binary_parameters() -> Result<()> {
    let db = Sql::connect("sqlite::memory:").await?;
    let migrations = rustify_sql::Migrator::new(std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/migrations"
    )))
    .await
    .unwrap();
    db.migrate(&migrations).await.unwrap();
    db.migrate(&migrations).await.unwrap();
    let bytes = vec![0_u8, 255, 1];
    let absent: Option<i64> = None;
    let row = sql!(db, "SELECT {bytes} AS bytes, {absent} AS absent")
        .fetch_one()
        .await?;
    assert_eq!(row.try_get::<Vec<u8>, _>("bytes")?, bytes);
    assert_eq!(row.try_get::<Option<i64>, _>("absent")?, None);
    assert!(
        sql!(db, "SELECT * FROM absent_table")
            .fetch_all()
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn file_database_persists_and_rejects_modified_migrations() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let migration_dir = dir.path().join("migrations");
    std::fs::create_dir(&migration_dir).unwrap();
    let path = migration_dir.join("1_initial.sql");
    std::fs::write(&path, "CREATE TABLE durable (id INTEGER PRIMARY KEY);").unwrap();
    let url = format!(
        "sqlite://{}?mode=rwc",
        dir.path().join("data.sqlite").display()
    );
    let db = Sql::connect(&url).await?;
    let migrations = rustify_sql::Migrator::new(migration_dir.as_path())
        .await
        .unwrap();
    db.migrate(&migrations).await.unwrap();
    sql!(db, "INSERT INTO durable (id) VALUES (7)")
        .execute()
        .await?;
    db.close().await;
    let db = Sql::connect(&url).await?;
    db.migrate(&migrations).await.unwrap();
    assert_eq!(
        sql!(db, "SELECT id FROM durable")
            .fetch_one()
            .await?
            .try_get::<i64, _>("id")?,
        7
    );
    std::fs::write(
        &path,
        "CREATE TABLE durable (id INTEGER PRIMARY KEY, changed TEXT);",
    )
    .unwrap();
    let changed = rustify_sql::Migrator::new(migration_dir.as_path())
        .await
        .unwrap();
    assert!(db.migrate(&changed).await.is_err());
    db.close().await;
    Ok(())
}

#[cfg(feature = "framework")]
#[tokio::test]
async fn framework_readiness_and_shutdown_own_pool_lifetime() -> Result<()> {
    use rustify_core::{PluginOptions, Rustify};
    let db = Sql::connect("sqlite::memory:").await?;
    let migrations = rustify_sql::Migrator::new(std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/migrations"
    )))
    .await
    .unwrap();
    let mut app = Rustify::new();
    app.register_with(PluginOptions::new("database"), |plugin| {
        rustify_sql::install(plugin, db.clone(), Some(migrations))?;
        let check = db.clone();
        plugin.add_application_hook(rustify_core::ApplicationHook::OnReady, move |_| {
            let db = check.clone();
            async move {
                sql!(db, "SELECT * FROM migrated")
                    .fetch_all()
                    .await
                    .unwrap();
                Ok(())
            }
        });
        Ok(())
    })
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    app.serve(listener, async {}).await.unwrap();
    assert!(db.pool().is_closed());
    Ok(())
}

#[tokio::test]
async fn portable_boolean_rows_are_strict_and_nullable() -> Result<()> {
    #[derive(SqlRow)]
    struct Flags {
        active: bool,
        absent: Option<bool>,
    }
    let db = database().await?;
    let active = true;
    let absent: Option<bool> = None;
    let flags = sql!(db, "SELECT {active} AS active, {absent} AS absent")
        .fetch_one_as::<Flags>()
        .await?;
    assert!(flags.active);
    assert_eq!(flags.absent, None);
    assert!(
        sql!(db, "SELECT 2 AS active, NULL AS absent")
            .fetch_one_as::<Flags>()
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[cfg(feature = "framework")]
#[tokio::test]
async fn failed_migration_blocks_readiness_and_closes_pool() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("1_broken.sql"),
        "CREATE TABLE partial (id INTEGER); INSERT INTO nonexistent VALUES (1);",
    )
    .unwrap();
    let migrations = rustify_sql::Migrator::new(dir.path()).await.unwrap();
    let db = Sql::connect("sqlite::memory:").await?;
    let mut app = rustify_core::Rustify::new();
    app.register(|plugin| rustify_sql::install(plugin, db.clone(), Some(migrations)))
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    assert!(app.serve(listener, async {}).await.is_err());
    assert!(db.pool().is_closed());
    Ok(())
}

use rustify_sql::{Result, Row, Sql, SqlInsert, SqlRow, SqlUpdate, sql};
#[derive(SqlInsert, SqlRow, Debug, PartialEq)]
struct Item {
    id: i64,
    name: String,
}
#[derive(SqlUpdate)]
struct Change {
    name: String,
}
/// This test writes to a disposable database only. The runner creates it.
#[tokio::test]
#[ignore = "requires RUSTIFY_SQL_TEST_URL for a disposable PostgreSQL/MySQL/MariaDB database"]
async fn external_database_contract() -> Result<()> {
    let url = std::env::var("RUSTIFY_SQL_TEST_URL").expect("disposable database URL required");
    let db = Sql::connect_with(
        &url,
        rustify_sql::sqlx::any::AnyPoolOptions::new().max_connections(1),
    )
    .await?;
    let migrations = rustify_sql::Migrator::new(std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/migrations"
    )))
    .await
    .unwrap();
    db.migrate(&migrations).await.unwrap();
    db.migrate(&migrations).await.unwrap();
    assert!(
        sql!(db, "SELECT * FROM migrated")
            .fetch_all()
            .await?
            .is_empty()
    );
    sql!(db, "CREATE TEMPORARY TABLE rustify_sql_contract (id BIGINT PRIMARY KEY, name VARCHAR(255) NOT NULL UNIQUE, active BOOLEAN NOT NULL DEFAULT TRUE)").execute().await?;
    let first = Item {
        id: 1,
        name: "x'); DROP TABLE rustify_sql_contract; --".into(),
    };
    db.insert("rustify_sql_contract", &first).await?;
    let rows = vec![
        Item {
            id: 2,
            name: "two".into(),
        },
        Item {
            id: 3,
            name: "three".into(),
        },
    ];
    assert_eq!(db.insert_many("rustify_sql_contract", &rows).await?, 2);
    let ids = [1_i64];
    assert_eq!(
        sql!(
            db,
            "SELECT id, name FROM rustify_sql_contract WHERE id IN ({ids*})"
        )
        .fetch_one_as::<Item>()
        .await?,
        first
    );
    db.update(
        "rustify_sql_contract",
        &Change {
            name: "updated".into(),
        },
    )
    .where_eq("id", 2_i64)
    .execute()
    .await?;
    let result: Result<()> = db
        .transaction(async |tx| {
            sql!(tx, "DELETE FROM rustify_sql_contract WHERE id = 1")
                .execute()
                .await?;
            let mut savepoint = tx.begin().await?;
            sql!(savepoint, "DELETE FROM rustify_sql_contract WHERE id = 2")
                .execute()
                .await?;
            savepoint.rollback().await?;
            Err(rustify_sql::Error::RowNotFound)
        })
        .await;
    assert!(result.is_err());
    assert_eq!(
        sql!(db, "SELECT COUNT(*) AS n FROM rustify_sql_contract")
            .fetch_one()
            .await?
            .try_get::<i64, _>("n")?,
        3
    );
    #[derive(SqlRow)]
    struct Flag {
        active: bool,
    }
    let selection = if db.dialect() == rustify_sql::Dialect::MySql {
        rustify_sql::sql_fragment!("CAST(active AS SIGNED)")
    } else {
        rustify_sql::sql_fragment!("active")
    };
    assert!(
        sql!(
            db,
            "SELECT {selection} AS active FROM rustify_sql_contract WHERE id = 1"
        )
        .fetch_one_as::<Flag>()
        .await?
        .active
    );
    let active = true;
    assert!(
        sql!(db, "SELECT {active} AS active")
            .fetch_one_as::<Flag>()
            .await?
            .active
    );
    db.close().await;
    Ok(())
}

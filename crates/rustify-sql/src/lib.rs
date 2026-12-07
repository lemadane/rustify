//! SQL-first database access with bound values and explicit pool ownership.
extern crate self as rustify_sql;
mod fragment;
mod query;
pub use fragment::{Fragment, Identifier, Parameter, identifier};
pub use query::{Query, SqlRow, SqlValue, Update};
pub use rustify_sql_macros::{SqlInsert, SqlRow, SqlUpdate, sql, sql_file, sql_fragment};
pub use sqlx;
#[cfg(feature = "checked")]
/// SQLx compile-time checked SQL, using SQLx's native placeholders and typed pools.
pub use sqlx::query as sql_checked;
use sqlx::{Any, AnyPool, Connection, any::AnyPoolOptions};
pub use sqlx::{Error, Row, any::AnyRow, migrate::Migrator};
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Sqlite,
    Postgres,
    MySql,
}
impl Dialect {
    fn from_url(url: &str) -> Result<Self> {
        match url.split(':').next() {
            Some("sqlite") => Ok(Self::Sqlite),
            Some("postgres" | "postgresql") => Ok(Self::Postgres),
            Some("mysql") => Ok(Self::MySql),
            _ => Err(invalid("unsupported database URL scheme")),
        }
    }
    fn parameter_limit(self) -> usize {
        if self == Self::Sqlite { 999 } else { 65535 }
    }
}
fn invalid(message: &str) -> Error {
    Error::Protocol(format!("RUSTIFY_SQL_001: {message}"))
}

/// Clones share a bounded pool. Closing any clone closes the shared pool.
#[derive(Clone)]
pub struct Sql {
    pool: AnyPool,
    dialect: Dialect,
}
impl Sql {
    /// Uses at most five connections (one for an in-memory SQLite database).
    pub async fn connect(url: &str) -> Result<Self> {
        let max = if url.starts_with("sqlite:")
            && (url.contains(":memory:") || url.contains("mode=memory"))
        {
            1
        } else {
            5
        };
        Self::connect_with(url, AnyPoolOptions::new().max_connections(max)).await
    }
    /// Pool options control acquisition deadlines and connection limits.
    pub async fn connect_with(url: &str, options: AnyPoolOptions) -> Result<Self> {
        let dialect = Dialect::from_url(url)?;
        sqlx::any::install_default_drivers();
        let pool = options.connect(url).await?;
        Ok(Self { pool, dialect })
    }
    pub fn dialect(&self) -> Dialect {
        self.dialect
    }
    pub fn pool(&self) -> &AnyPool {
        &self.pool
    }
    pub async fn close(&self) {
        self.pool.close().await;
    }
    pub fn query(&self, fragment: Fragment) -> Query<'_> {
        Query::pool(&self.pool, self.dialect, fragment)
    }
    /// Explicit literal native SQL escape hatch. Use `sql!` for bound values.
    pub fn raw(&self, sql: &'static str) -> Query<'_> {
        self.query(Fragment::native(sql))
    }
    pub async fn migrate(
        &self,
        migrations: &Migrator,
    ) -> std::result::Result<(), sqlx::migrate::MigrateError> {
        migrations.run(&self.pool).await
    }
    pub async fn begin(&self) -> Result<SqlTransaction<'static>> {
        Ok(SqlTransaction {
            inner: self.pool.begin().await?,
            dialect: self.dialect,
        })
    }
    /// Commit on success, roll back on error; cancellation rolls back on drop.
    pub async fn transaction<T, F>(&self, operation: F) -> Result<T>
    where
        F: for<'a> AsyncFnOnce(&'a mut SqlTransaction<'static>) -> Result<T>,
    {
        let mut tx = self.begin().await?;
        match operation(&mut tx).await {
            Ok(value) => {
                tx.commit().await?;
                Ok(value)
            }
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
    }
    pub async fn insert<T: SqlInsert>(
        &self,
        table: &str,
        row: &T,
    ) -> Result<sqlx::any::AnyQueryResult> {
        self.query(query::insert_fragment(table, &[row])?)
            .execute()
            .await
    }
    /// Atomic batches, conservatively capped at the backend's parameter limit.
    pub async fn insert_many<T: SqlInsert>(&self, table: &str, rows: &[T]) -> Result<u64> {
        if rows.is_empty() {
            return Ok(0);
        }
        let width = T::columns().len();
        if width == 0 || width > self.dialect.parameter_limit() {
            return Err(invalid("invalid insert width"));
        }
        let mut tx = self.begin().await?;
        let mut affected = 0;
        for batch in rows.chunks(self.dialect.parameter_limit() / width) {
            let refs: Vec<_> = batch.iter().collect();
            affected += tx
                .query(query::insert_fragment(table, &refs)?)
                .execute()
                .await?
                .rows_affected();
        }
        tx.commit().await?;
        Ok(affected)
    }
    pub fn update<T: SqlUpdate>(&self, table: &str, row: &T) -> Update<'_> {
        Update::new(self, table, row)
    }
}
/// Owned SQLx transaction; nested `begin` creates a savepoint.
pub struct SqlTransaction<'a> {
    inner: sqlx::Transaction<'a, Any>,
    dialect: Dialect,
}
impl SqlTransaction<'_> {
    pub fn query(&mut self, fragment: Fragment) -> Query<'_> {
        Query::connection(&mut self.inner, self.dialect, fragment)
    }
    pub fn raw(&mut self, sql: &'static str) -> Query<'_> {
        self.query(Fragment::native(sql))
    }
    pub async fn begin(&mut self) -> Result<SqlTransaction<'_>> {
        Ok(SqlTransaction {
            inner: self.inner.begin().await?,
            dialect: self.dialect,
        })
    }
    pub async fn commit(self) -> Result<()> {
        self.inner.commit().await
    }
    pub async fn rollback(self) -> Result<()> {
        self.inner.rollback().await
    }
}
/// Struct fields become quoted column names and bound values.
pub trait SqlInsert {
    fn columns() -> &'static [&'static str];
    fn values(&self) -> Vec<Fragment>;
}
/// Updates require an explicit WHERE equality predicate before execution.
pub trait SqlUpdate {
    fn columns() -> &'static [&'static str];
    fn values(&self) -> Vec<Fragment>;
}

/// Install an already connected pool, gate readiness on migrations, and close on shutdown.
/// Registration itself performs no I/O. Use child scopes for dependent workers.
#[cfg(feature = "framework")]
pub fn install(
    plugin: &mut rustify_core::Plugin<'_>,
    db: Sql,
    migrations: Option<Migrator>,
) -> rustify_core::Result<()> {
    use rustify_core::{ApplicationHook, Error, StatusCode};
    if plugin.state::<Sql>().is_some() {
        return Err(Error::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "RUSTIFY_SQL_002",
            "SQL already installed in this scope ancestry",
            "Install one pool per scope ancestry.",
        ));
    }
    plugin.decorate(db.clone());
    let startup = db.clone();
    let migrations = std::sync::Arc::new(migrations);
    plugin.add_application_hook(ApplicationHook::OnReady, move |_| {
        let db = startup.clone();
        let migrations = migrations.clone();
        async move {
            if db.pool.acquire().await.is_err() {
                db.close().await;
                return Err(Error::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "RUSTIFY_SQL_004",
                    "SQL pool unavailable during startup",
                    "Connect an available pool before starting the application.",
                ));
            }
            if let Some(migrations) = migrations.as_ref()
                && db.migrate(migrations).await.is_err()
            {
                db.close().await;
                return Err(Error::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "RUSTIFY_SQL_003",
                    "SQL migration failed",
                    "Check migration files and database access before restarting.",
                ));
            }
            Ok(())
        }
    });
    plugin.add_application_hook(ApplicationHook::OnClose, move |_| {
        let db = db.clone();
        async move {
            db.close().await;
            Ok(())
        }
    });
    Ok(())
}

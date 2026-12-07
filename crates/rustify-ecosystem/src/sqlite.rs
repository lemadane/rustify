//! SQLx SQLite pools with migrations before readiness and explicit shutdown.
use rustify_core::{ApplicationHook, Plugin, Result};
use sqlx::{
    SqlitePool,
    migrate::Migrator,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::sync::{Arc, Mutex};
use tokio::sync::Mutex as AsyncMutex;

pub use sqlx;

#[derive(Default)]
struct State {
    pool: Option<SqlitePool>,
    ready: bool,
    closed: bool,
}
struct Inner {
    options: SqliteConnectOptions,
    pool_options: SqlitePoolOptions,
    migrations: Option<Migrator>,
    state: Mutex<State>,
    lifecycle: AsyncMutex<()>,
}

/// A single-use managed database. Clones share pool, readiness, and close state.
#[derive(Clone)]
pub struct Sqlite(Arc<Inner>);
impl Sqlite {
    /// Construction performs no I/O. SQLx options control paths, pool bounds,
    /// busy/acquire deadlines, pragmas, and whether the file may be created.
    pub fn new(
        options: SqliteConnectOptions,
        pool_options: SqlitePoolOptions,
        migrations: Option<Migrator>,
    ) -> Self {
        Self(Arc::new(Inner {
            options,
            pool_options,
            migrations,
            state: Mutex::default(),
            lifecycle: AsyncMutex::new(()),
        }))
    }
    /// Connect and apply/validate migrations. Idempotent after successful startup.
    /// A failed or cancelled attempt must be closed; it is never retried implicitly.
    pub async fn start(&self) -> Result<()> {
        let _gate = self.0.lifecycle.lock().await;
        let pool = {
            let mut state = self.0.state.lock().expect("database state poisoned");
            if state.closed {
                return Err(unavailable());
            }
            if state.ready {
                return Ok(());
            }
            if state.pool.is_some() {
                return Err(unavailable());
            }
            let pool = self
                .0
                .pool_options
                .clone()
                .connect_lazy_with(self.0.options.clone());
            state.pool = Some(pool.clone());
            pool
        };
        let result = async {
            let connection = pool.acquire().await.map_err(|_| unavailable())?;
            drop(connection);
            if let Some(migrations) = &self.0.migrations {
                migrations.run(&pool).await.map_err(|_| {
                    super::error(
                        "RUSTIFY_MIGRATION_001",
                        "SQLite migration validation or execution failed",
                    )
                })?;
            }
            Ok(())
        }
        .await;
        if result.is_ok() {
            self.0.state.lock().expect("database state poisoned").ready = true;
        } else {
            self.0.state.lock().expect("database state poisoned").closed = true;
            pool.close().await;
        }
        result
    }
    /// Available only after migrations complete. Raw pool clones are closed too.
    pub fn pool(&self) -> Result<SqlitePool> {
        let state = self.0.state.lock().expect("database state poisoned");
        if !state.ready || state.closed {
            return Err(unavailable());
        }
        state.pool.clone().ok_or_else(unavailable)
    }
    /// Reject new acquisitions and wait for checked-out connections to return.
    /// The application shutdown budget bounds this wait when installed as a hook.
    pub async fn close(&self) {
        let _gate = self.0.lifecycle.lock().await;
        let pool = {
            let mut state = self.0.state.lock().expect("database state poisoned");
            state.closed = true;
            state.ready = false;
            state.pool.clone()
        };
        if let Some(pool) = pool {
            pool.close().await;
        }
    }
}
fn unavailable() -> rustify_core::Error {
    super::error(
        "RUSTIFY_SQLITE_001",
        "SQLite is unavailable or has not completed startup",
    )
}
/// Install once per scope ancestry. Put dependent job scopes underneath this scope
/// so workers finish before the database close hook runs.
pub fn sqlite(plugin: &mut Plugin<'_>, database: Sqlite) -> Result<()> {
    if plugin.state::<Sqlite>().is_some() {
        return Err(super::error(
            "RUSTIFY_SQLITE_001",
            "SQLite already installed in this scope ancestry",
        ));
    }
    plugin.decorate(database.clone());
    let startup = database.clone();
    plugin.add_application_hook(ApplicationHook::OnReady, move |_| {
        let database = startup.clone();
        async move { database.start().await }
    });
    plugin.add_application_hook(ApplicationHook::OnClose, move |_| {
        let database = database.clone();
        async move {
            database.close().await;
            Ok(())
        }
    });
    Ok(())
}

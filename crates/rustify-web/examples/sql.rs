//! Run: cargo run -p rustify-web --example sql --features sql
use rustify_web::{
    prelude::*,
    sql::{self, Sql, SqlInsert, SqlRow, sql},
};
#[derive(SqlInsert)]
struct NewNote {
    title: String,
}
#[derive(SqlRow, serde::Serialize)]
struct Note {
    id: i64,
    title: String,
}
#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let db = Sql::connect("sqlite::memory:").await?;
    sql!(
        db,
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, title TEXT NOT NULL)"
    )
    .execute()
    .await?;
    db.insert(
        "notes",
        &NewNote {
            title: "Bound SQL, native Rust".into(),
        },
    )
    .await?;
    let mut app = Rustify::new();
    app.register_with(PluginOptions::new("database"), |plugin| {
        sql::install(plugin, db, None)?;
        plugin.get("/notes", async |request, reply| {
            let db = request
                .state::<Sql>()
                .ok_or_else(|| Error::internal("Database unavailable"))?;
            let notes = sql!(db, "SELECT id, title FROM notes ORDER BY id")
                .fetch_all_as::<Note>()
                .await
                .map_err(|_| Error::internal("Database query failed"))?;
            reply.json(notes)
        })?;
        Ok(())
    })?;
    app.listen("127.0.0.1:3000").await?;
    Ok(())
}

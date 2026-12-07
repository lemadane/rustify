//! Explicit database tooling. Database text/errors/URLs are never printed on failure.
use crate::{Result, cli_error};
use rustify_sql::{
    Dialect, Sql, sql,
    sqlx::{self, Column, Executor, Row, SqlSafeStr, Statement, TypeInfo},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io::Read, path::Path};
fn failed() -> rustify_core::Error {
    rustify_core::Error::new(
        rustify_core::StatusCode::BAD_REQUEST,
        "RUSTIFY_SQL_CLI_001",
        "Database operation failed",
        "Check database access, enabled driver, SQL types and syntax. Credentials and database error details are withheld.",
    )
}
pub fn run(args: &[String]) -> Result<Value> {
    let command = args
        .first()
        .ok_or_else(|| cli_error("SQL command required"))?;
    if ![
        "validate", "schema", "explain", "generate", "lint", "migrate",
    ]
    .contains(&command.as_str())
    {
        return Err(cli_error("Unknown SQL command"));
    }
    let mut flags = BTreeMap::new();
    let mut iter = args[1..].iter();
    while let Some(flag) = iter.next() {
        if flag == "--json" {
            continue;
        }
        let allowed = match command.as_str() {
            "validate" | "explain" | "lint" => "--file",
            "generate" => "--table",
            "migrate" => "--dir",
            _ => "",
        };
        if flag != allowed || flags.contains_key(flag.as_str()) {
            return Err(cli_error("Invalid or duplicate SQL argument"));
        }
        flags.insert(
            flag.as_str(),
            iter.next()
                .ok_or_else(|| cli_error("SQL argument requires a value"))?
                .as_str(),
        );
    }
    let required = |flag| {
        flags
            .get(flag)
            .copied()
            .ok_or_else(|| cli_error(format!("SQL command requires {flag}")))
    };
    let mut source = if ["validate", "explain", "lint"].contains(&command.as_str()) {
        let mut source = String::new();
        std::fs::File::open(required("--file")?)
            .map_err(|_| cli_error("Cannot open SQL file"))?
            .take(1_048_577)
            .read_to_string(&mut source)
            .map_err(|_| cli_error("SQL file must be UTF-8"))?;
        if source.len() > 1_048_576 || source.trim().is_empty() {
            return Err(cli_error("SQL file must contain 1 byte to 1 MiB"));
        }
        source
    } else {
        String::new()
    };
    if command == "lint" {
        // Deliberately lexical advice, not SQL validation or a safety decision.
        let upper = source.to_uppercase();
        let mut warnings = Vec::new();
        if upper.contains("SELECT *") {
            warnings.push("RUSTIFY_SQL_LINT_001: consider explicit columns");
        }
        if (upper.contains("DELETE ") || upper.contains("UPDATE ")) && !upper.contains("WHERE ") {
            warnings.push("RUSTIFY_SQL_LINT_002: possible unbounded write");
        }
        return Ok(
            json!({"analysis":"lexical heuristics only; comments and strings can produce false positives", "warnings":warnings}),
        );
    }
    if command == "validate" || command == "explain" {
        source = source.trim().trim_end_matches(';').trim().to_owned();
        if source.contains(';') || source.is_empty() {
            return Err(cli_error(
                "SQL tooling accepts one statement; embedded semicolons are unsupported",
            ));
        }
    }
    if command == "explain" {
        let first = source
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_uppercase();
        if !["SELECT", "WITH", "INSERT", "UPDATE", "DELETE"].contains(&first.as_str()) {
            return Err(cli_error(
                "EXPLAIN accepts SELECT/WITH/INSERT/UPDATE/DELETE, without ANALYZE",
            ));
        }
    }
    let table = if command == "generate" {
        Some(required("--table")?.to_owned())
    } else {
        None
    };
    let dir = if command == "migrate" {
        Some(required("--dir")?.to_owned())
    } else {
        None
    };
    let url =
        std::env::var("RUSTIFY_DATABASE_URL").map_err(|_| cli_error("Set RUSTIFY_DATABASE_URL"))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| failed())?;
    runtime.block_on(async {
        let db = Sql::connect(&url).await.map_err(|_| failed())?;
        let result = async {
            match command.as_str() {
                "migrate" => {
                    let migrations = rustify_sql::Migrator::new(Path::new(dir.as_ref().unwrap())).await.map_err(|_| failed())?;
                    db.migrate(&migrations).await.map_err(|_| failed())?;
                    Ok(json!({"migrations":"applied and checksums validated"}))
                }
                "validate" => {
                    let description = db.pool().prepare(sqlx::AssertSqlSafe(source.as_str()).into_sql_str()).await.map_err(|_| failed())?;
                    let columns: Vec<_> = description.columns().iter().map(|c| json!({"name":c.name(), "type":c.type_info().name()})).collect();
                    Ok(json!({"valid":true, "validation":"database prepare; statement not executed", "columns":columns}))
                }
                "schema" => schema(&db).await,
                "generate" => {
                    // Fetch zero rows to obtain portable column descriptions through prepare.
                    let name = table.as_ref().unwrap();
                    let quote = if db.dialect() == Dialect::MySql { '`' } else { '"' };
                    if name.is_empty() || name.contains('\0') { return Err(cli_error("Invalid table name")); }
                    let statement = format!("SELECT * FROM {quote}{}{quote} LIMIT 0", name.replace(quote, &format!("{quote}{quote}")));
                    let description = db.pool().prepare(sqlx::AssertSqlSafe(statement.as_str()).into_sql_str()).await.map_err(|_| failed())?;
                    let mut code = String::from("#[derive(rustify_sql::SqlRow)]\npub struct GeneratedRow {\n");
                    for (i, column) in description.columns().iter().enumerate() {
                        use sqlx::any::AnyTypeInfoKind as K;
                        let ty = match column.type_info().kind() { K::Bool => "bool", K::SmallInt | K::Integer | K::BigInt => "i64", K::Real => "f32", K::Double => "f64", K::Text => "String", K::Blob => "Vec<u8>", _ => return Err(cli_error("Column type is outside the portable SQL type set")) };
                        let ty = format!("Option<{ty}>");
                        code.push_str(&format!("    #[sql(rename = {:?})]\n    pub field_{i}: {ty},\n", column.name()));
                    }
                    code.push_str("}\n"); Ok(json!({"rust":code,"note":"Review field names and nullability before use; prepared metadata does not expose nullability; fields use Option."}))
                }
                "explain" => {
                    let prefix = if db.dialect() == Dialect::Sqlite { "EXPLAIN QUERY PLAN " } else { "EXPLAIN " };
                    let statement = format!("{prefix}{source}");
                    let rows = sqlx::query(sqlx::AssertSqlSafe(statement.as_str())).fetch_all(db.pool()).await.map_err(|_| failed())?;
                    let mut output = Vec::new();
                    for row in rows {
                        let mut object = serde_json::Map::new();
                        for col in row.columns() {
                            use sqlx::any::AnyTypeInfoKind as K;
                            let value = match col.type_info().kind() {
                                K::Null => Value::Null,
                                K::Text => json!(row.try_get::<Option<String>, _>(col.ordinal()).map_err(|_| failed())?),
                                K::SmallInt | K::Integer | K::BigInt => json!(row.try_get::<Option<i64>, _>(col.ordinal()).map_err(|_| failed())?),
                                K::Real | K::Double => json!(row.try_get::<Option<f64>, _>(col.ordinal()).map_err(|_| failed())?),
                                K::Bool => json!(row.try_get::<Option<bool>, _>(col.ordinal()).map_err(|_| failed())?),
                                _ => return Err(cli_error("Plan contains unsupported portable types")),
                            }; object.insert(col.name().into(), value);
                        } output.push(Value::Object(object));
                    }
                    Ok(json!({"plan":output,"analyze":false}))
                }
                _ => unreachable!(),
            }
        }.await;
        db.close().await; result
    })
}
async fn schema(db: &Sql) -> Result<Value> {
    let rows = match db.dialect() {
        Dialect::Sqlite => sql!(db, "SELECT m.name AS table_name, p.name AS column_name, p.type AS data_type FROM sqlite_schema m JOIN pragma_table_info(m.name) p WHERE m.type = 'table' ORDER BY m.name, p.cid LIMIT 10001").fetch_all().await,
        Dialect::Postgres => sql!(db, "SELECT table_name, column_name, data_type FROM information_schema.columns WHERE table_schema = current_schema() ORDER BY table_name, ordinal_position LIMIT 10001").fetch_all().await,
        Dialect::MySql => sql!(db, "SELECT TABLE_NAME AS table_name, COLUMN_NAME AS column_name, DATA_TYPE AS data_type FROM information_schema.columns WHERE table_schema = DATABASE() ORDER BY table_name, ordinal_position LIMIT 10001").fetch_all().await,
    }.map_err(|_| failed())?;
    if rows.len() > 10000 {
        return Err(cli_error("Schema exceeds 10,000 column limit"));
    }
    let columns: std::result::Result<Vec<_>, sqlx::Error> = rows.into_iter().map(|r| Ok(json!({"table":r.try_get::<String,_>("table_name")?, "column":r.try_get::<String,_>("column_name")?, "type":r.try_get::<String,_>("data_type")?}))).collect();
    Ok(json!({"columns":columns.map_err(|_| failed())?}))
}

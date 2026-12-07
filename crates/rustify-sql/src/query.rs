use crate::{Dialect, Fragment, Parameter, Result, Sql, SqlInsert, SqlUpdate, identifier, invalid};
use sqlx::{
    AnyConnection, AnyPool,
    any::{AnyQueryResult, AnyRow},
};

/// Decode the portable owned value set, including integer-backed booleans.
pub trait SqlValue: Sized {
    fn read_column(row: &AnyRow, name: &str) -> Result<Self>;
}
macro_rules! value {
    ($($ty:ty),* $(,)?) => { $(impl SqlValue for $ty {
        fn read_column(row: &AnyRow, name: &str) -> Result<Self> {
            sqlx::Row::try_get(row, name)
        }
    })* };
}
value!(i16, i32, i64, f32, f64, String, Vec<u8>);
impl SqlValue for bool {
    fn read_column(row: &AnyRow, name: &str) -> Result<Self> {
        use sqlx::{Row, ValueRef, any::AnyTypeInfoKind};
        let raw = row.try_get_raw(name)?;
        match raw.type_info().kind() {
            AnyTypeInfoKind::SmallInt | AnyTypeInfoKind::Integer | AnyTypeInfoKind::BigInt => {
                match row.try_get::<i64, _>(name)? {
                    0 => Ok(false),
                    1 => Ok(true),
                    _ => Err(invalid("boolean column must contain 0 or 1")),
                }
            }
            _ => row.try_get(name),
        }
    }
}
impl<T: SqlValue> SqlValue for Option<T> {
    fn read_column(row: &AnyRow, name: &str) -> Result<Self> {
        use sqlx::{Row, ValueRef};
        if row.try_get_raw(name)?.is_null() {
            Ok(None)
        } else {
            T::read_column(row, name).map(Some)
        }
    }
}
pub trait SqlRow: Sized {
    fn from_row(row: &AnyRow) -> Result<Self>;
}
enum Executor<'a> {
    Pool(&'a AnyPool),
    Connection(&'a mut AnyConnection),
}
pub struct Query<'a> {
    executor: Executor<'a>,
    dialect: Dialect,
    fragment: Fragment,
}
impl<'a> Query<'a> {
    pub(crate) fn pool(pool: &'a AnyPool, dialect: Dialect, fragment: Fragment) -> Self {
        Self {
            executor: Executor::Pool(pool),
            dialect,
            fragment,
        }
    }
    pub(crate) fn connection(
        connection: &'a mut AnyConnection,
        dialect: Dialect,
        fragment: Fragment,
    ) -> Self {
        Self {
            executor: Executor::Connection(connection),
            dialect,
            fragment,
        }
    }
    pub async fn execute(self) -> Result<AnyQueryResult> {
        let (sql, args) = self.fragment.render(self.dialect)?;
        let query = sqlx::query_with(sqlx::AssertSqlSafe(sql.as_str()), args);
        match self.executor {
            Executor::Pool(pool) => query.execute(pool).await,
            Executor::Connection(conn) => query.execute(conn).await,
        }
    }
    pub async fn fetch_all(self) -> Result<Vec<AnyRow>> {
        let (sql, args) = self.fragment.render(self.dialect)?;
        let query = sqlx::query_with(sqlx::AssertSqlSafe(sql.as_str()), args);
        match self.executor {
            Executor::Pool(pool) => query.fetch_all(pool).await,
            Executor::Connection(conn) => query.fetch_all(conn).await,
        }
    }
    pub async fn fetch_optional(self) -> Result<Option<AnyRow>> {
        let (sql, args) = self.fragment.render(self.dialect)?;
        let query = sqlx::query_with(sqlx::AssertSqlSafe(sql.as_str()), args);
        match self.executor {
            Executor::Pool(pool) => query.fetch_optional(pool).await,
            Executor::Connection(conn) => query.fetch_optional(conn).await,
        }
    }
    pub async fn fetch_one(self) -> Result<AnyRow> {
        self.fetch_optional().await?.ok_or(sqlx::Error::RowNotFound)
    }
    pub async fn fetch_all_as<T: SqlRow>(self) -> Result<Vec<T>> {
        self.fetch_all().await?.iter().map(T::from_row).collect()
    }
    pub async fn fetch_one_as<T: SqlRow>(self) -> Result<T> {
        T::from_row(&self.fetch_one().await?)
    }
    pub async fn fetch_optional_as<T: SqlRow>(self) -> Result<Option<T>> {
        self.fetch_optional()
            .await?
            .as_ref()
            .map(T::from_row)
            .transpose()
    }
}
pub(crate) fn insert_fragment<T: SqlInsert>(table: &str, rows: &[&T]) -> Result<Fragment> {
    let columns = T::columns();
    if columns.is_empty() || rows.is_empty() {
        return Err(invalid("insert requires columns and rows"));
    }
    let mut sql = Fragment::new();
    sql.push_literal("INSERT INTO ");
    sql.push(&identifier(table));
    sql.push_literal(" (");
    for (i, col) in columns.iter().enumerate() {
        if i > 0 {
            sql.push_literal(", ");
        }
        sql.push(&identifier(col));
    }
    sql.push_literal(") VALUES ");
    for (i, row) in rows.iter().enumerate() {
        if i > 0 {
            sql.push_literal(", ");
        }
        sql.push_literal("(");
        let values = row.values();
        if values.len() != columns.len() {
            return Err(invalid("insert column/value count mismatch"));
        }
        for (j, value) in values.iter().enumerate() {
            if j > 0 {
                sql.push_literal(", ");
            }
            sql.push(value);
        }
        sql.push_literal(")");
    }
    Ok(sql)
}
pub struct Update<'a> {
    db: &'a Sql,
    fragment: Fragment,
    predicates: usize,
    valid: bool,
}
impl<'a> Update<'a> {
    pub(crate) fn new<T: SqlUpdate>(db: &'a Sql, table: &str, row: &T) -> Self {
        let mut fragment = Fragment::new();
        fragment.push_literal("UPDATE ");
        fragment.push(&identifier(table));
        fragment.push_literal(" SET ");
        let values = row.values();
        let columns = T::columns();
        for (i, (column, value)) in columns.iter().zip(&values).enumerate() {
            if i > 0 {
                fragment.push_literal(", ");
            }
            fragment.push(&identifier(column));
            fragment.push_literal(" = ");
            fragment.push(value);
        }
        Self {
            db,
            fragment,
            predicates: 0,
            valid: !columns.is_empty() && columns.len() == values.len(),
        }
    }
    pub fn where_eq<P: Parameter>(mut self, column: &str, value: P) -> Self {
        self.fragment.push_literal(if self.predicates == 0 {
            " WHERE "
        } else {
            " AND "
        });
        self.fragment.push(&identifier(column));
        self.fragment.push_literal(" = ");
        self.fragment.push(&value);
        self.predicates += 1;
        self
    }
    pub async fn execute(self) -> Result<AnyQueryResult> {
        if !self.valid || self.predicates == 0 {
            return Err(invalid(
                "update requires fields and an explicit WHERE predicate",
            ));
        }
        self.db.query(self.fragment).execute().await
    }
}

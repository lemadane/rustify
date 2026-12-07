use crate::{Dialect, Result, invalid};
use sqlx::{Arguments, any::AnyArguments};

#[derive(Clone)]
enum Value {
    Bool(Option<bool>),
    I16(Option<i16>),
    I32(Option<i32>),
    I64(Option<i64>),
    F32(Option<f32>),
    F64(Option<f64>),
    Text(Option<String>),
    Bytes(Option<Vec<u8>>),
}
#[derive(Clone)]
enum Part {
    Text(String),
    Value(Value),
    Identifier(String),
    EmptyList,
}
/// A SQL template whose interpolated values remain separate from SQL text.
#[derive(Clone, Default)]
pub struct Fragment {
    parts: Vec<Part>,
}
/// Explicit identifier interpolation; escaped for the selected backend.
#[derive(Clone)]
pub struct Identifier(String);
pub fn identifier(name: &str) -> Identifier {
    Identifier(name.into())
}
/// Supported portable bind values and trusted fragment/identifier wrappers.
pub trait Parameter {
    fn fragment(&self) -> Fragment;
}
impl<T: Parameter + ?Sized> Parameter for &T {
    fn fragment(&self) -> Fragment {
        (*self).fragment()
    }
}
impl Parameter for Fragment {
    fn fragment(&self) -> Fragment {
        self.clone()
    }
}
impl Parameter for Identifier {
    fn fragment(&self) -> Fragment {
        Fragment {
            parts: vec![Part::Identifier(self.0.clone())],
        }
    }
}
macro_rules! parameter {
    ($ty:ty, $variant:ident) => {
        impl Parameter for $ty {
            fn fragment(&self) -> Fragment {
                Some(self.clone()).fragment()
            }
        }
        impl Parameter for Option<$ty> {
            fn fragment(&self) -> Fragment {
                Fragment {
                    parts: vec![Part::Value(Value::$variant(self.clone()))],
                }
            }
        }
    };
}
parameter!(bool, Bool);
parameter!(i16, I16);
parameter!(i32, I32);
parameter!(i64, I64);
parameter!(f32, F32);
parameter!(f64, F64);
parameter!(String, Text);
parameter!(Vec<u8>, Bytes);
impl Parameter for str {
    fn fragment(&self) -> Fragment {
        self.to_owned().fragment()
    }
}
impl Parameter for Option<&str> {
    fn fragment(&self) -> Fragment {
        self.map(str::to_owned).fragment()
    }
}
impl Parameter for [u8] {
    fn fragment(&self) -> Fragment {
        self.to_vec().fragment()
    }
}
impl Fragment {
    pub fn new() -> Self {
        Self::default()
    }
    /// Literal SQL only; dynamic SQL must use the explicit Sql::raw escape hatch.
    pub fn push_literal(&mut self, text: &'static str) {
        self.parts.push(Part::Text(text.into()));
    }
    pub fn push<P: Parameter + ?Sized>(&mut self, parameter: &P) {
        self.parts.extend(parameter.fragment().parts);
    }
    pub fn push_list<'a, P: Parameter + 'a>(&mut self, values: impl IntoIterator<Item = &'a P>) {
        let mut empty = true;
        for value in values {
            if !empty {
                self.push_literal(", ");
            }
            self.push(value);
            empty = false;
        }
        if empty {
            self.parts.push(Part::EmptyList);
        }
    }
    pub(crate) fn native(sql: &str) -> Self {
        Self {
            parts: vec![Part::Text(sql.into())],
        }
    }
    pub(crate) fn render(self, dialect: Dialect) -> Result<(String, AnyArguments)> {
        let mut sql = String::new();
        let mut args = AnyArguments::default();
        for part in self.parts {
            match part {
                Part::Text(text) => sql.push_str(&text),
                Part::Identifier(name) => {
                    if name.is_empty() || name.contains('\0') {
                        return Err(invalid("invalid identifier"));
                    }
                    let quote = if dialect == Dialect::MySql { '`' } else { '"' };
                    sql.push(quote);
                    sql.push_str(&name.replace(quote, &format!("{quote}{quote}")));
                    sql.push(quote);
                }
                Part::EmptyList => {
                    return Err(invalid(
                        "empty SQL list; handle it explicitly before querying",
                    ));
                }
                Part::Value(value) => {
                    let result = match value {
                        // MySQL reports a bound bool as TINYINT, which SQLx Any cannot
                        // decode. Signed INTEGER preserves 0/1 and portable result metadata.
                        Value::Bool(v) if dialect == Dialect::MySql => args.add(v.map(i32::from)),
                        Value::Bool(v) => args.add(v),
                        Value::I16(v) => args.add(v),
                        Value::I32(v) => args.add(v),
                        Value::I64(v) => args.add(v),
                        Value::F32(v) => args.add(v),
                        Value::F64(v) => args.add(v),
                        Value::Text(v) => args.add(v),
                        Value::Bytes(v) => args.add(v),
                    };
                    result.map_err(sqlx::Error::Encode)?;
                    if args.len() > dialect.parameter_limit() {
                        return Err(invalid("SQL parameter limit exceeded"));
                    }
                    if dialect == Dialect::Postgres {
                        sql.push_str(&format!("${}", args.len()));
                    } else {
                        sql.push('?');
                    }
                }
            }
        }
        Ok((sql, args))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragments_renumber_values_and_quote_backend_identifiers() {
        let mut nested = Fragment::new();
        nested.push_literal("x = ");
        nested.push(&7_i64);
        let mut query = Fragment::new();
        query.push(&"hostile'); --");
        query.push_literal(" AND ");
        query.push(&nested);
        let (sql, arguments) = query.clone().render(Dialect::Postgres).unwrap();
        assert_eq!(sql, "$1 AND x = $2");
        assert_eq!(arguments.len(), 2);
        assert_eq!(query.render(Dialect::MySql).unwrap().0, "? AND x = ?");
        let mut name = Fragment::new();
        name.push(&identifier("a\"`b"));
        assert_eq!(
            name.clone().render(Dialect::Postgres).unwrap().0,
            "\"a\"\"`b\""
        );
        assert_eq!(name.render(Dialect::MySql).unwrap().0, "`a\"``b`");
    }
}

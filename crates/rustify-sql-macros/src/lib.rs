//! Compile-time template parsing and explicit database mapping derives.
use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::quote;
use syn::{
    Expr, LitStr, Token,
    parse::{Parse, ParseStream},
    parse_macro_input,
};

fn root() -> Tokens {
    use proc_macro_crate::{FoundCrate, crate_name};
    for (name, suffix) in [("rustify-sql", false), ("rustify-web", true)] {
        if let Ok(found) = crate_name(name) {
            let path = match found {
                FoundCrate::Itself => quote!(crate),
                FoundCrate::Name(name) => {
                    let ident = syn::Ident::new(&name, proc_macro2::Span::call_site());
                    quote!(::#ident)
                }
            };
            return if suffix { quote!(#path::sql) } else { path };
        }
    }
    quote!(::rustify_sql)
}
struct Input {
    db: Expr,
    template: LitStr,
}
impl Parse for Input {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let db = input.parse()?;
        input.parse::<Token![,]>()?;
        let template = input.parse()?;
        if input.peek(Token![,]) {
            input.parse::<Token![,]>()?;
        }
        Ok(Self { db, template })
    }
}
fn template(lit: &LitStr) -> syn::Result<Tokens> {
    let root = root();
    let text = lit.value();
    let b = text.as_bytes();
    let mut i = 0;
    let mut start = 0;
    let mut pushes = Vec::new();
    let err = |message| syn::Error::new(lit.span(), message);
    while i < b.len() {
        // Quoted SQL, identifiers and comments never interpolate Rust values.
        if matches!(b[i], b'\'' | b'"' | b'`' | b'[') {
            let quote = if b[i] == b'[' { b']' } else { b[i] };
            i += 1;
            loop {
                if i >= b.len() {
                    return Err(err("unterminated SQL quote"));
                }
                if b[i] == b'\\' {
                    return Err(err(
                        "backslash SQL escapes are not portable; use bound values",
                    ));
                }
                if b[i] == quote {
                    i += 1;
                    if b.get(i) == Some(&quote) {
                        i += 1;
                    } else {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        } else if b[i..].starts_with(b"--") {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if b[i..].starts_with(b"/*") {
            i += 2;
            let mut depth = 1;
            while i < b.len() && depth > 0 {
                if b[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else if b[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth != 0 {
                return Err(err("unterminated SQL comment"));
            }
        } else if b[i] == b'$' {
            let mut end = i + 1;
            while end < b.len() && (b[end].is_ascii_alphanumeric() || b[end] == b'_') {
                end += 1;
            }
            if b.get(end) == Some(&b'$') {
                let delimiter = &text[i..=end];
                let tail = &text[end + 1..];
                let close = tail
                    .find(delimiter)
                    .ok_or_else(|| err("unterminated SQL dollar quote"))?;
                i = end + 1 + close + delimiter.len();
            } else {
                return Err(err(
                    "use {name} bindings instead of native SQL placeholders",
                ));
            }
        } else if b[i] == b'?' {
            return Err(err(
                "use {name} bindings; native placeholders/operators containing ? require Sql::raw",
            ));
        } else if b[i] == b'{' {
            let literal = &text[start..i];
            pushes.push(quote!(__fragment.push_literal(#literal);));
            if b.get(i + 1) == Some(&b'{') {
                pushes.push(quote!(__fragment.push_literal("{");));
                i += 2;
                start = i;
                continue;
            }
            let end = text[i + 1..]
                .find('}')
                .map(|p| p + i + 1)
                .ok_or_else(|| err("unclosed SQL interpolation"))?;
            let name = text[i + 1..end].trim();
            let list = name.ends_with('*');
            let name = if list {
                name[..name.len() - 1].trim()
            } else {
                name
            };
            let ident: syn::Ident = syn::parse_str(name).map_err(|_| {
                err("SQL interpolation requires a Rust variable name, optionally followed by *")
            })?;
            pushes.push(if list {
                quote!(__fragment.push_list((&#ident).into_iter());)
            } else {
                quote!(__fragment.push(&#ident);)
            });
            i = end + 1;
            start = i;
        } else if b[i..].starts_with(b"}}") {
            let literal = &text[start..i];
            pushes.push(quote!(__fragment.push_literal(#literal); __fragment.push_literal("}");));
            i += 2;
            start = i;
        } else {
            i += 1;
        }
    }
    let literal = &text[start..];
    Ok(
        quote!({ let mut __fragment = #root::Fragment::new(); #(#pushes)* __fragment.push_literal(#literal); __fragment }),
    )
}
#[proc_macro]
pub fn sql(input: TokenStream) -> TokenStream {
    let Input { db, template: lit } = parse_macro_input!(input as Input);
    match template(&lit) {
        Ok(fragment) => quote!((#db).query(#fragment)).into(),
        Err(e) => e.into_compile_error().into(),
    }
}
#[proc_macro]
pub fn sql_fragment(input: TokenStream) -> TokenStream {
    let lit = parse_macro_input!(input as LitStr);
    template(&lit)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
struct FileInput {
    db: Expr,
    file: LitStr,
    names: Vec<syn::Ident>,
}
impl Parse for FileInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let db = input.parse()?;
        input.parse::<Token![,]>()?;
        let file = input.parse()?;
        let mut names = Vec::new();
        while !input.is_empty() {
            input.parse::<Token![,]>()?;
            if !input.is_empty() {
                names.push(input.parse()?);
            }
        }
        Ok(Self { db, file, names })
    }
}
#[proc_macro]
pub fn sql_file(input: TokenStream) -> TokenStream {
    let FileInput { db, file, names } = parse_macro_input!(input as FileInput);
    let result = (|| {
        let base = std::env::var("CARGO_MANIFEST_DIR")
            .map_err(|_| syn::Error::new(file.span(), "missing package directory"))?;
        let path = std::path::Path::new(&base).join(file.value());
        let text = std::fs::read_to_string(&path)
            .map_err(|e| syn::Error::new(file.span(), format!("cannot read SQL file: {e}")))?;
        let fragment = template(&LitStr::new(&text, file.span()))?;
        let path = path.to_string_lossy().to_string();
        Ok::<_, syn::Error>(
            quote!({ const _: &str = include_str!(#path); #(let _ = &#names;)* (#db).query(#fragment) }),
        )
    })();
    result.unwrap_or_else(syn::Error::into_compile_error).into()
}
fn derive(input: TokenStream, kind: &str) -> TokenStream {
    let input = parse_macro_input!(input as syn::DeriveInput);
    let result = (|| {
        let root = root();
        let name = &input.ident;
        let fields = match &input.data {
            syn::Data::Struct(s) => match &s.fields {
                syn::Fields::Named(f) => &f.named,
                _ => return Err(syn::Error::new_spanned(name, "requires named fields")),
            },
            _ => return Err(syn::Error::new_spanned(name, "requires a struct")),
        };
        if fields.is_empty() {
            return Err(syn::Error::new_spanned(name, "requires at least one field"));
        }
        let mut columns = Vec::new();
        let mut ids = Vec::new();
        let mut types = Vec::new();
        for field in fields {
            let id = field.ident.as_ref().unwrap();
            let mut column = id.to_string().trim_start_matches("r#").to_string();
            for attr in &field.attrs {
                if attr.path().is_ident("sql") {
                    attr.parse_nested_meta(|meta| {
                        if meta.path.is_ident("rename") {
                            column = meta.value()?.parse::<LitStr>()?.value();
                            Ok(())
                        } else {
                            Err(meta.error("supported attribute: rename = \"column\""))
                        }
                    })?;
                }
            }
            if columns.contains(&column) {
                return Err(syn::Error::new_spanned(id, "duplicate SQL column"));
            }
            columns.push(column);
            ids.push(id);
            types.push(&field.ty);
        }
        let mut generics = input.generics.clone();
        for ty in &types {
            let bound = if kind == "SqlRow" {
                syn::parse_quote!(#ty: #root::SqlValue)
            } else {
                syn::parse_quote!(#ty: #root::Parameter)
            };
            generics.make_where_clause().predicates.push(bound);
        }
        let (imp, ty, wh) = generics.split_for_impl();
        if kind == "SqlRow" {
            Ok(
                quote!(impl #imp #root::SqlRow for #name #ty #wh { fn from_row(row: &#root::AnyRow) -> #root::Result<Self> { Ok(Self { #(#ids: #root::SqlValue::read_column(row, #columns)?,)* }) } }),
            )
        } else {
            let trait_name = syn::Ident::new(kind, name.span());
            Ok(quote!(impl #imp #root::#trait_name for #name #ty #wh {
                fn columns() -> &'static [&'static str] { &[#(#columns),*] }
                fn values(&self) -> Vec<#root::Fragment> { vec![#(#root::Parameter::fragment(&self.#ids)),*] }
            }))
        }
    })();
    result.unwrap_or_else(syn::Error::into_compile_error).into()
}
#[proc_macro_derive(SqlRow, attributes(sql))]
pub fn row(input: TokenStream) -> TokenStream {
    derive(input, "SqlRow")
}
#[proc_macro_derive(SqlInsert, attributes(sql))]
pub fn insert(input: TokenStream) -> TokenStream {
    derive(input, "SqlInsert")
}
#[proc_macro_derive(SqlUpdate, attributes(sql))]
pub fn update(input: TokenStream) -> TokenStream {
    derive(input, "SqlUpdate")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lexical_boundaries_and_invalid_templates() {
        for text in [
            "SELECT {x}",
            "SELECT {ids*}",
            "SELECT '{x}', \"{y}\" -- {z}\n",
            "SELECT $$ {unused} $$, $tag$ {ignored} $tag$",
            "SELECT /* nested /* {ignored} */ */ {x}",
            "SELECT '{{literal}}'",
        ] {
            assert!(
                template(&LitStr::new(text, proc_macro2::Span::call_site())).is_ok(),
                "{text}"
            );
        }
        for text in [
            "SELECT {",
            "SELECT {x + 1}",
            "SELECT ?",
            "SELECT $1",
            "SELECT 'unterminated",
            "SELECT /* open",
            "SELECT $tag$ open",
            "SELECT 'back\\slash'",
        ] {
            assert!(
                template(&LitStr::new(text, proc_macro2::Span::call_site())).is_err(),
                "{text}"
            );
        }
    }
}

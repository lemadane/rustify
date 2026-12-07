use rustify_core::{Manifest, Reply, Request, Result, Route, Rustify, StatusCode};
use std::collections::HashSet;
fn manifest_error(message: impl Into<String>) -> rustify_core::Error {
    super::error("RUSTIFY_MANIFEST_001", message)
}
pub fn validate_manifest(manifest: &Manifest) -> Result<()> {
    if !matches!(manifest.manifest_version, 1..=4) {
        return Err(manifest_error("Unsupported manifest version"));
    }
    if manifest.manifest_version >= 2 {
        if manifest.scopes.is_empty() {
            return Err(manifest_error("Version 2 and later require a root scope"));
        }
        let mut sibling_names = HashSet::new();
        for (index, scope) in manifest.scopes.iter().enumerate() {
            if scope.id != index
                || scope.name.trim().is_empty()
                || (index == 0 && (scope.parent.is_some() || !scope.prefix.is_empty()))
                || (index > 0 && scope.parent.is_none_or(|parent| parent >= index))
            {
                return Err(manifest_error(
                    "Invalid scope identity, root, or parent order",
                ));
            }
            if !scope.prefix.is_empty()
                && (!scope.prefix.starts_with('/')
                    || scope.prefix.ends_with('/')
                    || scope.prefix.contains(['?', '#', '{', '}'])
                    || scope
                        .prefix
                        .chars()
                        .any(|c| c.is_whitespace() || c.is_control()))
            {
                return Err(manifest_error("Invalid static scope prefix"));
            }
            if let Some(parent) = scope.parent {
                let parent_prefix = &manifest.scopes[parent].prefix;
                if !parent_prefix.is_empty()
                    && scope.prefix != *parent_prefix
                    && !scope.prefix.starts_with(&format!("{parent_prefix}/"))
                {
                    return Err(manifest_error("Scope prefix does not extend its parent"));
                }
            }
            if !sibling_names.insert((scope.parent, &scope.name)) {
                return Err(manifest_error("Duplicate sibling plugin name"));
            }
            let mut chain = vec![index];
            let mut current = index;
            while let Some(parent) = manifest.scopes[current].parent {
                chain.push(parent);
                current = parent;
            }
            for required in &scope.required_services {
                if !chain
                    .iter()
                    .any(|ancestor| manifest.scopes[*ancestor].services.contains(required))
                {
                    return Err(manifest_error(
                        "Required service is absent from scope ancestry",
                    ));
                }
            }
            for dependency in &scope.dependencies {
                if !manifest.scopes[..index].iter().any(|candidate| {
                    candidate.name == *dependency
                        && (chain.contains(&candidate.id)
                            || candidate
                                .parent
                                .is_some_and(|parent| chain.contains(&parent)))
                }) {
                    return Err(manifest_error("Missing or invisible plugin dependency"));
                }
            }
        }
    }
    let mut app = Rustify::new();
    let mut names = HashSet::new();
    for route in &manifest.routes {
        if manifest.manifest_version >= 2 {
            let scope = manifest
                .scopes
                .get(route.scope)
                .ok_or_else(|| manifest_error("Unknown route scope"))?;
            if !scope.prefix.is_empty() && !route.path.starts_with(&format!("{}/", scope.prefix)) {
                return Err(manifest_error(
                    "Route lies outside its declared scope prefix",
                ));
            }
        }
        if route.name.is_empty() || !names.insert((&route.method, &route.path)) {
            return Err(manifest_error("Empty route name or duplicate method/path"));
        }
        let method = route
            .method
            .parse()
            .map_err(|_| manifest_error("Invalid HTTP method"))?;
        let mut registered = Route::new(method, &route.path, async |_: Request, reply: Reply| {
            reply.text("")
        });
        if let Some(schema) = &route.body_schema {
            registered = registered.body_schema(schema.clone());
        }
        if let Some(schema) = &route.response_schema {
            registered = registered.response_schema(schema.clone());
        }
        if let Some(schema) = &route.params_schema {
            registered = registered.params_schema(schema.clone());
        }
        if let Some(schema) = &route.query_schema {
            registered = registered.query_schema(schema.clone());
        }
        if let Some(schema) = &route.headers_schema {
            registered = registered.headers_schema(schema.clone());
        }
        if route.streaming_body {
            registered = registered.stream_body();
        }
        for (status, schema) in &route.response_schemas {
            registered = registered.response_schema_for(
                StatusCode::from_u16(*status)
                    .map_err(|_| manifest_error("Invalid response status"))?,
                schema.clone(),
            );
        }
        app.route(registered)?;
    }
    Ok(())
}

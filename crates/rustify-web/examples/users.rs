use rustify_web::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CreateUser {
    #[schemars(length(min = 1, max = 100))]
    name: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct User {
    id: u64,
    name: String,
}

async fn create_user(request: Request, reply: Reply) -> Result<Response> {
    let input: CreateUser = request.json()?;
    if input.name.trim().is_empty() {
        return Err(Error::bad_request("Name must not be empty"));
    }
    let counter = request
        .state::<Arc<AtomicU64>>()
        .ok_or_else(|| Error::internal("Counter service missing"))?;
    let user = User {
        id: counter.fetch_add(1, Ordering::Relaxed),
        name: input.name,
    };
    reply.status(StatusCode::CREATED).json(user)
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter("info")
        .init();
    let mut app = Rustify::new();
    app.name("User creation example")
        .decorate(Arc::new(AtomicU64::new(1)));
    app.route(
        Route::new(Method::POST, "/users", create_user)
            .name("create_user")
            .description("Create a user response (no persistence)")
            .body::<CreateUser>()
            .response_for::<User>(StatusCode::CREATED),
    )?;
    if let Some(path) = std::env::args().nth(1) {
        app.export_manifest(path)?;
        return Ok(());
    }
    app.listen("127.0.0.1:3000").await
}

use rustify_web::prelude::*;

#[derive(Clone)]
struct Greeting(&'static str);

fn public_routes(plugin: &mut Plugin<'_>) -> Result<()> {
    plugin.get("/health", async |_, reply| {
        reply.json(json!({"status": "ok"}))
    })?;
    Ok(())
}

fn protected_routes(plugin: &mut Plugin<'_>) -> Result<()> {
    plugin.require::<Greeting>();
    // Illustrates hook isolation, not a production authentication scheme.
    plugin.add_hook(Hook::PreHandler, async |request| {
        if request
            .headers()
            .get("x-demo-access")
            .is_none_or(|value| value != "allowed")
        {
            return Ok(HookOutcome::Respond(
                Reply::new()
                    .status(StatusCode::UNAUTHORIZED)
                    .text("Supply x-demo-access: allowed")?,
            ));
        }
        Ok(request.into())
    });
    plugin.on_send(async |_, mut response| {
        response
            .headers_mut()
            .insert("x-plugin", "protected".parse().expect("static value"));
        Ok(response)
    });
    plugin.get("/greeting", async |request, reply| {
        let greeting = request
            .state::<Greeting>()
            .ok_or_else(|| Error::internal("Greeting missing"))?;
        reply.json(json!({"message": greeting.0}))
    })?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter("info")
        .init();
    let mut app = Rustify::new();
    app.name("Plugin example")
        .decorate(Greeting("Hello from an inherited service"));
    app.register(public_routes)?;
    app.register_with(
        PluginOptions::new("protected").prefix("/api"),
        protected_routes,
    )?;
    app.add_application_hook(ApplicationHook::OnReady, async |_| {
        tracing::info!("Application ready");
        Ok(())
    });
    app.add_application_hook(ApplicationHook::OnClose, async |_| {
        tracing::info!("Application closed");
        Ok(())
    });
    if let Some(path) = std::env::args().nth(1) {
        app.validate()?;
        app.export_manifest(path)?;
        return Ok(());
    }
    app.listen("127.0.0.1:3000").await
}

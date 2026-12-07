//! Trusted, precompiled MiniJinja HTML templates with strict missing values.
use minijinja::{AutoEscape, Environment, UndefinedBehavior};
use rustify_core::{Plugin, Result};
use serde::Serialize;
use std::{
    io::{self, Write},
    sync::Arc,
};

#[derive(Clone)]
pub struct Templates {
    environment: Arc<Environment<'static>>,
    max_output_bytes: usize,
}
impl Templates {
    /// Sources are trusted application code, never request-provided templates.
    /// All names use HTML escaping. Explicit `safe`/autoescape overrides are trusted code.
    pub fn new(
        sources: impl IntoIterator<Item = (&'static str, &'static str)>,
        max_output_bytes: usize,
        fuel: u64,
    ) -> Result<Self> {
        if max_output_bytes == 0 || fuel == 0 {
            return Err(failure());
        }
        let mut environment = Environment::new();
        environment.set_auto_escape_callback(|_| AutoEscape::Html);
        environment.set_undefined_behavior(UndefinedBehavior::Strict);
        environment.set_fuel(Some(fuel));
        let mut names = std::collections::HashSet::new();
        for (name, source) in sources {
            if !names.insert(name) {
                return Err(failure());
            }
            environment
                .add_template(name, source)
                .map_err(|_| failure())?;
        }
        Ok(Self {
            environment: Arc::new(environment),
            max_output_bytes,
        })
    }
    /// Bounded output and VM fuel; synchronous rendering of trusted templates.
    pub fn render(&self, name: &str, context: impl Serialize) -> Result<String> {
        let mut output = LimitedOutput {
            bytes: Vec::new(),
            limit: self.max_output_bytes,
        };
        self.environment
            .get_template(name)
            .map_err(|_| failure())?
            .render_captured_to(context, &mut output)
            .map_err(|_| failure())?;
        String::from_utf8(output.bytes).map_err(|_| failure())
    }
}
struct LimitedOutput {
    bytes: Vec<u8>,
    limit: usize,
}
impl Write for LimitedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            return Err(io::Error::other("template output limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn failure() -> rustify_core::Error {
    super::error(
        "RUSTIFY_TEMPLATE_001",
        "Template compilation or rendering failed",
    )
}
pub fn templates(plugin: &mut Plugin<'_>, templates: Templates) -> Result<()> {
    if plugin.state::<Templates>().is_some() {
        return Err(failure());
    }
    plugin.decorate(templates);
    Ok(())
}

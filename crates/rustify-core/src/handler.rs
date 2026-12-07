use crate::{Reply, Request, Response, Result};
use std::{future::Future, pin::Pin};

pub type HandlerFuture = Pin<Box<dyn Future<Output = Result<Response>> + Send>>;

/// Function handlers implement this automatically; structs may implement it directly.
pub trait Handler: Send + Sync + 'static {
    fn call(&self, request: Request, reply: Reply) -> HandlerFuture;
}
impl<Function, FutureResult> Handler for Function
where
    Function: Fn(Request, Reply) -> FutureResult + Send + Sync + 'static,
    FutureResult: Future<Output = Result<Response>> + Send + 'static,
{
    fn call(&self, request: Request, reply: Reply) -> HandlerFuture {
        Box::pin(self(request, reply))
    }
}

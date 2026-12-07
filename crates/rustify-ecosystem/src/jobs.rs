//! Bounded, process-local Tokio jobs. No durability or exactly-once guarantee.
use futures_util::FutureExt;
use rustify_core::{ApplicationHook, Plugin, Result};
use serde_json::Value;
use std::{
    future::Future,
    panic::AssertUnwindSafe,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

type Handler = Arc<dyn Fn(Value) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync>;
#[derive(Clone, Debug)]
pub struct JobConfig {
    pub capacity: usize,
    pub max_payload_bytes: usize,
    /// Total attempts, including the first call.
    pub max_attempts: u32,
    pub retry_delay: Duration,
    pub attempt_timeout: Duration,
    pub shutdown_timeout: Duration,
}
impl Default for JobConfig {
    fn default() -> Self {
        Self {
            capacity: 128,
            max_payload_bytes: 16 * 1024,
            max_attempts: 3,
            retry_delay: Duration::from_secs(1),
            attempt_timeout: Duration::from_secs(30),
            shutdown_timeout: Duration::from_secs(5),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobStatus {
    Completed,
    Failed,
    TimedOut,
    Panicked,
    Cancelled,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobOutcome {
    pub status: JobStatus,
    pub attempts: u32,
}
/// Dropping a ticket does not cancel its job. Outcomes are not stored in a history.
pub struct JobTicket(oneshot::Receiver<JobOutcome>);
impl JobTicket {
    pub async fn outcome(self) -> JobOutcome {
        self.0.await.unwrap_or(JobOutcome {
            status: JobStatus::Cancelled,
            attempts: 0,
        })
    }
}
struct Job {
    payload: Value,
    attempts: u32,
    completion: Option<oneshot::Sender<JobOutcome>>,
}
impl Job {
    fn finish(&mut self, status: JobStatus) {
        if let Some(sender) = self.completion.take() {
            let _ = sender.send(JobOutcome {
                status,
                attempts: self.attempts,
            });
        }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.finish(JobStatus::Cancelled);
    }
}
struct Worker(JoinHandle<()>);
impl Drop for Worker {
    fn drop(&mut self) {
        self.0.abort();
    }
}
struct State {
    sender: Option<mpsc::Sender<Job>>,
    receiver: Option<mpsc::Receiver<Job>>,
    worker: Option<Worker>,
    closed: bool,
}
struct Inner {
    state: Mutex<State>,
    closing: tokio::sync::Mutex<()>,
    config: JobConfig,
    handler: Handler,
}
#[derive(Clone)]
pub struct Jobs(Arc<Inner>);
impl Jobs {
    /// One worker processes FIFO jobs, including retries, before the next job.
    pub fn new<F, Fut>(config: JobConfig, handler: F) -> Result<Self>
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let now = std::time::Instant::now();
        if config.capacity == 0
            || config.capacity > tokio::sync::Semaphore::MAX_PERMITS
            || config.max_payload_bytes == 0
            || config.max_attempts == 0
            || config.attempt_timeout.is_zero()
            || config.shutdown_timeout.is_zero()
            || [
                config.retry_delay,
                config.attempt_timeout,
                config.shutdown_timeout,
            ]
            .iter()
            .any(|duration| now.checked_add(*duration).is_none())
        {
            return Err(failure("Invalid job configuration"));
        }
        let (sender, receiver) = mpsc::channel(config.capacity);
        Ok(Self(Arc::new(Inner {
            closing: tokio::sync::Mutex::new(()),
            state: Mutex::new(State {
                sender: Some(sender),
                receiver: Some(receiver),
                worker: None,
                closed: false,
            }),
            config,
            handler: Arc::new(move |value| Box::pin(handler(value))),
        })))
    }
    /// Explicit startup for injection tests; installed plugins start on OnReady.
    pub fn start(&self) -> Result<()> {
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| failure("Jobs require a Tokio runtime"))?;
        let mut state = self.0.state.lock().expect("jobs poisoned");
        if state.closed {
            return Err(failure("Job queue is closed"));
        }
        if state.worker.is_some() {
            return Ok(());
        }
        let receiver = state
            .receiver
            .take()
            .ok_or_else(|| failure("Job queue cannot restart"))?;
        let handler = self.0.handler.clone();
        let config = self.0.config.clone();
        state.worker = Some(Worker(runtime.spawn(run(receiver, handler, config))));
        Ok(())
    }
    /// Nonblocking submission: full/unstarted/closed queues return 503.
    /// Accepted work may be lost on process exit; use idempotent handlers.
    pub fn submit(&self, payload: Value) -> Result<JobTicket> {
        // Serialization enforces the logical JSON byte limit. Caller owns input allocation.
        if serde_json::to_vec(&payload)
            .map_err(|_| failure("Invalid job payload"))?
            .len()
            > self.0.config.max_payload_bytes
        {
            return Err(failure("Job payload exceeds its limit"));
        }
        let state = self.0.state.lock().expect("jobs poisoned");
        if state.closed || state.worker.is_none() {
            return Err(failure("Job queue is not running"));
        }
        let (sender, receiver) = oneshot::channel();
        state
            .sender
            .as_ref()
            .ok_or_else(|| failure("Job queue is closed"))?
            .try_send(Job {
                payload,
                attempts: 0,
                completion: Some(sender),
            })
            .map_err(|_| failure("Job queue is full or unavailable"))?;
        Ok(JobTicket(receiver))
    }
    /// Stop admission, drain with retries, then abort and join at the deadline.
    /// Cancelling this close future still aborts the owned worker on drop.
    pub async fn close(&self) -> Result<()> {
        let _closing = self.0.closing.lock().await;
        let worker = {
            let mut state = self.0.state.lock().expect("jobs poisoned");
            state.closed = true;
            state.sender.take();
            state.receiver.take();
            state.worker.take()
        };
        if let Some(mut worker) = worker {
            match tokio::time::timeout(self.0.config.shutdown_timeout, &mut worker.0).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => return Err(failure("Job worker terminated unexpectedly")),
                Err(_) => {
                    worker.0.abort();
                    let _ = (&mut worker.0).await;
                    return Err(failure(
                        "Job shutdown deadline exceeded; remaining jobs cancelled",
                    ));
                }
            }
        }
        Ok(())
    }
}
async fn run(mut receiver: mpsc::Receiver<Job>, handler: Handler, config: JobConfig) {
    while let Some(mut job) = receiver.recv().await {
        loop {
            job.attempts += 1;
            // Includes panics during callback construction as well as future polling.
            let attempt =
                AssertUnwindSafe(async { handler(job.payload.clone()).await }).catch_unwind();
            let status = match tokio::time::timeout(config.attempt_timeout, attempt).await {
                Ok(Ok(Ok(()))) => JobStatus::Completed,
                Ok(Ok(Err(_))) => JobStatus::Failed,
                Ok(Err(_)) => JobStatus::Panicked,
                Err(_) => JobStatus::TimedOut,
            };
            if status == JobStatus::Completed || job.attempts == config.max_attempts {
                job.finish(status);
                break;
            }
            tokio::time::sleep(config.retry_delay).await;
        }
    }
}
fn failure(message: &'static str) -> rustify_core::Error {
    super::error("RUSTIFY_JOB_001", message)
}
pub fn jobs(plugin: &mut Plugin<'_>, queue: Jobs) -> Result<()> {
    if plugin.state::<Jobs>().is_some() {
        return Err(failure("Jobs already installed in this scope ancestry"));
    }
    plugin.decorate(queue.clone());
    let startup = queue.clone();
    plugin.add_application_hook(ApplicationHook::OnReady, move |_| {
        let queue = startup.clone();
        async move { queue.start() }
    });
    plugin.add_application_hook(ApplicationHook::OnClose, move |_| {
        let queue = queue.clone();
        async move { queue.close().await }
    });
    Ok(())
}

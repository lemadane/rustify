#![cfg(feature = "jobs")]
use rustify_core::Error;
use rustify_ecosystem::jobs::*;
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
fn config() -> JobConfig {
    JobConfig {
        capacity: 1,
        max_payload_bytes: 20,
        max_attempts: 2,
        retry_delay: Duration::from_millis(1),
        attempt_timeout: Duration::from_millis(10),
        shutdown_timeout: Duration::from_millis(50),
    }
}
#[tokio::test(start_paused = true)]
async fn jobs_retry_and_report_terminal_failures_without_stopping_worker() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let seen = attempts.clone();
    let queue = Jobs::new(config(), move |value| {
        let seen = seen.clone();
        async move {
            match value.as_str().unwrap() {
                "retry" if seen.fetch_add(1, Ordering::SeqCst) == 0 => {
                    Err(Error::internal("retry"))
                }
                "fail" => Err(Error::internal("failed")),
                "panic" => panic!("test panic"),
                "timeout" => std::future::pending().await,
                _ => Ok(()),
            }
        }
    })
    .unwrap();
    assert!(queue.submit(json!("retry")).is_err());
    queue.start().unwrap();
    let outcome = queue.submit(json!("retry")).unwrap().outcome().await;
    assert_eq!(
        outcome,
        JobOutcome {
            status: JobStatus::Completed,
            attempts: 2
        }
    );
    for (value, status) in [
        ("fail", JobStatus::Failed),
        ("panic", JobStatus::Panicked),
        ("timeout", JobStatus::TimedOut),
    ] {
        assert_eq!(
            queue.submit(json!(value)).unwrap().outcome().await,
            JobOutcome {
                status,
                attempts: 2
            }
        );
    }
    assert_eq!(
        queue.submit(json!("ok")).unwrap().outcome().await.status,
        JobStatus::Completed
    );
    queue.close().await.unwrap();
    assert!(queue.submit(json!("ok")).is_err());
    assert!(queue.start().is_err());
}
#[tokio::test(start_paused = true)]
async fn jobs_bound_admission_drain_and_cancel_inflight_and_queued_work() {
    let config = JobConfig {
        attempt_timeout: Duration::from_secs(10),
        ..config()
    };
    let (started_tx, mut started_rx) = tokio::sync::mpsc::unbounded_channel();
    let queue = Jobs::new(config, move |_| {
        let tx = started_tx.clone();
        async move {
            tx.send(()).unwrap();
            std::future::pending().await
        }
    })
    .unwrap();
    queue.start().unwrap();
    assert!(
        queue
            .submit(json!("this payload exceeds twenty bytes"))
            .is_err()
    );
    let running = queue.submit(json!(null)).unwrap();
    started_rx.recv().await.unwrap();
    let queued = queue.submit(json!(null)).unwrap();
    assert!(queue.submit(json!(null)).is_err());
    assert!(queue.close().await.is_err());
    assert_eq!(
        running.outcome().await,
        JobOutcome {
            status: JobStatus::Cancelled,
            attempts: 1
        }
    );
    assert_eq!(
        queued.outcome().await,
        JobOutcome {
            status: JobStatus::Cancelled,
            attempts: 0
        }
    );
}
#[tokio::test(start_paused = true)]
async fn job_owner_drop_cancels_worker_and_graceful_close_drains() {
    let queue = Jobs::new(config(), |_| async {
        tokio::time::sleep(Duration::from_millis(2)).await;
        Ok(())
    })
    .unwrap();
    queue.start().unwrap();
    let ticket = queue.submit(json!(null)).unwrap();
    queue.close().await.unwrap();
    assert_eq!(ticket.outcome().await.status, JobStatus::Completed);
    let queue = Jobs::new(config(), |_| async { std::future::pending().await }).unwrap();
    queue.start().unwrap();
    let ticket = queue.submit(json!(null)).unwrap();
    drop(queue);
    assert_eq!(ticket.outcome().await.status, JobStatus::Cancelled);
}

#[tokio::test(start_paused = true)]
async fn cancelling_close_aborts_worker_and_callback_construction_panics_are_contained() {
    let queue = Jobs::new(config(), |value| {
        if value == json!("panic") {
            panic!("construction panic");
        }
        async { std::future::pending().await }
    })
    .unwrap();
    queue.start().unwrap();
    assert_eq!(
        queue.submit(json!("panic")).unwrap().outcome().await.status,
        JobStatus::Panicked
    );
    let ticket = queue.submit(json!(null)).unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(1), queue.close())
            .await
            .is_err()
    );
    assert_eq!(ticket.outcome().await.status, JobStatus::Cancelled);
}

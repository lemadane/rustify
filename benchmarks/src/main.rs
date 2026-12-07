use rustify_web::prelude::*;
use serde::Deserialize;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::Mutex;

#[derive(Deserialize)]
struct Item {
    quantity: u32,
    unit_cents: u32,
}
#[derive(Deserialize)]
struct Invoice {
    items: Vec<Item>,
}
fn total(invoice: Invoice) -> Result<i64> {
    if invoice.items.len() > 100 {
        return Err(Error::bad_request("Too many items"));
    }
    invoice.items.into_iter().try_fold(0_i64, |sum, item| {
        i64::from(item.quantity)
            .checked_mul(i64::from(item.unit_cents))
            .and_then(|product| sum.checked_add(product))
            .ok_or_else(|| Error::bad_request("Total overflow"))
    })
}
fn db_error(_: tokio_postgres::Error) -> Error {
    Error::internal("Benchmark database failure")
}

#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let database = std::env::var("RUSTIFY_BENCH_DATABASE")?;
    let mut clients = Vec::new();
    for _ in 0..16 {
        let (client, connection) =
            tokio_postgres::connect(&database, tokio_postgres::NoTls).await?;
        tokio::spawn(async move {
            if let Err(error) = connection.await {
                eprintln!("{error}");
            }
        });
        clients.push(Mutex::new(client));
    }
    // The runner creates a disposable database exclusively for this workload.
    clients[0]
        .lock()
        .await
        .batch_execute(
            "CREATE TABLE IF NOT EXISTS invoices (id BIGSERIAL PRIMARY KEY, total BIGINT NOT NULL)",
        )
        .await?;
    let clients = Arc::new(clients);
    let next = Arc::new(AtomicUsize::new(0));
    let mut app = Rustify::new();
    app.post("/json", async |request, reply| {
        let total = total(request.json::<Invoice>()?)?;
        reply.json(json!({"total_cents": total, "items_processed": 3}))
    })?;
    app.post("/crud", move |request, reply| {
        let clients = clients.clone();
        let slot = next.fetch_add(1, Ordering::Relaxed) % clients.len();
        async move {
            let total = total(request.json::<Invoice>()?)?;
            let mut client = clients[slot].lock().await;
            let tx = client.transaction().await.map_err(db_error)?;
            let id: i64 = tx
                .query_one(
                    "INSERT INTO invoices(total) VALUES ($1) RETURNING id",
                    &[&total],
                )
                .await
                .map_err(db_error)?
                .get(0);
            let stored: i64 = tx
                .query_one("SELECT total FROM invoices WHERE id=$1", &[&id])
                .await
                .map_err(db_error)?
                .get(0);
            tx.execute(
                "UPDATE invoices SET total=$1 WHERE id=$2",
                &[&(stored + 1), &id],
            )
            .await
            .map_err(db_error)?;
            tx.execute("DELETE FROM invoices WHERE id=$1", &[&id])
                .await
                .map_err(db_error)?;
            tx.commit().await.map_err(db_error)?;
            reply.json(json!({"total_cents": stored, "items_processed": 3}))
        }
    })?;
    app.listen(std::env::var("RUSTIFY_BENCH_LISTEN").unwrap_or_else(|_| "127.0.0.1:3100".into()))
        .await?;
    Ok(())
}

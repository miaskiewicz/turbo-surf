//! Localhost HTTP/3 peer for the source-bound Chrome WebTransport control.
#[path = "../tests/support/web_transport_server.rs"]
mod fixture;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let server = fixture::Server::start();
    println!(
        "{}",
        serde_json::json!({"url": server.url, "hash": server.hash})
    );
    println!(
        "{}",
        serde_json::to_string(&server.task.await.unwrap()).unwrap()
    );
}

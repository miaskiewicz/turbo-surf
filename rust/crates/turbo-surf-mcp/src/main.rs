//! Native newline-delimited JSON-RPC server with bounded request cancellation.
mod bounded_lines;
mod stdio_server;

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    stdio_server::serve(
        tokio::io::BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
    )
    .await
}

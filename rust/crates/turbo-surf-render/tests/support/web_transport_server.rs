//! Independent HTTP/3 peer shared by native tests and the Chrome recorder.
use serde::Serialize;
use wtransport::{Connection, Endpoint, Identity, ServerConfig};

pub struct Server {
    pub url: String,
    pub hash: Vec<u8>,
    pub task: tokio::task::JoinHandle<Observation>,
}
#[derive(Debug, Serialize)]
pub struct Observation {
    pub origin: String,
    pub path: String,
    pub protocol: String,
    pub close_code: u64,
    pub reason: String,
}
impl Server {
    pub fn start() -> Self {
        let identity = Identity::self_signed(["localhost", "127.0.0.1"]).unwrap();
        let hash = identity.certificate_chain().as_slice()[0]
            .hash()
            .as_ref()
            .to_vec();
        let endpoint = Endpoint::server(
            ServerConfig::builder()
                .with_bind_address("127.0.0.1:0".parse().unwrap())
                .with_identity(identity)
                .build(),
        )
        .unwrap();
        let url = format!(
            "https://127.0.0.1:{}/echo",
            endpoint.local_addr().unwrap().port()
        );
        let task = tokio::spawn(async move {
            let request = endpoint.accept().await.await.unwrap();
            let origin = request.origin().unwrap_or_default().to_owned();
            let path = request.path().to_owned();
            let protocol = request
                .headers()
                .get("wt-available-protocols")
                .cloned()
                .unwrap_or_default();
            assert_eq!(protocol, "\"echo\"");
            let connection = request
                .accept_with_headers([("wt-protocol", "\"echo\"")])
                .await
                .unwrap();
            tokio::join!(
                echo_bidi(&connection),
                echo_uni(&connection),
                echo_datagram(&connection),
                offer_bidi(&connection)
            );
            // A final datagram proves the peer saw all stream FINs before closing.
            connection.send_datagram(b"done").unwrap();
            let close = connection.accept_uni().await.unwrap_err();
            let wtransport::error::ConnectionError::ApplicationClosed(close) = close else {
                panic!("expected close capsule, got {close:?}");
            };
            Observation {
                origin,
                path,
                protocol,
                close_code: close.code().into_inner(),
                reason: String::from_utf8_lossy(close.reason()).into_owned(),
            }
        });
        Self { url, hash, task }
    }
}
async fn echo_bidi(connection: &Connection) {
    let (mut send, mut recv) = connection.accept_bi().await.unwrap();
    let mut bytes = [0; 3];
    recv.read_exact(&mut bytes).await.unwrap();
    assert_eq!(bytes, [1, 2, 3]);
    assert_eq!(recv.read(&mut [0]).await.unwrap(), None);
    send.write_all(&bytes).await.unwrap();
    send.finish().await.unwrap();
}
async fn echo_uni(connection: &Connection) {
    let mut recv = connection.accept_uni().await.unwrap();
    let mut bytes = [0; 2];
    recv.read_exact(&mut bytes).await.unwrap();
    assert_eq!(bytes, [4, 5]);
    assert_eq!(recv.read(&mut [0]).await.unwrap(), None);
    let mut send = connection.open_uni().await.unwrap().await.unwrap();
    send.write_all(&bytes).await.unwrap();
    send.finish().await.unwrap();
}
async fn echo_datagram(connection: &Connection) {
    let datagram = connection.receive_datagram().await.unwrap();
    assert_eq!(datagram.as_ref(), [6, 7]);
    connection.send_datagram(datagram.as_ref()).unwrap();
}
async fn offer_bidi(connection: &Connection) {
    let (mut send, mut recv) = connection.open_bi().await.unwrap().await.unwrap();
    send.write_all(&[8, 9]).await.unwrap();
    send.finish().await.unwrap();
    let mut bytes = [0; 2];
    recv.read_exact(&mut bytes).await.unwrap();
    assert_eq!(bytes, [10, 11]);
    assert_eq!(recv.read(&mut [0]).await.unwrap(), None);
}

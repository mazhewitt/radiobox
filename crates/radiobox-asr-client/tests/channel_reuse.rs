//! Verifies that [`radiobox_asr_client::AsrClient`] reuses its
//! `tonic::transport::Channel` across multiple `transcribe()` calls,
//! rather than opening a fresh TCP+HTTP/2 connection per call.
//!
//! Implemented as an in-process counting mock: a `tonic` Server is run
//! against a hand-rolled accept loop that increments a counter on each
//! `TcpListener::accept()`. After two transcribes through one client we
//! expect exactly **one** TCP accept (HTTP/2 multiplexes both RPCs over
//! the same connection) and **two** RPCs at the service layer.

use radiobox_asr_client::{
    proto::asr_server::{Asr, AsrServer},
    proto::{TranscribeRequest, TranscribeResponse},
    AsrClient,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_stream::wrappers::UnboundedReceiverStream;
use tonic::{transport::Server, Request, Response, Status};

#[derive(Default)]
struct CountingAsr {
    rpc_count: Arc<AtomicUsize>,
}

#[tonic::async_trait]
impl Asr for CountingAsr {
    async fn transcribe(
        &self,
        _req: Request<TranscribeRequest>,
    ) -> Result<Response<TranscribeResponse>, Status> {
        self.rpc_count.fetch_add(1, Ordering::SeqCst);
        Ok(Response::new(TranscribeResponse {
            transcript: "ok".to_string(),
            dur_ms: 1,
            model_id: "mock".to_string(),
        }))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn persistent_client_reuses_channel_across_transcribes() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let accept_count = Arc::new(AtomicUsize::new(0));
    let rpc_count = Arc::new(AtomicUsize::new(0));

    // Wrap the listener so each TCP accept bumps the counter.
    let accept_clone = accept_count.clone();
    let (tx, rx) = mpsc::unbounded_channel::<Result<tokio::net::TcpStream, std::io::Error>>();
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _peer)) => {
                    accept_clone.fetch_add(1, Ordering::SeqCst);
                    if tx.send(Ok(stream)).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                    break;
                }
            }
        }
    });

    let mock = CountingAsr {
        rpc_count: rpc_count.clone(),
    };
    let incoming = UnboundedReceiverStream::new(rx);
    let server = tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(mock))
            .serve_with_incoming(incoming)
            .await
            .expect("server serve");
    });

    let client = AsrClient::new(format!("http://{}", addr)).expect("client new");

    let wav = vec![0u8; 44];
    let resp1 = client
        .transcribe(&wav, "", 5_000)
        .await
        .expect("first transcribe");
    assert_eq!(resp1.transcript, "ok");

    let resp2 = client
        .transcribe(&wav, "", 5_000)
        .await
        .expect("second transcribe");
    assert_eq!(resp2.transcript, "ok");

    // Drop the client first so its channel is closed before we sample
    // the counter — eliminates the timing window where a tonic-internal
    // PING or reconnect attempt could land between the second RPC and
    // the counter read, masquerading as channel reuse.
    drop(client);
    tokio::time::sleep(Duration::from_millis(100)).await;

    let accepts = accept_count.load(Ordering::SeqCst);
    let rpcs = rpc_count.load(Ordering::SeqCst);

    assert_eq!(
        rpcs, 2,
        "service should have seen two RPCs, observed {rpcs}"
    );
    assert_eq!(
        accepts, 1,
        "channel should be reused: expected 1 TCP accept across 2 RPCs, observed {accepts}"
    );

    server.abort();
}

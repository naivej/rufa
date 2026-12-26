//! Bounded HTTP/1 transport for the local EVE authorization listener.

use std::{io::ErrorKind, sync::Arc, time::Duration};

use axum::Router;
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use tokio::{net::TcpListener, sync::Semaphore, task::JoinSet, time::timeout};
use tokio_util::sync::CancellationToken;

const MAX_CONNECTIONS: usize = 16;
const HEADER_TIMEOUT: Duration = Duration::from_secs(3);
// The provider's token exchange has a 25-second overall deadline.
const CONNECTION_LIFETIME: Duration = Duration::from_secs(40);
const MAX_HEADER_BYTES: usize = 16 * 1024;

/// Serve the already bound local listener until a permanent accept error occurs.
#[cfg(test)]
pub(super) async fn serve(listener: TcpListener, router: Router) {
    let _ = serve_until(listener, router, CancellationToken::new()).await;
}

/// Serve the already bound local listener until `shutdown` is cancelled or a
/// permanent accept error occurs. Returns `true` on clean shutdown, `false` on
/// permanent accept failure.
pub(super) async fn serve_until(
    listener: TcpListener,
    router: Router,
    shutdown: CancellationToken,
) -> bool {
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let mut connections = JoinSet::new();
    let mut accept_failures = 0;
    loop {
        while connections.try_join_next().is_some() {}
        let permit = tokio::select! {
            biased;
            _ = shutdown.cancelled() => return true,
            acquired = Arc::clone(&slots).acquire_owned() => match acquired {
                Ok(permit) => permit,
                Err(_) => return false,
            },
        };
        let stream = tokio::select! {
            biased;
            _ = shutdown.cancelled() => return true,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    accept_failures = 0;
                    stream
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::ConnectionAborted
                            | ErrorKind::ConnectionReset
                            | ErrorKind::ConnectionRefused
                            | ErrorKind::Interrupted
                    ) =>
                {
                    // A peer can disconnect before accept without breaking the listener.
                    tokio::task::yield_now().await;
                    continue;
                }
                Err(_) => {
                    accept_failures += 1;
                    if accept_failures == 3 {
                        return false;
                    }
                    tokio::select! {
                        biased;
                        _ = shutdown.cancelled() => return true,
                        _ = tokio::time::sleep(Duration::from_millis(100)) => continue,
                    }
                }
            },
        };
        let service = TowerToHyperService::new(router.clone());
        connections.spawn(async move {
            let _permit = permit;
            let mut builder = http1::Builder::new();
            builder
                .timer(TokioTimer::new())
                .keep_alive(false)
                .header_read_timeout(HEADER_TIMEOUT)
                .max_buf_size(MAX_HEADER_BYTES)
                .max_header_size(MAX_HEADER_BYTES)
                .max_headers(32);
            // Handler errors and timeouts close only this connection. Request
            // paths and bodies can contain authorization data and are not logged.
            let _ = timeout(
                CONNECTION_LIFETIME,
                builder.serve_connection(TokioIo::new(stream), service),
            )
            .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
    };

    #[test]
    fn stalled_headers_are_bounded_and_do_not_permanently_block_a_valid_request() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(serve(
                listener,
                Router::new().route("/", get(|| async { "ok" })),
            ));
            let mut stalled = Vec::new();
            for _ in 0..MAX_CONNECTIONS {
                let mut stream = TcpStream::connect(address).await.unwrap();
                stream
                    .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n")
                    .await
                    .unwrap();
                stalled.push(stream);
            }
            // Let the server accept the partial requests before submitting one more.
            tokio::time::sleep(Duration::from_millis(100)).await;
            let mut valid = TcpStream::connect(address).await.unwrap();
            valid
                .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .await
                .unwrap();
            let mut output = [0u8; 256];
            assert!(
                timeout(Duration::from_millis(200), valid.read(&mut output))
                    .await
                    .is_err(),
                "more than the bounded number of connections was serviced"
            );
            let count = timeout(Duration::from_secs(6), valid.read(&mut output))
                .await
                .unwrap()
                .unwrap();
            assert!(
                std::str::from_utf8(&output[..count])
                    .unwrap()
                    .starts_with("HTTP/1.1 200")
            );
            server.abort();
        });
    }
}

use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll};

use axum::Router;
use axum::serve::Listener;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

use crate::config::PORT_FALLBACK_SPAN;

pub(super) const SHARE_HOST: &str = "0.0.0.0";

/// Bind a listener, optionally walking forward when the port is taken.
///
/// `allow_fallback` is `false` when the user forced a port: a busy port is then
/// reported instead of moving. Otherwise the next ports are tried and finally
/// the OS is asked for any free one.
pub async fn bind_with_fallback(
    host: &str,
    port: u16,
    allow_fallback: bool,
) -> Result<(TcpListener, u16), String> {
    let mut candidates = vec![port];
    if allow_fallback {
        candidates.extend((1..=PORT_FALLBACK_SPAN).filter_map(|offset| port.checked_add(offset)));
        candidates.push(0);
    }

    let mut last_error = String::new();
    for candidate in candidates {
        let address = format!("{host}:{candidate}");
        match TcpListener::bind(&address).await {
            Ok(listener) => {
                let bound = listener
                    .local_addr()
                    .map(|addr| addr.port())
                    .unwrap_or(candidate);
                return Ok((listener, bound));
            }
            Err(err) if allow_fallback && err.kind() == io::ErrorKind::AddrInUse => {
                last_error = format!("cannot bind {address}: {err}");
            }
            Err(err) => return Err(format!("cannot bind {address}: {err}")),
        }
    }
    Err(last_error)
}

pub(crate) async fn serve_until(
    listener: TcpListener,
    app: Router,
    stop: CancellationToken,
) -> io::Result<()> {
    let listener = StoppableListener {
        listener,
        stop: stop.clone(),
    };
    axum::serve(listener, app)
        .with_graceful_shutdown(stop.cancelled_owned())
        .await
}

struct StoppableListener {
    listener: TcpListener,
    stop: CancellationToken,
}

impl Listener for StoppableListener {
    type Io = StoppableStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (stream, addr) = Listener::accept(&mut self.listener).await;
        let _ = stream.set_nodelay(true);
        let stopped = Box::pin(self.stop.clone().cancelled_owned());
        (StoppableStream { stream, stopped }, addr)
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

struct StoppableStream {
    stream: TcpStream,
    stopped: Pin<Box<WaitForCancellationFutureOwned>>,
}

impl StoppableStream {
    fn is_stopped(&mut self, cx: &mut Context<'_>) -> bool {
        self.stopped.as_mut().poll(cx).is_ready()
    }
}

impl AsyncRead for StoppableStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.is_stopped(cx) {
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for StoppableStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.poll_write_vectored(cx, &[io::IoSlice::new(buf)])
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        if self.is_stopped(cx) {
            return Poll::Ready(Err(io::ErrorKind::ConnectionAborted.into()));
        }
        Pin::new(&mut self.stream).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

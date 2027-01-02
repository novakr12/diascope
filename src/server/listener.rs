use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum::extract::connect_info::Connected;
use axum::serve::{IncomingStream, Listener};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;
use tokio_util::either::Either;
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

use crate::config::PORT_FALLBACK_SPAN;

pub(super) const SHARE_HOST: &str = "0.0.0.0";
const TLS_HANDSHAKE: u8 = 0x16;
const MOST_STARTING: usize = 64;
const START_LIMIT: Duration = Duration::from_secs(5);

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
            Err(err)
                if allow_fallback
                    && matches!(
                        err.kind(),
                        io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
                    ) =>
            {
                last_error = format!("cannot bind {address}: {err}");
            }
            Err(err) => return Err(format!("cannot bind {address}: {err}")),
        }
    }
    Err(last_error)
}

/// Serve `app` until `stop`. With `tls` the same port takes encrypted and plain
/// connections, told apart by their first byte.
pub(crate) async fn serve_until(
    listener: TcpListener,
    app: Router,
    tls: Option<TlsAcceptor>,
    stop: CancellationToken,
) -> io::Result<()> {
    let listener = StoppableListener {
        listener,
        tls,
        starting: JoinSet::new(),
        stop: stop.clone(),
    };
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<IsEncrypted>(),
    )
    .with_graceful_shutdown(stop.cancelled_owned())
    .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct IsEncrypted(pub bool);

impl Connected<IncomingStream<'_, StoppableListener>> for IsEncrypted {
    fn connect_info(stream: IncomingStream<'_, StoppableListener>) -> Self {
        Self(matches!(stream.io(), Either::Left(_)))
    }
}

type Connection = Either<Box<TlsStream<StoppableStream>>, StoppableStream>;

struct StoppableListener {
    listener: TcpListener,
    tls: Option<TlsAcceptor>,
    starting: JoinSet<Option<(Connection, SocketAddr)>>,
    stop: CancellationToken,
}

impl Listener for StoppableListener {
    type Io = Connection;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            tokio::select! {
                Some(started) = self.starting.join_next() => {
                    if let Ok(Some(connection)) = started {
                        return connection;
                    }
                }
                (stream, addr) = Listener::accept(&mut self.listener),
                    if self.starting.len() < MOST_STARTING =>
                {
                    let _ = stream.set_nodelay(true);
                    let stop = self.stop.clone();
                    let Some(tls) = self.tls.clone() else {
                        return (Either::Right(StoppableStream::new(stream, stop)), addr);
                    };
                    self.starting.spawn(async move {
                        let started = tokio::time::timeout(START_LIMIT, start(stream, tls, stop));
                        Some((started.await.ok()?.ok()?, addr))
                    });
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

async fn start(
    stream: TcpStream,
    tls: TlsAcceptor,
    stop: CancellationToken,
) -> io::Result<Connection> {
    let mut first = [0];
    stream.peek(&mut first).await?;
    let stream = StoppableStream::new(stream, stop);
    if first[0] != TLS_HANDSHAKE {
        return Ok(Either::Right(stream));
    }
    Ok(Either::Left(Box::new(tls.accept(stream).await?)))
}

struct StoppableStream {
    stream: TcpStream,
    stopped: Pin<Box<WaitForCancellationFutureOwned>>,
}

impl StoppableStream {
    fn new(stream: TcpStream, stop: CancellationToken) -> Self {
        let stopped = Box::pin(stop.cancelled_owned());
        Self { stream, stopped }
    }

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

//! Opens a connection with Tokio, through the proxy where one is set.

use std::fmt;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use rustls::crypto::CryptoProvider;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::{timeout, timeout_at, Instant};
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

use super::error::Failure;
use super::exchange::{Exchange, Step, ANSWER_LIMIT};
use super::{without_brackets, Proxy, ProxyError, ProxyKind};

pub(super) struct Limits {
    /// For finding the addresses of a name, and then for each address.
    pub(super) dial: Duration,
    /// For each question to the proxy with its complete answer.
    pub(super) answer: Duration,
}

const LIMITS: Limits = Limits {
    dial: Duration::from_secs(10),
    answer: ANSWER_LIMIT,
};

/// Opens a TCP stream to `host:port`, through the proxy where one is set. Needs a
/// Tokio runtime with time and network, and the feature `tokio`.
///
/// The proxy is the one of [`for_target`](super::for_target). It resolves the name of
/// the server; nothing here does. If it fails, so does the connection: there is no
/// direct attempt.
///
/// Every step has a limit: 10 seconds to find the addresses of a name, 10 seconds for
/// each address, and 30 seconds for each answer of the proxy.
///
/// The stream carries the server's bytes from the first one on. Put TLS over it for a
/// scheme that needs it.
///
/// # Errors
///
/// [`ProxyError::code`] says what went wrong. Nothing was sent to the server then.
///
/// [`ConnectOptions`] can add a deadline and use `https://` proxies.
pub async fn connect(scheme: &str, host: &str, port: u16) -> Result<ProxyStream, ProxyError> {
    ConnectOptions::new().connect(scheme, host, port).await
}

/// [`connect`] with a deadline, or through an `https://` proxy.
#[derive(Clone, Debug, Default)]
pub struct ConnectOptions {
    pub(super) deadline: Option<std::time::Instant>,
    pub(super) proxy_tls: Option<Arc<CryptoProvider>>,
}

impl ConnectOptions {
    /// Without a deadline, and without `https://` proxies.
    pub fn new() -> Self {
        Self::default()
    }

    /// Until then everything has to be done, reading the settings and finding the name
    /// included. Afterwards the code is that of a proxy or a server that didn't answer,
    /// and the source of the error is an [`io::Error`] of the kind `TimedOut`. The limits
    /// of the single steps stay.
    pub fn deadline(mut self, deadline: std::time::Instant) -> Self {
        self.deadline = Some(deadline);
        self
    }

    /// Makes `https://` proxies usable. The connection to the proxy takes the settings of
    /// [`client_config`](crate::client_config) with this provider, so the computer's own
    /// certificate list counts for the proxy too. TLS to the server stays the caller's.
    pub fn proxy_tls(mut self, provider: Arc<CryptoProvider>) -> Self {
        self.proxy_tls = Some(provider);
        self
    }

    /// Opens the connection, as [`connect`] does.
    ///
    /// # Errors
    ///
    /// [`ProxyError::code`] says what went wrong. Nothing was sent to the server then.
    pub async fn connect(
        &self,
        scheme: &str,
        host: &str,
        port: u16,
    ) -> Result<ProxyStream, ProxyError> {
        // Reading the computer's settings can hold its thread for 3 seconds.
        let choice = {
            let (scheme, host) = (scheme.to_owned(), host.to_owned());
            tokio::task::spawn_blocking(move || super::for_target(&scheme, &host, port))
        };
        let proxy = self
            .in_time(async { choice.await.map_err(io::Error::other) })
            .await
            .and_then(|choice| choice)
            .map_err(ProxyError::direct)?;
        connect_through(proxy.as_ref(), host, port, &LIMITS, self).await
    }

    async fn in_time<T>(&self, work: impl Future<Output = T>) -> io::Result<T> {
        match self.deadline {
            None => Ok(work.await),
            // Tokio would let quick work through: it tries the work before it looks at
            // the time, and its clock has steps, on Windows of some 15 milliseconds.
            Some(deadline) if deadline <= std::time::Instant::now() => {
                Err(io::ErrorKind::TimedOut.into())
            }
            Some(deadline) => timeout_at(deadline.into(), work)
                .await
                .map_err(|_| io::ErrorKind::TimedOut.into()),
        }
    }
}

pub(super) async fn connect_through(
    proxy: Option<&Proxy>,
    host: &str,
    port: u16,
    limits: &Limits,
    options: &ConnectOptions,
) -> Result<ProxyStream, ProxyError> {
    let work = async {
        match proxy {
            Some(proxy) => through(proxy, host, port, limits, options.proxy_tls.as_ref()).await,
            None => dial(without_brackets(host), port, limits.dial)
                .await
                .map(|stream| ProxyStream(Inner::Plain(stream)))
                .map_err(ProxyError::direct),
        }
    };
    options.in_time(work).await.unwrap_or_else(|late| {
        Err(match proxy {
            Some(proxy) => Failure::no_answer(late).of(proxy),
            None => ProxyError::direct(late),
        })
    })
}

async fn through(
    proxy: &Proxy,
    host: &str,
    port: u16,
    limits: &Limits,
    provider: Option<&Arc<CryptoProvider>>,
) -> Result<ProxyStream, ProxyError> {
    let mut exchange = Exchange::new(proxy, host, port, provider.is_some())?;
    let address = proxy.address();
    let stream = dial(address.host(), address.port(), limits.dial)
        .await
        .map_err(|error| Failure::no_answer(error).of(proxy))?;
    let mut stream = match provider {
        Some(provider) if address.kind() == ProxyKind::Https => {
            within(limits.dial, encrypt(stream, address.host(), provider))
                .await
                .map_err(|error| Failure::of_tls(error).of(proxy))?
        }
        _ => ProxyStream(Inner::Plain(stream)),
    };

    let mut answer = Vec::new();
    let mut deadline = Instant::now();
    loop {
        let (question, length) = match exchange
            .next(&answer)
            .map_err(|failure| failure.of(proxy))?
        {
            Step::Done => return Ok(stream),
            Step::Ask { question, length } => {
                deadline = Instant::now() + limits.answer;
                (question, length)
            }
            Step::Read { length } => (Vec::new(), length),
        };
        answer.resize(length, 0);
        let step = async {
            if !question.is_empty() {
                stream.write_all(&question).await?;
                stream.flush().await?;
            }
            stream.read_exact(&mut answer).await
        };
        timeout_at(deadline, step)
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
            .map_err(|error| Failure::no_answer(error).of(proxy))?;
    }
}

/// Starts TLS to the proxy. Every error of TLS itself comes back as an [`io::Error`]
/// around a [`rustls::Error`].
async fn encrypt(
    stream: TcpStream,
    host: &str,
    provider: &Arc<CryptoProvider>,
) -> io::Result<ProxyStream> {
    let config = crate::client_config(provider.clone()).map_err(io::Error::other)?;
    let name = ServerName::try_from(host.to_owned())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let stream = TlsConnector::from(Arc::new(config))
        .connect(name, stream)
        .await?;
    Ok(ProxyStream(Inner::Tls(Box::new(stream))))
}

/// Tries every address of the host, each within the limit.
async fn dial(host: &str, port: u16, limit: Duration) -> io::Result<TcpStream> {
    let addresses: Vec<SocketAddr> = within(limit, tokio::net::lookup_host((host, port)))
        .await?
        .collect();
    let mut last = io::Error::new(io::ErrorKind::NotFound, "the name has no address");
    for address in addresses {
        match within(limit, TcpStream::connect(address)).await {
            Ok(stream) => return Ok(stream),
            Err(error) => last = error,
        }
    }
    Err(last)
}

async fn within<T>(limit: Duration, step: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    timeout(limit, step)
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

/// An open connection to the server, direct or through a proxy.
pub struct ProxyStream(Inner);

enum Inner {
    Plain(TcpStream),
    /// Inside the encrypted connection to an `https://` proxy.
    Tls(Box<TlsStream<TcpStream>>),
}

impl ProxyStream {
    /// The TCP connection below, for options such as `set_nodelay`. Its peer is the
    /// proxy if there is one. Never read or write on it: that would break an encrypted
    /// connection to the proxy.
    pub fn tcp_stream(&self) -> &TcpStream {
        match &self.0 {
            Inner::Plain(stream) => stream,
            Inner::Tls(stream) => stream.get_ref().0,
        }
    }

    fn inner(&mut self) -> Pin<&mut dyn Both> {
        match &mut self.0 {
            Inner::Plain(stream) => Pin::new(stream),
            Inner::Tls(stream) => Pin::new(stream),
        }
    }
}

trait Both: AsyncRead + AsyncWrite + Unpin {}

impl<T: AsyncRead + AsyncWrite + Unpin> Both for T {}

impl fmt::Debug for ProxyStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ProxyStream")
            .field(self.tcp_stream())
            .finish()
    }
}

impl AsyncRead for ProxyStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.inner().poll_read(context, buffer)
    }
}

impl AsyncWrite for ProxyStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.inner().poll_write(context, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.inner().poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.inner().poll_shutdown(context)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffers: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.inner().poll_write_vectored(context, buffers)
    }

    fn is_write_vectored(&self) -> bool {
        match &self.0 {
            Inner::Plain(stream) => stream.is_write_vectored(),
            Inner::Tls(stream) => stream.is_write_vectored(),
        }
    }
}

//! Opens a TCP connection to the first address of a name that answers.

use std::future::{poll_fn, Future};
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use tokio::net::TcpStream;
use tokio::time::timeout;

/// How long an address may stay silent before the next one is tried beside it. RFC 8305
/// recommends this value.
const HEAD_START: Duration = Duration::from_millis(250);

/// `limit` is for finding the addresses, and then for each address.
pub(super) async fn dial(host: &str, port: u16, limit: Duration) -> io::Result<TcpStream> {
    let addresses = within(limit, tokio::net::lookup_host((host, port)))
        .await?
        .collect();
    first_to_open(alternating(addresses), limit, TcpStream::connect).await
}

pub(super) async fn within<T>(
    limit: Duration,
    step: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    timeout(limit, step)
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

/// IPv6 and IPv4 in turns, beginning with the kind that the system puts first. In a
/// network that loses all packets of one kind, the second address already works then,
/// however many addresses the name has.
pub(super) fn alternating(addresses: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let first_is_v6 = addresses.first().is_some_and(SocketAddr::is_ipv6);
    let (first, second): (Vec<_>, Vec<_>) = addresses
        .into_iter()
        .partition(|address| address.is_ipv6() == first_is_v6);
    let (mut first, mut second) = (first.into_iter(), second.into_iter());
    let mut turns = Vec::with_capacity(first.len() + second.len());
    while first.len() + second.len() > 0 {
        turns.extend(first.next());
        turns.extend(second.next());
    }
    turns
}

/// Tries the addresses in their order. The next one starts when the newest attempt fails
/// or stays silent for [`HEAD_START`], and attempts that are still running go on beside
/// it. The first connection that opens wins; returning drops the others.
pub(super) async fn first_to_open<T, F>(
    addresses: Vec<SocketAddr>,
    limit: Duration,
    connect: impl Fn(SocketAddr) -> F,
) -> io::Result<T>
where
    F: Future<Output = io::Result<T>> + Send,
    T: Send,
{
    let mut waiting = addresses.into_iter();
    let mut running: Vec<Pin<Box<dyn Future<Output = io::Result<T>> + Send + '_>>> = Vec::new();
    let mut last = io::Error::new(io::ErrorKind::NotFound, "the name has no address");
    loop {
        match waiting.next() {
            Some(address) => running.push(Box::pin(within(limit, connect(address)))),
            None if running.is_empty() => return Err(last),
            None => {}
        }
        let first = poll_fn(|context| {
            let ended = running.iter_mut().enumerate().find_map(|(index, attempt)| {
                match attempt.as_mut().poll(context) {
                    Poll::Ready(result) => Some((index, result)),
                    Poll::Pending => None,
                }
            });
            ended.map_or(Poll::Pending, Poll::Ready)
        });
        let ended = if waiting.len() == 0 {
            Some(first.await)
        } else {
            timeout(HEAD_START, first).await.ok()
        };
        if let Some((index, result)) = ended {
            drop(running.swap_remove(index));
            match result {
                Ok(connection) => return Ok(connection),
                Err(error) => last = error,
            }
        }
    }
}

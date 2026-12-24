//! The order and the timing of attempts at the addresses of one name. The clock stands
//! still and jumps to the next timer, so the times are exact.

use std::io;
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::Duration;

use tokio::time::{sleep, Instant};

use crate::proxy::dial::{alternating, first_to_open};

const LIMIT: Duration = Duration::from_secs(10);

/// What an address does.
#[derive(Clone, Copy)]
enum Acts {
    Silent,
    Refuses(u64),
    Opens(u64),
}

fn address(last: u8) -> SocketAddr {
    SocketAddr::from(([192, 0, 2, last], 443))
}

/// Tries addresses that act like this, in this order. Returns the number of the one that
/// opened, when each attempt started, and how long everything took, in milliseconds.
async fn try_all(acts: &[Acts]) -> (io::Result<usize>, Vec<u128>, u128) {
    let addresses = (0..acts.len()).map(|n| address(n as u8)).collect();
    let started = Mutex::new(Vec::new());
    let begin = Instant::now();
    let result = first_to_open(addresses, LIMIT, |address| {
        let number = number_of(address);
        started.lock().unwrap().push(begin.elapsed().as_millis());
        async move {
            match acts[number] {
                Acts::Silent => std::future::pending().await,
                Acts::Refuses(after) => {
                    sleep(Duration::from_millis(after)).await;
                    Err(io::ErrorKind::ConnectionRefused.into())
                }
                Acts::Opens(after) => {
                    sleep(Duration::from_millis(after)).await;
                    Ok(number)
                }
            }
        }
    })
    .await;
    let started = started.into_inner().unwrap();
    (result, started, begin.elapsed().as_millis())
}

fn number_of(address: SocketAddr) -> usize {
    match address {
        SocketAddr::V4(address) => usize::from(address.ip().octets()[3]),
        SocketAddr::V6(_) => unreachable!("the test uses IPv4 only"),
    }
}

#[tokio::test(start_paused = true)]
async fn silent_address_costs_a_quarter_of_a_second() {
    let (opened, started, took) = try_all(&[Acts::Silent, Acts::Opens(20)]).await;
    assert_eq!(opened.unwrap(), 1);
    assert_eq!(started, [0, 250]);
    assert_eq!(took, 270);
}

#[tokio::test(start_paused = true)]
async fn refusal_starts_the_next_address_at_once() {
    let (opened, started, took) = try_all(&[Acts::Refuses(5), Acts::Opens(20)]).await;
    assert_eq!(opened.unwrap(), 1);
    assert_eq!(started, [0, 5]);
    assert_eq!(took, 25);
}

/// A slow address isn't given up: it can still open before the one that started later.
#[tokio::test(start_paused = true)]
async fn earlier_attempts_go_on() {
    let (opened, started, took) = try_all(&[Acts::Opens(300), Acts::Opens(200)]).await;
    assert_eq!(opened.unwrap(), 0);
    assert_eq!(started, [0, 250]);
    assert_eq!(took, 300);
}

#[tokio::test(start_paused = true)]
async fn one_address_has_its_whole_time() {
    let (opened, started, took) = try_all(&[Acts::Opens(9_000)]).await;
    assert_eq!(opened.unwrap(), 0);
    assert_eq!((started, took), (vec![0], 9_000));
}

/// Each address has the limit for itself, counted from its own start.
#[tokio::test(start_paused = true)]
async fn everything_silent_ends() {
    let (opened, started, took) = try_all(&[Acts::Silent; 3]).await;
    assert_eq!(opened.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert_eq!(started, [0, 250, 500]);
    assert_eq!(took, 10_500);
}

#[tokio::test(start_paused = true)]
async fn everything_refused_says_so_at_once() {
    let (opened, _, took) = try_all(&[Acts::Refuses(1), Acts::Refuses(1)]).await;
    assert_eq!(opened.unwrap_err().kind(), io::ErrorKind::ConnectionRefused);
    assert_eq!(took, 2);
    let (opened, _, _) = try_all(&[]).await;
    assert_eq!(opened.unwrap_err().kind(), io::ErrorKind::NotFound);
}

#[test]
fn kinds_of_addresses_take_turns() {
    fn turns(addresses: &[&str]) -> Vec<String> {
        let addresses = addresses.iter().map(|one| one.parse().unwrap()).collect();
        alternating(addresses)
            .iter()
            .map(SocketAddr::to_string)
            .collect()
    }
    let (a, b, c) = (
        "[2001:db8::1]:443",
        "[2001:db8::2]:443",
        "[2001:db8::3]:443",
    );
    let (x, y) = ("192.0.2.1:443", "192.0.2.2:443");
    assert_eq!(turns(&[a, b, c, x, y]), [a, x, b, y, c]);
    assert_eq!(turns(&[x, y, a]), [x, a, y]);
    assert_eq!(turns(&[x, y]), [x, y]);
    assert!(turns(&[]).is_empty());
}

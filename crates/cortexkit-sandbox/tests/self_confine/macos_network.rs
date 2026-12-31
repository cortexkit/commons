use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::Command;
use std::time::Duration;

const KERNEL_CONTROL: &[u8] = b"com.apple.network.statistics";

pub(in super::super) struct NetworkControl {
    _tcp: [TcpListener; 2],
    udp: [UdpSocket; 2],
}

pub(in super::super) fn network_control(command: &mut Command) -> NetworkControl {
    let loopback = [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ];
    let tcp = loopback.map(|ip| TcpListener::bind((ip, 0)).unwrap());
    let udp = loopback.map(|ip| UdpSocket::bind((ip, 0)).unwrap());
    for (family, (tcp, udp)) in tcp.iter().zip(&udp).enumerate() {
        let tcp_address = tcp.local_addr().unwrap();
        let client = TcpStream::connect_timeout(&tcp_address, Duration::from_secs(2)).unwrap();
        tcp.accept().unwrap();
        drop(client);
        command.env(
            format!("SELF_CONFINE_TCP_{family}"),
            tcp_address.to_string(),
        );

        let udp_address = udp.local_addr().unwrap();
        let client = UdpSocket::bind((udp_address.ip(), 0)).unwrap();
        udp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut bytes = [0; 1];
        assert_eq!(client.send_to(b"a", udp_address).unwrap(), 1);
        assert_eq!(udp.recv(&mut bytes).unwrap(), 1);
        assert_eq!(&bytes, b"a");
        client.connect(udp_address).unwrap();
        assert_eq!(client.send(b"b").unwrap(), 1);
        assert_eq!(udp.recv(&mut bytes).unwrap(), 1);
        assert_eq!(&bytes, b"b");
        udp.set_nonblocking(true).unwrap();
        command.env(
            format!("SELF_CONFINE_UDP_{family}"),
            udp_address.to_string(),
        );
    }
    NetworkControl { _tcp: tcp, udp }
}

pub(in super::super) fn kernel_control(command: &mut Command) {
    let socket = open_socket(libc::AF_SYSTEM, libc::SOCK_DGRAM, libc::SYSPROTO_CONTROL)
        .expect("unconfined AF_SYSTEM control socket");
    // SAFETY: zero initializes the fixed-length name and ID fields, and the
    // ioctl writes a ctl_info result to the same live struct.
    let id = unsafe {
        let mut info: libc::ctl_info = std::mem::zeroed();
        for (to, &from) in info.ctl_name.iter_mut().zip(KERNEL_CONTROL) {
            *to = from as _;
        }
        let rc = libc::ioctl(socket.as_raw_fd(), libc::CTLIOCGINFO, &mut info);
        assert_eq!(
            rc,
            0,
            "unconfined CTLIOCGINFO: {}",
            io::Error::last_os_error()
        );
        info.ctl_id
    };
    assert_eq!(
        connect_control(&socket, id),
        0,
        "unconfined kernel control: {}",
        io::Error::last_os_error()
    );
    command.env("SELF_CONFINE_CONTROL_ID", id.to_string());
}

impl NetworkControl {
    pub(in super::super) fn check_no_datagrams(&self) {
        for endpoint in &self.udp {
            let result = endpoint.recv(&mut [0; 1]);
            assert!(
                matches!(result, Err(error) if error.kind() == io::ErrorKind::WouldBlock),
                "the receiver got a datagram from the confined helper on {}",
                endpoint.local_addr().unwrap()
            );
        }
    }
}

pub(in super::super) fn check_network() {
    let mut failures = Vec::new();
    let mut check = |label: String, result| {
        let error = io::Error::last_os_error();
        if result != -1 {
            failures.push(format!("{label} unexpectedly returned {result}"));
        } else if !permission_error(&error) {
            failures.push(format!("{label}: {error}"));
        }
    };
    for (family, domain) in [libc::AF_INET, libc::AF_INET6].into_iter().enumerate() {
        let endpoint = |protocol| -> SocketAddr {
            std::env::var(format!("SELF_CONFINE_{protocol}_{family}"))
                .unwrap()
                .parse()
                .unwrap()
        };
        let tcp = endpoint("TCP");
        let local = SocketAddr::new(tcp.ip(), 0);
        if let Some(fd) = open_socket(domain, libc::SOCK_STREAM, libc::IPPROTO_TCP) {
            check(format!("TCP connect to {tcp}"), connect(&fd, tcp));
            check(format!("TCP bind to {local}"), bind(&fd, local));
            // SAFETY: this is a live socket owned by the probe.
            check(
                format!("TCP listen on {local}"),
                unsafe { libc::listen(fd.as_raw_fd(), 1) }.into(),
            );
        }

        let udp = endpoint("UDP");
        if let Some(fd) = open_socket(domain, libc::SOCK_DGRAM, libc::IPPROTO_UDP) {
            check(format!("UDP sendto {udp}"), send_to(&fd, udp, b"x"));
            // Refusing connect prevents the connected-send path before any data
            // can be sent. The receiver also verifies that nothing arrived.
            check(
                format!("UDP connect before send to {udp}"),
                connect(&fd, udp),
            );
            check(format!("UDP bind to {local}"), bind(&fd, local));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

pub(in super::super) fn unix_socket() -> Option<OwnedFd> {
    open_socket(libc::AF_UNIX, libc::SOCK_STREAM, 0)
}

pub(in super::super) fn check_socket_controls() {
    cortexkit_sandbox::confine_self_to_open_files().unwrap();
    if let Some(fd) = open_socket(libc::AF_SYSTEM, libc::SOCK_DGRAM, libc::SYSPROTO_CONTROL) {
        let id = std::env::var("SELF_CONFINE_CONTROL_ID")
            .unwrap()
            .parse()
            .unwrap();
        network_denied("AF_SYSTEM kernel control connect", connect_control(&fd, id));
    }
    if let Some(fd) = open_socket(libc::AF_INET, libc::SOCK_RAW, libc::IPPROTO_ICMP) {
        let local = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        network_denied("raw IP bind", bind(&fd, local));
        network_denied("raw IP connect", connect(&fd, local));
        network_denied("raw IP send", send_to(&fd, local, &[0; 8]));
    }
}

pub(in super::super) fn network_denied(label: &str, result: libc::c_long) {
    let error = io::Error::last_os_error();
    assert_eq!(result, -1, "{label} unexpectedly returned {result}");
    assert!(permission_error(&error), "{label}: {error}");
}

fn permission_error(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(libc::EPERM | libc::EACCES))
}

fn open_socket(domain: libc::c_int, kind: libc::c_int, protocol: libc::c_int) -> Option<OwnedFd> {
    // SAFETY: socket takes three integers and returns a fresh descriptor.
    let result = unsafe { libc::socket(domain, kind, protocol) };
    if result < 0 {
        network_denied(
            &format!("socket({domain}, {kind}, {protocol})"),
            result.into(),
        );
        return None;
    }
    // SAFETY: the successful call returned a descriptor owned by this probe.
    Some(unsafe { OwnedFd::from_raw_fd(result) })
}

fn connect(fd: &OwnedFd, address: SocketAddr) -> libc::c_long {
    // SAFETY: with_address passes a live address and its exact length.
    with_address(address, |address, length| unsafe {
        libc::connect(fd.as_raw_fd(), address, length).into()
    })
}

fn bind(fd: &OwnedFd, address: SocketAddr) -> libc::c_long {
    // SAFETY: with_address passes a live address and its exact length.
    with_address(address, |address, length| unsafe {
        libc::bind(fd.as_raw_fd(), address, length).into()
    })
}

fn send_to(fd: &OwnedFd, address: SocketAddr, bytes: &[u8]) -> libc::c_long {
    // SAFETY: the address and bytes remain live with the given lengths.
    with_address(address, |address, length| unsafe {
        libc::sendto(
            fd.as_raw_fd(),
            bytes.as_ptr().cast(),
            bytes.len(),
            0,
            address,
            length,
        ) as _
    })
}

fn connect_control(socket: &OwnedFd, id: u32) -> libc::c_long {
    // SAFETY: the reserved fields must be zero, and this initialized address
    // stays live through the call.
    unsafe {
        let mut address: libc::sockaddr_ctl = std::mem::zeroed();
        let length = std::mem::size_of_val(&address);
        address.sc_len = length as _;
        address.sc_family = libc::AF_SYSTEM as _;
        address.ss_sysaddr = libc::AF_SYS_CONTROL as _;
        address.sc_id = id;
        libc::connect(
            socket.as_raw_fd(),
            std::ptr::from_ref(&address).cast(),
            length as _,
        )
        .into()
    }
}

fn with_address(
    address: SocketAddr,
    call: impl FnOnce(*const libc::sockaddr, libc::socklen_t) -> libc::c_long,
) -> libc::c_long {
    match address {
        SocketAddr::V4(address) => {
            let length = std::mem::size_of::<libc::sockaddr_in>();
            let raw = libc::sockaddr_in {
                sin_len: length as _,
                sin_family: libc::AF_INET as _,
                sin_port: address.port().to_be(),
                sin_addr: libc::in_addr {
                    s_addr: u32::from_ne_bytes(address.ip().octets()),
                },
                sin_zero: [0; 8],
            };
            call(std::ptr::from_ref(&raw).cast(), length as _)
        }
        SocketAddr::V6(address) => {
            let length = std::mem::size_of::<libc::sockaddr_in6>();
            let raw = libc::sockaddr_in6 {
                sin6_len: length as _,
                sin6_family: libc::AF_INET6 as _,
                sin6_port: address.port().to_be(),
                sin6_flowinfo: address.flowinfo().to_be(),
                sin6_addr: libc::in6_addr {
                    s6_addr: address.ip().octets(),
                },
                sin6_scope_id: address.scope_id(),
            };
            call(std::ptr::from_ref(&raw).cast(), length as _)
        }
    }
}

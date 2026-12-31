use std::ffi::{c_void, CStr, CString};
use std::os::unix::net::UnixStream;
use std::process::Command;
use std::ptr;

const DNS_SOCKET: &str = "/var/run/mDNSResponder";

type ServiceRef = *mut c_void;
type RecordRef = *mut c_void;
type RegisterReply = unsafe extern "C" fn(ServiceRef, RecordRef, u32, i32, *mut c_void);

unsafe extern "C" {
    fn DNSServiceCreateConnection(service: *mut ServiceRef) -> i32;
    fn DNSServiceRegisterRecord(
        service: ServiceRef,
        record: *mut RecordRef,
        flags: u32,
        interface: u32,
        name: *const libc::c_char,
        rrtype: u16,
        class: u16,
        len: u16,
        data: *const c_void,
        ttl: u32,
        reply: RegisterReply,
        context: *mut c_void,
    ) -> i32;
    fn DNSServiceRefSockFD(service: ServiceRef) -> libc::c_int;
    fn DNSServiceProcessResult(service: ServiceRef) -> i32;
    fn DNSServiceRefDeallocate(service: ServiceRef);
}

pub(in super::super) struct DnsControl {
    service: ServiceRef,
    result: Box<Option<i32>>,
}

impl Drop for DnsControl {
    fn drop(&mut self) {
        // SAFETY: this guard uniquely owns a successfully initialized service.
        unsafe { DNSServiceRefDeallocate(self.service) };
    }
}

pub(in super::super) fn dns_control(command: &mut Command) -> DnsControl {
    let name = format!("self-confine-{}.local.", std::process::id());
    let mut service = ptr::null_mut();
    let mut record = ptr::null_mut();
    let host = CString::new(name.as_str()).unwrap();
    let address = [127u8, 0, 0, 1];
    // SAFETY: the provider initializes service; the register call consumes the
    // name and address before returning. The callback context remains owned by
    // the guard as long as the service can invoke it.
    let mut control = unsafe {
        assert_eq!(DNSServiceCreateConnection(&mut service), 0);
        DnsControl {
            service,
            result: Box::new(None),
        }
    };
    let context = ptr::from_mut(&mut *control.result).cast();
    // Register a host address only on this machine, without relying on DNS
    // egress or modifying the OS's resolver configuration or hosts file.
    const LOCAL_ONLY: u32 = u32::MAX;
    const UNIQUE: u32 = 0x20;
    unsafe {
        assert_eq!(
            DNSServiceRegisterRecord(
                service,
                &mut record,
                UNIQUE,
                LOCAL_ONLY,
                host.as_ptr(),
                1,
                1,
                address.len() as _,
                address.as_ptr().cast(),
                0,
                registered,
                context
            ),
            0
        );
        let mut ready = libc::pollfd {
            fd: DNSServiceRefSockFD(service),
            events: libc::POLLIN,
            revents: 0,
        };
        assert_eq!(
            libc::poll(&mut ready, 1, 3000),
            1,
            "local resolver registration did not respond"
        );
        assert_ne!(ready.revents & libc::POLLIN, 0);
        assert_eq!(DNSServiceProcessResult(service), 0);
    }
    assert_eq!(
        *control.result,
        Some(0),
        "local resolver name was not registered"
    );
    assert_eq!(
        resolve(&host),
        0,
        "unconfined getaddrinfo must resolve the test-owned name"
    );
    command.env("SELF_CONFINE_DNS_NAME", name);
    control
}

unsafe extern "C" fn registered(
    _: ServiceRef,
    _: RecordRef,
    _: u32,
    error: i32,
    context: *mut c_void,
) {
    // SAFETY: dns_control supplied a live Option<i32> and only pumps replies
    // on the owning thread.
    unsafe { context.cast::<Option<i32>>().write(Some(error)) };
}

pub(in super::super) fn check_dns() {
    let name = CString::new(std::env::var("SELF_CONFINE_DNS_NAME").unwrap()).unwrap();
    cortexkit_sandbox::confine_self_to_open_files().unwrap();
    let error = UnixStream::connect(DNS_SOCKET).unwrap_err();
    assert!(
        matches!(error.raw_os_error(), Some(libc::EPERM | libc::EACCES)),
        "resolver socket: {error}"
    );
    // getaddrinfo returns a resolver error, not the socket's errno. Check the
    // permission error at the resolver socket as well as the lookup failure.
    assert_ne!(
        resolve(&name),
        0,
        "a confined helper resolved the test-owned name"
    );
}

fn resolve(name: &CStr) -> libc::c_int {
    let mut list = ptr::null_mut();
    // SAFETY: the name and hints live through the synchronous lookup. A
    // successful lookup gives ownership of the list to the caller.
    unsafe {
        let mut hints: libc::addrinfo = std::mem::zeroed();
        hints.ai_family = libc::AF_INET;
        let rc = libc::getaddrinfo(name.as_ptr(), ptr::null(), &hints, &mut list);
        if rc == 0 && !list.is_null() {
            libc::freeaddrinfo(list);
        }
        rc
    }
}

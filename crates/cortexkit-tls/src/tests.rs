//! Real handshakes against a state of each test's own. The loader, the clock and
//! the limit are injected, so no test reads this computer's list or waits a minute.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Barrier, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rcgen::{date_time_ymd, CertificateParams, ExtendedKeyUsagePurpose};
use rustls::pki_types::{CertificateDer, TrustAnchor};
use rustls::version::{TLS12, TLS13};
use rustls::{CertificateError, ClientConfig, Error, RootCertStore};

#[cfg(not(target_os = "android"))]
use crate::computer_list::load_native;
use crate::computer_list::{ComputerList, Loaded};
use crate::verifier::{built_in_certificates, built_in_roots, FallbackVerifier};

#[path = "../tests/support/mod.rs"]
pub(crate) mod support;

use support::{connect, connect_with, provider, Authority, Log};

/// Long enough that no reading of a test reaches it on a busy machine.
const NEVER_REACHED: Duration = Duration::from_secs(60);

const USED: &str = "INFO A certificate from this computer's own list was used: a program here or \
                    in the network inspects encrypted connections.";

/// One process, as far as the code under test can see.
struct Process {
    public: Authority,
    list: Arc<ComputerList>,
    readings: Arc<AtomicUsize>,
    passed: Arc<Mutex<Duration>>,
    log: Log,
}

impl Process {
    /// `answer` gets the number of the reading, starting with 1.
    fn new(limit: Duration, answer: impl Fn(usize) -> Loaded + Send + Sync + 'static) -> Self {
        let log = Log::default();
        log.attach();
        let readings = Arc::new(AtomicUsize::new(0));
        let passed = Arc::new(Mutex::new(Duration::ZERO));

        let loader = {
            let (log, readings) = (log.clone(), readings.clone());
            move || {
                // The warnings come from the thread that reads.
                log.attach();
                answer(readings.fetch_add(1, Ordering::SeqCst) + 1)
            }
        };
        let clock = {
            let (start, passed) = (Instant::now(), passed.clone());
            move || start + *passed.lock().unwrap()
        };
        Self {
            public: Authority::new("Public Root"),
            list: ComputerList::new(Some(Arc::new(loader)), Box::new(clock), limit),
            readings,
            passed,
            log,
        }
    }

    /// The computer's list always holds these certificates.
    fn with_list(certificates: Vec<CertificateDer<'static>>) -> Self {
        Self::new(NEVER_REACHED, move |_| good(&certificates))
    }

    fn client(&self) -> Arc<ClientConfig> {
        let mut built_in = RootCertStore::empty();
        built_in.add(self.public.certificate()).unwrap();
        let verifier = FallbackVerifier::new(built_in, self.list.clone(), provider()).unwrap();
        let config = ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();
        Arc::new(config)
    }

    fn readings(&self) -> usize {
        self.readings.load(Ordering::SeqCst)
    }

    fn pass(&self, seconds: u64) {
        *self.passed.lock().unwrap() += Duration::from_secs(seconds);
    }

    fn wait_until_read(&self, readings: u64) {
        let start = Instant::now();
        while self.list.current().readings < readings {
            assert!(start.elapsed() < NEVER_REACHED, "the reading never ended");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

fn good(certificates: &[CertificateDer<'static>]) -> Loaded {
    Loaded {
        certificates: certificates.to_vec(),
        errors: Vec::new(),
    }
}

fn failed(certificates: &[CertificateDer<'static>], error: &str) -> Loaded {
    Loaded {
        certificates: certificates.to_vec(),
        errors: vec![error.to_owned()],
    }
}

#[track_caller]
fn assert_unknown_issuer(result: Result<(), Error>) {
    assert_eq!(
        result,
        Err(Error::InvalidCertificate(CertificateError::UnknownIssuer))
    );
}

fn expired(params: &mut CertificateParams) {
    params.not_before = date_time_ymd(2020, 1, 1);
    params.not_after = date_time_ymd(2021, 1, 1);
}

fn wrong_name(params: &mut CertificateParams) {
    params.subject_alt_names = CertificateParams::new(["other.example".to_owned()])
        .unwrap()
        .subject_alt_names;
}

#[test]
fn built_in_list_accepts_without_reading_the_computers() {
    let company = Authority::new("Company");
    let process = Process::with_list(vec![company.certificate()]);

    connect(&process.client(), &process.public.server()).unwrap();

    assert_eq!(process.readings(), 0);
    assert!(!process.list.was_used());
    assert_eq!(process.log.lines(), [""; 0]);
}

#[test]
fn computers_list_accepts_what_only_it_knows_with_both_versions() {
    for version in [&TLS12, &TLS13] {
        let company = Authority::new("Company");
        let process = Process::with_list(vec![company.certificate()]);

        connect_with(&process.client(), &company.server(), &[version]).unwrap();

        assert_eq!(process.readings(), 1);
        assert!(process.list.was_used());
    }
}

/// The issuer is on both lists here, so nothing but the first error keeps the
/// second look from happening.
#[test]
fn other_errors_of_the_built_in_check_are_final_and_read_nothing() {
    let process = Process::with_list(Vec::new());
    let client = process.client();
    let refusal = |change: fn(&mut CertificateParams)| {
        connect(&client, &process.public.server_with(change)).unwrap_err()
    };

    let error = refusal(expired);
    assert!(
        matches!(
            error,
            Error::InvalidCertificate(CertificateError::ExpiredContext { .. })
        ),
        "{error:?}"
    );
    let error = refusal(wrong_name);
    assert!(
        matches!(
            error,
            Error::InvalidCertificate(CertificateError::NotValidForNameContext { .. })
        ),
        "{error:?}"
    );
    let error = refusal(|params| params.not_before = date_time_ymd(2090, 1, 1));
    assert!(
        matches!(
            error,
            Error::InvalidCertificate(CertificateError::NotValidYetContext { .. })
        ),
        "{error:?}"
    );
    let error = refusal(|params| {
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    });
    assert!(
        matches!(
            error,
            Error::InvalidCertificate(CertificateError::InvalidPurposeContext { .. })
        ),
        "{error:?}"
    );
    // Another authority that uses the name of the public one.
    let error = connect(&client, &Authority::new("Public Root").server()).unwrap_err();
    assert_eq!(
        error,
        Error::InvalidCertificate(CertificateError::BadSignature)
    );

    assert_eq!(process.readings(), 0);
}

#[test]
fn computers_list_refuses_a_wrong_name_and_an_expired_certificate() {
    let company = Authority::new("Company");
    let process = Process::with_list(vec![company.certificate()]);
    let client = process.client();

    // The second check's error, which says more than "unknown issuer".
    let error = connect(&client, &company.server_with(wrong_name)).unwrap_err();
    assert!(
        matches!(
            error,
            Error::InvalidCertificate(CertificateError::NotValidForNameContext { .. })
        ),
        "{error:?}"
    );
    assert_eq!(process.readings(), 1);

    let error = connect(&client, &company.server_with(expired)).unwrap_err();
    assert!(
        matches!(
            error,
            Error::InvalidCertificate(CertificateError::ExpiredContext { .. })
        ),
        "{error:?}"
    );

    assert!(!process.list.was_used());
    assert_eq!(process.log.lines(), [""; 0]);
}

/// Accepting the certificate isn't enough: the server must also hold its key.
#[test]
fn server_without_the_certificates_key_is_refused_with_both_versions() {
    let company = Authority::new("Company");
    let process = Process::with_list(vec![company.certificate()]);
    let mut thief = company.server();
    thief.key = company.server().key;

    for version in [&TLS12, &TLS13] {
        assert_eq!(
            connect_with(&process.client(), &thief, &[version]),
            Err(Error::InvalidCertificate(CertificateError::BadSignature))
        );
    }
}

#[test]
fn loader_that_hangs_refuses_after_the_limit_and_holds_up_nobody_else() {
    const LIMIT: Duration = Duration::from_secs(1);
    let company = Authority::new("Company");
    let certificates = vec![company.certificate()];
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let process = Process::new(LIMIT, move |_| {
        let _ = released.lock().unwrap().recv();
        good(&certificates)
    });

    let start = Instant::now();
    assert_unknown_issuer(connect(&process.client(), &company.server()));
    let first = start.elapsed();
    assert!(first >= LIMIT, "{first:?}");
    assert!(first < LIMIT * 5, "{first:?}");

    // The limit is over for this reading, so the next connection doesn't wait again.
    let start = Instant::now();
    assert_unknown_issuer(connect(&process.client(), &company.server()));
    let second = start.elapsed();
    assert!(second < LIMIT, "{second:?}");

    // Hours don't start a second reading while the first one runs.
    process.pass(7200);
    assert_unknown_issuer(connect(&process.client(), &company.server()));
    assert_eq!(process.readings(), 1);
    // What the built-in list knows doesn't notice any of this.
    connect(&process.client(), &process.public.server()).unwrap();

    // The late answer still counts.
    release.send(()).unwrap();
    process.wait_until_read(1);
    connect(&process.client(), &company.server()).unwrap();
    assert_eq!(process.readings(), 1);
    assert_eq!(
        process.log.lines(),
        [
            "WARN This computer's certificate list couldn't be read completely: it didn't answer \
             in time",
            USED
        ]
    );
}

#[test]
fn ten_connections_at_once_share_one_reading() {
    let company = Authority::new("Company");
    let certificates = vec![company.certificate()];
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let process = Process::new(NEVER_REACHED, move |_| {
        let _ = released.lock().unwrap().recv();
        good(&certificates)
    });

    let together = Barrier::new(11);
    thread::scope(|scope| {
        for _ in 0..10 {
            // A verifier for each connection.
            let client = process.client();
            let (together, company) = (&together, &company);
            scope.spawn(move || {
                together.wait();
                connect(&client, &company.server()).unwrap();
            });
        }
        together.wait();
        // Time for all of them to reach the reading. One that comes later than
        // that finds the finished list, which doesn't need a second one either.
        thread::sleep(Duration::from_millis(300));
        release.send(()).unwrap();
    });

    assert_eq!(process.readings(), 1);
}

#[test]
fn certificate_added_later_counts_after_a_minute_and_not_before() {
    let old = Authority::new("Old Company");
    let new = Authority::new("New Company");
    let (before, after) = (
        vec![old.certificate()],
        vec![old.certificate(), new.certificate()],
    );
    let process = Process::new(NEVER_REACHED, move |reading| {
        good(if reading == 1 { &before } else { &after })
    });
    let client = process.client();

    assert_unknown_issuer(connect(&client, &new.server()));
    process.pass(59);
    assert_unknown_issuer(connect(&client, &new.server()));
    assert_eq!(process.readings(), 1);

    // Time alone doesn't lead to a reading, only a refusal does.
    process.pass(1);
    connect(&client, &old.server()).unwrap();
    assert_eq!(process.readings(), 1);

    connect(&client, &new.server()).unwrap();
    assert_eq!(process.readings(), 2);
}

#[test]
fn empty_list_refuses_and_is_logged_once() {
    let process = Process::with_list(Vec::new());
    let company = Authority::new("Company");

    for _ in 0..2 {
        assert_unknown_issuer(connect(&process.client(), &company.server()));
        process.pass(60);
    }

    assert_eq!(process.readings(), 2);
    assert!(!process.list.was_used());
    assert_eq!(
        process.log.lines(),
        ["WARN This computer's certificate list couldn't be read completely: it came back empty"]
    );
}

#[test]
fn error_of_the_loader_refuses_and_is_logged_once() {
    let process = Process::new(NEVER_REACHED, |_| failed(&[], "access denied"));
    let company = Authority::new("Company");

    for _ in 0..3 {
        assert_unknown_issuer(connect(&process.client(), &company.server()));
        process.pass(60);
    }

    assert_eq!(process.readings(), 3);
    assert!(!process.list.was_used());
    assert_eq!(
        process.log.lines(),
        ["WARN This computer's certificate list couldn't be read completely: access denied"]
    );
}

#[test]
fn panic_of_the_loader_refuses_and_a_later_reading_works() {
    let company = Authority::new("Company");
    let certificates = vec![company.certificate()];
    let process = Process::new(NEVER_REACHED, move |reading| {
        assert_ne!(reading, 1, "the first reading panics on purpose");
        good(&certificates)
    });

    assert_unknown_issuer(connect(&process.client(), &company.server()));
    process.pass(60);
    connect(&process.client(), &company.server()).unwrap();
}

#[test]
fn damaged_certificates_dont_spoil_the_good_ones() {
    let company = Authority::new("Company");
    let damaged = CertificateDer::from(vec![0x30, 0x03, 0x01]);
    let process = Process::with_list(vec![damaged.clone(), company.certificate(), damaged]);

    connect(&process.client(), &company.server()).unwrap();
}

/// A process that knows `first` after its first reading and has just made a second one.
fn after_second_reading(
    first: &Authority,
    second: impl Fn() -> Loaded + Send + Sync + 'static,
) -> Process {
    let certificates = vec![first.certificate()];
    let process = Process::new(NEVER_REACHED, move |reading| match reading {
        1 => good(&certificates),
        _ => second(),
    });
    connect(&process.client(), &first.server()).unwrap();
    process.pass(60);
    let stranger = Authority::new("Stranger").server();
    assert_unknown_issuer(connect(&process.client(), &stranger));
    assert_eq!(process.readings(), 2);
    process
}

#[test]
fn later_error_without_certificates_keeps_the_earlier_list() {
    let company = Authority::new("Company");
    let process = after_second_reading(&company, || failed(&[], "access denied"));

    connect(&process.client(), &company.server()).unwrap();
}

#[test]
fn later_error_with_certificates_adds_them_to_the_earlier_list() {
    let company = Authority::new("Company");
    let other = Authority::new("Other Company");
    let certificates = vec![other.certificate()];
    let process = after_second_reading(&company, move || {
        failed(&certificates, "one part is missing")
    });

    connect(&process.client(), &company.server()).unwrap();
    connect(&process.client(), &other.server()).unwrap();
}

/// On macOS a certificate service that can't be reached gives such an answer.
#[test]
fn later_empty_list_without_an_error_keeps_the_earlier_list() {
    let company = Authority::new("Company");
    let process = after_second_reading(&company, Loaded::default);

    connect(&process.client(), &company.server()).unwrap();
}

#[test]
fn later_list_without_an_error_replaces_the_earlier_one() {
    let company = Authority::new("Company");
    let other = Authority::new("Other Company");
    let certificates = vec![other.certificate()];
    let process = after_second_reading(&company, move || good(&certificates));

    assert_unknown_issuer(connect(&process.client(), &company.server()));
    connect(&process.client(), &other.server()).unwrap();
}

#[test]
fn use_of_the_computers_list_is_flagged_and_logged_once_without_details() {
    let company = Authority::new("Company");
    let process = Process::with_list(vec![company.certificate()]);

    // Neither a refusal nor a certificate of the built-in list counts as a use.
    let stranger = Authority::new("Stranger").server();
    assert_unknown_issuer(connect(&process.client(), &stranger));
    connect(&process.client(), &process.public.server()).unwrap();
    assert!(!process.list.was_used());
    assert_eq!(process.log.lines(), [""; 0]);

    for _ in 0..2 {
        connect(&process.client(), &company.server()).unwrap();
        assert!(process.list.was_used());
        assert_eq!(process.log.lines(), [USED]);
    }
}

#[test]
fn all_roots_joins_both_lists_without_duplicates() {
    let public = Authority::new("Public Root").certificate();
    let company = Authority::new("Company").certificate();
    let process = Process::with_list(vec![company.clone(), public.clone(), company.clone()]);
    let built_in = [public.clone()];

    for _ in 0..2 {
        let all = process.list.with_built_in(&built_in);
        assert_eq!(all, [public.clone(), company.clone()]);
    }

    assert_eq!(process.readings(), 1);
    assert!(!process.list.was_used());
}

#[test]
fn all_roots_is_the_built_in_list_when_the_loader_hangs() {
    let (_release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let process = Process::new(Duration::from_millis(100), move |_| {
        let _ = released.lock().unwrap().recv();
        Loaded::default()
    });
    let built_in = [Authority::new("Public Root").certificate()];

    assert_eq!(process.list.with_built_in(&built_in), built_in);
}

#[test]
fn without_a_native_loader_only_the_built_in_roots_count() {
    let clock = || panic!("a list without a loader should not schedule a reading");
    let list = ComputerList::new(None, Box::new(clock), NEVER_REACHED);
    let built_in = built_in_certificates();
    assert_eq!(list.with_built_in(&built_in), built_in);
    assert!(list.newer_than(0).is_none());
    assert!(!list.was_used());
}

fn as_anchors<'a>(
    certificates: impl IntoIterator<Item = &'a CertificateDer<'static>>,
) -> Vec<TrustAnchor<'static>> {
    let mut store = RootCertStore::empty();
    for certificate in certificates {
        store.add(certificate.clone()).unwrap();
    }
    store.roots
}

fn same_authority(one: &TrustAnchor<'_>, other: &TrustAnchor<'_>) -> bool {
    one.subject == other.subject && one.subject_public_key_info == other.subject_public_key_info
}

/// `verifier` uses Mozilla's list as trust anchors, `all_roots` as certificates.
/// They come from two crates, and this fails when only one of them is updated.
#[test]
fn both_forms_of_the_built_in_list_hold_the_same_authorities() {
    let anchors = built_in_roots().roots;
    let certificates = as_anchors(webpki_root_certs::TLS_SERVER_ROOT_CERTS);

    assert!(anchors.len() > 100, "{}", anchors.len());
    assert_eq!(anchors.len(), certificates.len());
    for anchor in &anchors {
        assert!(
            certificates.iter().any(|c| same_authority(c, anchor)),
            "only an anchor: {:?}",
            anchor.subject
        );
    }
}

#[test]
fn all_roots_has_every_built_in_authority_except_those_with_a_domain_limit() {
    let certificates = built_in_certificates();
    let given = as_anchors(&certificates);

    let mut limited = 0;
    for anchor in webpki_roots::TLS_SERVER_ROOTS {
        let is_limited = anchor.name_constraints.is_some();
        limited += usize::from(is_limited);
        assert_eq!(
            given.iter().any(|c| same_authority(c, anchor)),
            !is_limited,
            "{:?}",
            anchor.subject
        );
    }
    assert!(limited > 0, "nothing in this list shows the difference");

    // The computer's own list may still add one of them.
    let left_out = webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .find(|certificate| !certificates.contains(certificate))
        .unwrap();
    let process = Process::with_list(vec![left_out.clone()]);
    assert!(process.list.with_built_in(&certificates).contains(left_out));
}

/// Run it with `cargo test -p cortexkit-tls -- --ignored --nocapture`.
#[test]
#[ignore = "reads this computer's real list"]
#[cfg(not(target_os = "android"))]
fn this_computers_real_list() {
    let start = Instant::now();
    let loaded = load_native();
    println!(
        "{} certificates in {:?}, errors: {:?}",
        loaded.certificates.len(),
        start.elapsed(),
        loaded.errors
    );
    assert!(!loaded.certificates.is_empty());
}

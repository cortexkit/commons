#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "self_confine/unix.rs"]
mod unix;

fn main() {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    unix::run();
    #[cfg(windows)]
    if std::env::args()
        .skip(1)
        .all(|arg| "self_confine_not_available".contains(&arg))
    {
        use cortexkit_sandbox::{confine_self_to_open_files, open_files, SelfConfineError};
        assert!(matches!(
            confine_self_to_open_files(),
            Err(SelfConfineError::NotAvailable)
        ));
        assert_eq!(
            open_files().unwrap_err().kind(),
            std::io::ErrorKind::Unsupported
        );
        println!("test self_confine_not_available ... ok");
    }
}

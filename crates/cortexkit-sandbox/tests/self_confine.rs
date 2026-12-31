#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "self_confine/unix.rs"]
mod unix;

fn main() {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    unix::run();
    #[cfg(windows)]
    {
        const NAME: &str = "self_confine_not_available";
        let args: Vec<_> = std::env::args().skip(1).collect();
        let flag = |name: &str| args.iter().any(|arg| arg == name);
        // "terse" is the value of nextest's --format, not a filter.
        let mut filters = args
            .iter()
            .filter(|arg| !arg.starts_with('-') && *arg != "terse")
            .peekable();
        let chosen = filters.peek().is_none() || filters.any(|arg| NAME.contains(arg.as_str()));
        if flag("--ignored") || !chosen {
            return;
        }
        // nextest asks for the names before it runs one of them.
        if flag("--list") {
            println!("{NAME}: test");
            return;
        }
        use cortexkit_sandbox::{confine_self_to_open_files, open_files, SelfConfineError};
        assert!(matches!(
            confine_self_to_open_files(),
            Err(SelfConfineError::NotAvailable)
        ));
        assert_eq!(
            open_files().unwrap_err().kind(),
            std::io::ErrorKind::Unsupported
        );
        println!("test {NAME} ... ok");
    }
}

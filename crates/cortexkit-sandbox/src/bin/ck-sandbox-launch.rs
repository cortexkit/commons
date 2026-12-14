use cortexkit_sandbox::SANDBOX_UNAVAILABLE_EXIT_CODE;

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn main() {
    // This dedicated, single-threaded process owns the inherited descriptors.
    let result =
        unsafe { cortexkit_sandbox::run_launcher(std::env::args_os().skip(1), &[], false) };
    if let Err(reason) = result {
        eprintln!("ck-sandbox-launch: {reason}");
        std::process::exit(SANDBOX_UNAVAILABLE_EXIT_CODE);
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {
    eprintln!("ck-sandbox-launch: unsupported_platform");
    std::process::exit(SANDBOX_UNAVAILABLE_EXIT_CODE);
}

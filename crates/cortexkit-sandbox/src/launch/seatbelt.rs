//! Minimal macOS Seatbelt binding for the sandbox launcher.
//!
//! This module contains the entire unsafe FFI surface. `apply()` constructs a
//! NUL-free profile, passes stable pointers to `sandbox_init`, and frees only
//! error buffers allocated by that API.

#[cfg(any(target_os = "macos", test))]
use super::{after_apply, check_denies, AppliedChecks, LaunchEvent, LaunchHooks, Rejected};
use crate::{
    DeleteRule, NetworkPolicy, ReadPolicy, ReadableNames, SandboxOptionalRules, SandboxProfile,
};
#[cfg(any(target_os = "macos", test))]
use crate::{NativeBackend, SignalScope};
use std::collections::BTreeSet;
#[cfg(target_os = "macos")]
use std::ffi::{CStr, CString};
#[cfg(target_os = "macos")]
use std::os::raw::c_char;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::ptr;

#[cfg(target_os = "macos")]
mod target;
#[cfg(target_os = "macos")]
pub(super) use target::prepare_target;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn sandbox_init(profile: *const c_char, flags: u64, errorbuf: *mut *mut c_char) -> i32;
    fn sandbox_free_error(errorbuf: *mut c_char);
}

#[cfg(target_os = "macos")]
pub(crate) fn apply_native(source: String) -> Result<(), String> {
    let source = CString::new(source)
        .map_err(|_| "generated Seatbelt profile contains a NUL byte".to_string())?;
    let mut error_buffer = ptr::null_mut();

    // SAFETY: `source` is a live NUL-terminated string, flags=0 selects raw
    // profile mode, and `error_buffer` is a valid out-pointer.
    let result = unsafe { sandbox_init(source.as_ptr(), 0, &mut error_buffer) };
    if result == 0 {
        return Ok(());
    }

    let message = if error_buffer.is_null() {
        format!("sandbox_init returned error code {result}")
    } else {
        // SAFETY: sandbox_init documents a NUL-terminated error string on
        // failure, owned by the sandbox API and released below.
        let message = unsafe { CStr::from_ptr(error_buffer) }
            .to_string_lossy()
            .into_owned();
        // SAFETY: this non-null pointer came directly from sandbox_init.
        unsafe { sandbox_free_error(error_buffer) };
        message
    };
    Err(message)
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn apply_with(
    profile: &SandboxProfile,
    rules: Option<&SandboxOptionalRules>,
    exec_reads: &[PathBuf],
    hooks: &mut dyn LaunchHooks,
    install: impl FnOnce(String) -> Result<(), String>,
) -> Result<(), Rejected> {
    (match rules {
        Some(rules) => render(profile, Some(rules), exec_reads),
        None => render_profile_with_exec(profile, exec_reads),
    })
    .and_then(install)
    .map_err(|error| Rejected::rule(format!("failed to apply Seatbelt profile: {error}")))?;
    if rules
        .and_then(|rules| rules.delete.as_ref())
        .is_some_and(|rule| !rule.is_empty())
    {
        hooks.report(&LaunchEvent::DeleteProtection { applied: true });
    }
    if profile.scope_signals {
        hooks.report(&LaunchEvent::SignalScope {
            backend: NativeBackend::Seatbelt,
            scope: SignalScope::SameCommand,
        });
    }
    let checks = AppliedChecks::new(profile, false);
    check_denies(hooks, &checks)?;
    after_apply(hooks, &checks)
}

/// Render the launch profile without applying it or adding target-specific
/// read grants. Use [`render_profile_with_exec`] to include those grants.
#[cfg(any(test, feature = "test-support"))]
pub fn render_profile(profile: &SandboxProfile) -> Result<String, String> {
    render_profile_with_exec(profile, &[])
}

/// Render the launch profile with the specified executable/interpreter reads.
pub fn render_profile_with_exec(
    profile: &SandboxProfile,
    exec_reads: &[PathBuf],
) -> Result<String, String> {
    render(profile, None, exec_reads)
}

/// Validate and render v2 Seatbelt policy without installing it. Executable
/// and interpreter read grants, if needed, are supplied by the caller.
#[cfg(feature = "test-support")]
pub fn render_profile_v2(
    profile: &SandboxProfile,
    rules: &SandboxOptionalRules,
    exec_reads: &[PathBuf],
) -> Result<String, String> {
    let profile = profile
        .clone()
        .canonicalize_for_launch()
        .map_err(|error| error.to_string())?;
    let mut rules = rules.clone();
    rules
        .canonicalize(&profile)
        .map_err(|error| error.to_string())?;
    render(&profile, Some(&rules), exec_reads)
}

pub(super) fn render(
    profile: &SandboxProfile,
    rules: Option<&SandboxOptionalRules>,
    exec_reads: &[PathBuf],
) -> Result<String, String> {
    let mut source = match profile.reads {
        ReadPolicy::AllowList => render_allow_list_profile(profile, exec_reads)?,
        ReadPolicy::DenyList => render_relaxed_profile(profile)?,
    };
    if let Some(rules) = rules {
        render_nested_socket_scopes(&mut source, rules)?;
        if rules.deny_app_launch {
            // LaunchServices and the receiver of an Apple event start programs
            // for the caller, and those don't inherit its sandbox. launchd
            // needs no rule: it refuses jobs from a sandboxed process.
            source.push_str("(deny lsopen)\n(deny appleevent-send)\n");
        }
        if profile.reads == ReadPolicy::DenyList {
            render_loopback_denies(&mut source, profile);
        }
    }
    if profile.network == NetworkPolicy::Off {
        // Only the explicit v2 loopback exceptions may reopen an outbound port.
        source.push_str("(deny network*)\n");
    }
    if let Some(rules) = rules {
        for port in &rules.loopback_tcp_connect_allow {
            source.push_str(&format!(
                "(allow network-outbound (remote tcp \"localhost:{port}\"))\n"
            ));
        }
        if rules.allow_ps {
            // The only program that leaves the sandbox. The path is on the sealed
            // system volume, so nothing else can take its place.
            source.push_str("(allow process-exec (literal \"/bin/ps\") (with no-sandbox))\n");
        }
        if let Some(delete) = rules.delete.as_ref().filter(|rule| !rule.is_empty()) {
            render_delete_rule(&mut source, delete)?;
        }
        render_ancestor_unlink_denies(&mut source, rules.read_only_files.iter())?;
        for path in &rules.read_only_files {
            let path = escape_path(path)?;
            source.push_str(&format!("(allow file-read* (literal \"{path}\"))\n(deny file-write* (literal \"{path}\"))\n"));
        }
    }
    Ok(source)
}

fn render_delete_rule(source: &mut String, rule: &DeleteRule) -> Result<(), String> {
    // An exception subtracts from this deny; it must not grant an unlink that
    // the profile's write allowlist or another deny would otherwise refuse.
    for root in &rule.within {
        source.push_str(&format!(
            "(deny file-write-unlink (require-all (subpath \"{}\")",
            escape_path(root)?
        ));
        for folder in &rule.allow {
            let folder = escape_path(folder)?;
            source.push_str(&format!(
                " (require-not (require-all (subpath \"{folder}\") (require-not (literal \"{folder}\"))))"
            ));
        }
        for folder in &rule.hidden_in {
            let text = folder.to_str().ok_or("Seatbelt delete path is not UTF-8")?;
            // Validate before writing a regex literal; unlike Scheme strings,
            // these literals retain backslashes for the regex engine.
            escape_path(folder)?;
            let text = regex::escape(text.trim_end_matches('/')).replace('"', "\\\"");
            source.push_str(&format!(
                " (require-not (regex #\"^{text}/\\.[^/]+($|/)\"))"
            ));
        }
        source.push_str("))\n");
    }
    let mut fixed = BTreeSet::new();
    for root in &rule.within {
        fixed.extend(root.ancestors());
        for closed in &rule.deny {
            if closed.starts_with(root) || root.starts_with(closed) {
                let closed = if root.starts_with(closed) {
                    root
                } else {
                    closed
                };
                source.push_str(&format!(
                    "(deny file-write-unlink (subpath \"{}\"))\n",
                    escape_path(closed)?
                ));
                fixed.extend(closed.ancestors().take_while(|path| path.starts_with(root)));
            }
        }
    }
    for path in fixed {
        source.push_str(&format!(
            "(deny file-write-unlink (literal \"{}\"))\n",
            escape_path(path)?
        ));
    }
    Ok(())
}

fn render_allow_list_profile(
    profile: &SandboxProfile,
    exec_reads: &[PathBuf],
) -> Result<String, String> {
    let mut source = String::from(
        "(version 1)\n(allow default)\n(deny file-write*)\n(allow file-write* (literal \"/dev/null\"))\n",
    );
    render_signal_scope(&mut source, profile);
    render_process_inspection_deny(&mut source, profile);

    for root in profile.write_allow_roots() {
        source.push_str(&format!(
            "(allow file-write* (subpath \"{}\"))\n",
            escape_path(root)?
        ));
    }
    for file in &profile.writable_files {
        source.push_str(&format!(
            "(allow file-write* (literal \"{}\"))\n",
            escape_path(file)?
        ));
    }
    for path in &profile.write_deny {
        source.push_str(&format!(
            "(deny file-write* (subpath \"{}\"))\n",
            escape_path(path)?
        ));
    }
    for path in &profile.write_deny_nested {
        // The caller can request a case-insensitive match for a name
        // that is still absent when the launcher resolves the path.
        let filter = if profile.case_insensitive_nested_write_denies {
            relaxed_filter(path, false)?
        } else {
            format!("(subpath \"{}\")", escape_path(path)?)
        };
        source.push_str(&format!("(deny file-write* {filter})\n"));
    }
    render_data_denies(
        &mut source,
        "file-write*",
        &profile.data_policy.deny,
        &profile.data_policy.write_allow,
        &profile.writable_files,
    )?;
    if profile.enforce_macos_read_allow_list {
        render_read_grants(&mut source, profile, exec_reads)?;
    }
    let reads = profile
        .data_policy
        .read_allow
        .iter()
        .chain(&profile.data_policy.read_files)
        .cloned()
        .collect::<Vec<_>>();
    let read_files = profile
        .writable_files
        .iter()
        .chain(&profile.data_policy.read_files)
        .cloned()
        .collect::<Vec<_>>();
    render_data_denies(
        &mut source,
        "file-read*",
        &profile.data_policy.deny,
        &reads,
        &read_files,
    )?;
    render_named_reads(&mut source, profile)?;
    // Git resolves the cwd by statting each ancestor. Permit metadata on the
    // exact exception's ancestor chain, not directory contents or sibling data.
    for allow in profile
        .data_policy
        .read_allow
        .iter()
        .chain(&profile.data_policy.read_files)
        .chain(&profile.data_policy.read_metadata_allow)
    {
        for ancestor in allow.ancestors() {
            if profile
                .data_policy
                .deny
                .iter()
                .any(|deny| ancestor.starts_with(deny))
                && !profile
                    .read_deny
                    .iter()
                    .any(|deny| ancestor.starts_with(deny))
            {
                source.push_str(&format!(
                    "(allow file-read-metadata (literal \"{}\"))\n",
                    escape_path(ancestor)?
                ));
            }
        }
    }
    let read_ops = if profile.deny_writes_to_read_denied {
        "file-read* file-write*"
    } else {
        "file-read*"
    };
    for path in &profile.read_deny {
        source.push_str(&format!(
            "(deny {read_ops} ({} \"{}\"))\n",
            read_path_filter(path),
            escape_path(path)?
        ));
    }
    render_prefix_denies(&mut source, profile)?;
    render_ancestor_unlink_denies(&mut source, all_file_denies(profile))?;
    render_socket_denies(&mut source, profile)?;

    render_loopback_denies(&mut source, profile);
    render_deny_check_metadata(&mut source, profile)?;

    render_keychain_denies(&mut source, profile)?;
    Ok(source)
}

fn render_read_grants(
    source: &mut String,
    profile: &SandboxProfile,
    exec_reads: &[PathBuf],
) -> Result<(), String> {
    source.push_str("(deny file-read*)\n");

    let shared_caches = [
        "/System/Library/dyld",
        "/System/Cryptexes/OS/System/Library/dyld",
        "/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld",
    ];
    // Apple's dyld-support.sb lets dyld open directories above the cryptex
    // mount points. libignition also opens / as its openat root. Permit only
    // exact directory reads rather than granting the system or preboot trees.
    let cache_ancestors: BTreeSet<_> = shared_caches
        .iter()
        .flat_map(|path| Path::new(path).ancestors().skip(1))
        .collect();
    for path in cache_ancestors {
        source.push_str(&format!(
            "(allow file-read* (literal \"{}\"))\n",
            escape_path(path)?
        ));
    }

    // From system.sb: system libraries (including dyld and libSystem),
    // framework roots, timezone data, and the standard device nodes. Use
    // bsd.sb's catalog path instead of allowing all of /usr/share.
    for path in shared_caches.into_iter().chain([
        "/usr/lib",
        "/System/Library/Frameworks",
        "/System/Library/PrivateFrameworks",
        "/System/Library/SubFrameworks",
        "/usr/share/locale",
        "/usr/share/nls",
        "/usr/share/zoneinfo",
        "/usr/share/zoneinfo.default",
        "/private/var/db/timezone",
    ]) {
        source.push_str(&format!("(allow file-read* (subpath \"{path}\"))\n"));
    }
    for path in ["/dev/null", "/dev/random", "/dev/urandom", "/dev/zero"] {
        source.push_str(&format!("(allow file-read* (literal \"{path}\"))\n"));
    }
    // system.sb allows metadata on these system symlinks so they can be resolved.
    for path in ["/etc", "/tmp", "/var", "/private/etc/localtime"] {
        source.push_str(&format!(
            "(allow file-read-metadata (literal \"{path}\"))\n"
        ));
    }
    for path in exec_reads.iter().chain(&profile.data_policy.read_files) {
        source.push_str(&format!(
            "(allow file-read* (literal \"{}\"))\n",
            escape_path(path)?
        ));
    }
    for path in profile
        .read_allow
        .iter()
        .chain(&profile.data_policy.read_allow)
    {
        let filter = if profile.writable_files.contains(path) {
            // Exact-file exceptions can be absent, but never grant descendants.
            "literal"
        } else {
            match path.metadata() {
                Ok(metadata) if metadata.is_dir() => "subpath",
                Ok(_) => "literal",
                Err(error)
                    if error.kind() == std::io::ErrorKind::NotFound
                        && profile.read_allow_listed.contains(path) =>
                {
                    continue;
                }
                Err(error) => {
                    return Err(format!(
                        "cannot inspect read grant {}: {error}",
                        path.display()
                    ))
                }
            }
        };
        source.push_str(&format!(
            "(allow file-read* ({filter} \"{}\"))\n",
            escape_path(path)?
        ));
    }
    for path in &profile.data_policy.read_metadata_allow {
        source.push_str(&format!(
            "(allow file-read-metadata (literal \"{}\"))\n",
            escape_path(path)?
        ));
    }
    Ok(())
}

fn render_relaxed_profile(profile: &SandboxProfile) -> Result<String, String> {
    let mut source = String::from("(version 1)\n(allow default)\n");
    render_signal_scope(&mut source, profile);
    render_process_inspection_deny(&mut source, profile);
    for path in &profile.write_deny {
        if profile.deny_writes_to_read_denied && profile.read_deny.contains(path) {
            // The combined rule below already denies this write.
            continue;
        }
        source.push_str(&format!(
            "(deny file-write* {})\n",
            relaxed_filter(path, false)?
        ));
    }
    if !profile.deny_writes_to_read_denied {
        render_ancestor_unlink_denies(&mut source, all_file_denies(profile))?;
    }
    let read_ops = if profile.deny_writes_to_read_denied {
        "file-read* file-write*"
    } else {
        "file-read*"
    };
    for path in &profile.read_deny {
        source.push_str(&format!(
            "(deny {read_ops} {})\n",
            relaxed_filter(path, false)?
        ));
    }
    render_prefix_denies(&mut source, profile)?;
    if profile.deny_writes_to_read_denied {
        render_ancestor_unlink_denies(
            &mut source,
            profile
                .read_deny
                .iter()
                .chain(&profile.deny_prefixes)
                .chain(&profile.write_deny)
                .chain(&profile.write_deny_nested)
                .chain(&profile.data_policy.deny)
                .chain(&profile.keychain_deny),
        )?;
    }
    let writes = profile
        .write_allow_roots()
        .into_iter()
        .map(Path::to_path_buf)
        .chain(profile.writable_files.iter().cloned())
        .collect::<Vec<_>>();
    render_relaxed_scopes(
        &mut source,
        "file-write*",
        &profile.write_deny_nested,
        &writes,
        &profile.writable_files,
        &profile.writable_roots,
    )?;
    render_relaxed_scopes(
        &mut source,
        "file-write*",
        &profile.data_policy.deny,
        &profile.data_policy.write_allow,
        &profile.writable_files,
        &[],
    )?;
    let reads = profile
        .data_policy
        .read_allow
        .iter()
        .chain(&profile.data_policy.read_files)
        .cloned()
        .collect::<Vec<_>>();
    let read_files = profile
        .writable_files
        .iter()
        .chain(&profile.data_policy.read_files)
        .cloned()
        .collect::<Vec<_>>();
    render_relaxed_scopes(
        &mut source,
        "file-read*",
        &profile.data_policy.deny,
        &reads,
        &read_files,
        &[],
    )?;
    render_named_reads(&mut source, profile)?;
    for allow in profile
        .data_policy
        .read_allow
        .iter()
        .chain(&profile.data_policy.read_files)
        .chain(&profile.data_policy.read_metadata_allow)
    {
        for ancestor in allow.ancestors() {
            if profile
                .data_policy
                .deny
                .iter()
                .any(|deny| ancestor.starts_with(deny))
                && !profile
                    .read_deny
                    .iter()
                    .any(|deny| ancestor.starts_with(deny))
            {
                source.push_str(&format!(
                    "(allow file-read-metadata (literal \"{}\"))\n",
                    escape_path(ancestor)?
                ));
            }
        }
    }
    render_deny_check_metadata(&mut source, profile)?;
    render_socket_denies(&mut source, profile)?;
    render_keychain_denies(&mut source, profile)?;
    Ok(source)
}

fn all_file_denies(profile: &SandboxProfile) -> impl Iterator<Item = &std::path::PathBuf> {
    profile
        .write_deny
        .iter()
        .chain(&profile.write_deny_nested)
        .chain(&profile.deny_prefixes)
        .chain(&profile.read_deny)
        .chain(&profile.data_policy.deny)
        .chain(&profile.keychain_deny)
}

fn render_ancestor_unlink_denies<'a>(
    source: &mut String,
    denies: impl Iterator<Item = &'a std::path::PathBuf>,
) -> Result<(), String> {
    // Path-based denies must survive renaming any enclosing directory, including
    // parents of private files outside the usual credential and store locations.
    let ancestors = denies
        .flat_map(|path| path.ancestors().skip(1))
        .collect::<std::collections::BTreeSet<_>>();
    for ancestor in ancestors {
        source.push_str(&format!(
            "(deny file-write-unlink (literal \"{}\"))\n",
            escape_path(ancestor)?
        ));
    }
    Ok(())
}

fn render_prefix_denies(source: &mut String, profile: &SandboxProfile) -> Result<(), String> {
    for path in &profile.deny_prefixes {
        source.push_str(&format!(
            "(deny file-read* file-write* {})\n",
            relaxed_filter(path, true)?
        ));
    }
    Ok(())
}

fn render_socket_denies(source: &mut String, profile: &SandboxProfile) -> Result<(), String> {
    for path in &profile.socket_deny {
        source.push_str(&format!(
            "(deny network-outbound (path \"{}\"))\n",
            escape_path(path)?
        ));
    }
    Ok(())
}

fn render_loopback_denies(source: &mut String, profile: &SandboxProfile) {
    for port in &profile.loopback_tcp_connect_deny {
        source.push_str(&format!(
            "(deny network-outbound (remote tcp \"localhost:{port}\"))\n"
        ));
    }
}

fn render_nested_socket_scopes(
    source: &mut String,
    rules: &SandboxOptionalRules,
) -> Result<(), String> {
    let regex_literal = |text: &str| {
        regex::escape(text)
            .replace("\\.", "[.]")
            .replace("\\-", "-")
            .replace('"', "\\\"")
    };
    for scope in &rules.nested_socket_scopes {
        let directory = scope
            .directory
            .to_str()
            .ok_or("nested socket scope directory is not UTF-8")?;
        if directory.chars().any(char::is_control) {
            return Err("nested socket scope directory contains a control character".into());
        }
        let root = regex_literal(directory.trim_end_matches('/'));
        let prefix = regex_literal(&scope.folder_prefix);
        let name = regex_literal(&scope.endpoint_name);
        source.push_str(&format!("(deny network-outbound (require-all (remote unix-socket (path-regex #\"^{root}/{prefix}[^/]*/{name}$\"))"));
        for path in &scope.allowed {
            source.push_str(&format!(" (require-not (path \"{}\"))", escape_path(path)?));
        }
        source.push_str("))\n");
    }
    Ok(())
}

fn render_process_inspection_deny(source: &mut String, profile: &SandboxProfile) {
    if profile.deny_process_inspection {
        source.push_str("(deny mach-priv-task-port)\n");
    }
}

#[cfg(test)]
#[test]
fn task_ports_are_denied_only_when_requested() {
    let root = tempfile::tempdir().unwrap();
    let mut profile = SandboxProfile::build(
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        root.path().to_owned(),
    )
    .unwrap();
    for mode in [ReadPolicy::AllowList, ReadPolicy::DenyList] {
        profile.reads = mode;
        profile.deny_process_inspection = false;
        let ordinary = render_profile(&profile).unwrap();
        assert!(!ordinary.contains("mach-priv-task-port"));
        profile.deny_process_inspection = true;
        let secret = render_profile(&profile).unwrap();
        assert!(secret.contains("(deny mach-priv-task-port)\n"));
        assert_eq!(secret.replace("(deny mach-priv-task-port)\n", ""), ordinary);
    }
}

fn render_signal_scope(source: &mut String, profile: &SandboxProfile) {
    if !profile.scope_signals {
        return;
    }
    // Separate sandbox_init calls do not share a signal domain, even with an
    // identical profile. Host-side cancellation remains available across
    // commands; a command may signal only processes in its own sandbox.
    source.push_str("(deny signal)\n(allow signal (target same-sandbox))\n");
    // Signal 0 existence probes deliver no signal; scripts use their success
    // to judge liveness, including for processes outside this command.
    source.push_str("(allow signal (signal-number 0))\n");
}

const KEYCHAIN_ITEM_SERVICES: &[&str] = &[
    "com.apple.SecurityServer",           // File-based keychains (securityd).
    "com.apple.securityd.xpc",            // Data-protection keychain (secd).
    "com.apple.securityd.systemkeychain", // System-keychain service in recovery.
];

fn render_keychain_item_denies(source: &mut String) {
    // Deny item lookups without denying trust evaluation or code signing.
    for service in KEYCHAIN_ITEM_SERVICES {
        source.push_str(&format!("(deny mach-lookup (global-name \"{service}\"))\n"));
    }
}

fn render_keychain_denies(source: &mut String, profile: &SandboxProfile) -> Result<(), String> {
    render_keychain_item_denies(source);
    render_socket_scope(source, profile)?;
    if profile.deny_authorization_services {
        for service in [
            "com.apple.authd",                // Authorization Services rights and interaction.
            "com.apple.security.agent",       // Keychain unlock / ACL prompts.
            "com.apple.security.agent.login", // Privileged login-session agent.
            "com.apple.security.authhost",    // Authorization mechanism host.
            "com.apple.security.authtrampoline", // Authorization execution trampoline.
        ] {
            source.push_str(&format!("(deny mach-lookup (global-name \"{service}\"))\n"));
        }
    }
    // Keep these last: neither writable project roots nor private-store read
    // exceptions may reopen a keychain directory. Match case aliases as well.
    for path in &profile.keychain_deny {
        source.push_str(&format!(
            "(deny file-read* file-write* {})\n",
            relaxed_filter(path, false)?
        ));
    }
    Ok(())
}

fn render_socket_scope(source: &mut String, profile: &SandboxProfile) -> Result<(), String> {
    let Some(scope) = &profile.socket_scope else {
        return Ok(());
    };
    let root = scope
        .directory
        .to_str()
        .ok_or("socket scope directory is not UTF-8")?;
    if root
        .chars()
        .chain(scope.denied_suffix.chars())
        .any(char::is_control)
    {
        return Err("socket scope contains a control character".into());
    }
    let root = regex::escape(root).replace('"', "\\\"");
    let suffix = regex::escape(&scope.denied_suffix)
        .replace("\\.", "[.]")
        .replace("\\-", "-")
        .replace('"', "\\\"");
    source.push_str(&format!("(deny network-outbound (require-all (remote unix-socket (path-regex #\"^{root}/[^/]+{suffix}$\"))"));
    for path in &scope.allowed {
        source.push_str(&format!(" (require-not (path \"{}\"))", escape_path(path)?));
    }
    source.push_str("))\n");
    Ok(())
}

/// The deny check can resolve the path without granting file contents.
fn render_deny_check_metadata(source: &mut String, profile: &SandboxProfile) -> Result<(), String> {
    for path in &profile.must_be_denied_after_apply {
        for ancestor in path.ancestors() {
            source.push_str(&format!(
                "(allow file-read-metadata (literal \"{}\"))\n",
                escape_path(ancestor)?
            ));
        }
    }
    Ok(())
}
fn render_relaxed_scopes(
    source: &mut String,
    operation: &str,
    denies: &[std::path::PathBuf],
    allows: &[std::path::PathBuf],
    files: &[std::path::PathBuf],
    equal_roots: &[std::path::PathBuf],
) -> Result<(), String> {
    for deny in denies {
        source.push_str(&format!(
            "(deny {operation} (require-all {}",
            relaxed_filter(deny, false)?
        ));
        for allow in allows
            .iter()
            // Only checkout exceptions may equal a denied directory, such as ~/Work.
            // Unrelated nested repos then belong to that checkout; linked siblings
            // retain their own denies. Private-store allows stay strict descendants.
            .filter(|allow| {
                allow.starts_with(deny) && (*allow != deny || equal_roots.contains(allow))
            })
        {
            let filter = if files.contains(allow) {
                format!("(literal \"{}\")", escape_path(allow)?)
            } else {
                relaxed_filter(allow, false)?
            };
            source.push_str(&format!(" (require-not {filter})"));
        }
        source.push_str("))\n");
    }
    Ok(())
}

/// Canonicalize before rendering, then also match ASCII case aliases for
/// missing filenames on case-insensitive volumes (for example .SSH).
fn relaxed_filter(path: &Path, prefix: bool) -> Result<String, String> {
    let text = path
        .to_str()
        .ok_or_else(|| "Seatbelt path is not UTF-8".to_string())?;
    let mut pattern = String::from("^");
    for character in text.chars() {
        if character.is_control() {
            return Err(format!(
                "Seatbelt path contains a control character: {text:?}"
            ));
        } else if character == '"' {
            pattern.push_str("\\\"");
        } else if character.is_ascii_alphabetic() {
            pattern.push_str(&format!(
                "[{}{}]",
                character.to_ascii_lowercase(),
                character.to_ascii_uppercase()
            ));
        } else {
            pattern.push_str(&regex::escape(&character.to_string()));
        }
    }
    pattern.push_str(if prefix { "[^/]*($|/)" } else { "($|/)" });
    // Seatbelt profile syntax #"..." retains regex backslashes. Ordinary escaping would
    // turn \. into \\. and match a backslash instead of a literal dot.
    Ok(format!("(regex #\"{pattern}\")"))
}

fn named_read_pattern(names: &ReadableNames) -> Result<String, String> {
    let text = names
        .dir
        .to_str()
        .ok_or("Seatbelt named-read directory is not UTF-8")?;
    if text.chars().any(char::is_control) {
        return Err("Seatbelt named-read directory contains a control character".into());
    }
    let join = |names: &[String]| {
        names
            .iter()
            .map(|name| regex::escape(name))
            .collect::<Vec<_>>()
            .join("|")
    };
    let id = format!(
        "{}{}",
        regex::escape(&names.prefix).replace("\\-", "-"),
        "[0-9a-f]".repeat(names.hex_digits)
    );
    let mut layouts = Vec::new();
    if !names.directory_names.is_empty() {
        layouts.push(format!("{id}/({})", join(&names.directory_names)));
    }
    if !names.flat_names.is_empty() {
        layouts.push(format!("{id}\\.({})", join(&names.flat_names)));
    }
    Ok(format!("^{}/({})$", regex::escape(text), layouts.join("|")))
}

fn render_named_reads(source: &mut String, profile: &SandboxProfile) -> Result<(), String> {
    let Some(names) = &profile.data_policy.readable_names_in else {
        return Ok(());
    };
    // This allow must follow the storage denies. Only registered readable names
    // match; resolved symlink targets outside the session do not match the regex.
    if names.directory_names.is_empty() && names.flat_names.is_empty() {
        return Ok(());
    }
    let pattern = named_read_pattern(names)?.replace('"', "\\\"");
    source.push_str(&format!(
        "(allow file-read* (require-all (regex #\"{pattern}\")"
    ));
    for path in &profile.read_deny {
        source.push_str(&format!(" (require-not {})", relaxed_filter(path, false)?));
    }
    for path in &profile.deny_prefixes {
        source.push_str(&format!(" (require-not {})", relaxed_filter(path, true)?));
    }
    source.push_str("))\n");
    for ancestor in names.dir.ancestors() {
        source.push_str(&format!(
            "(allow file-read-metadata (literal \"{}\"))\n",
            escape_path(ancestor)?
        ));
    }
    Ok(())
}

fn render_data_denies(
    source: &mut String,
    operation: &str,
    denies: &[std::path::PathBuf],
    allows: &[std::path::PathBuf],
    exact_files: &[std::path::PathBuf],
) -> Result<(), String> {
    for deny in denies {
        // Exclude only strict descendants. An enclosing project or write_allow
        // must not turn the whole CortexKit store into an exception.
        source.push_str(&format!(
            "(deny {operation} (require-all (subpath \"{}\")",
            escape_path(deny)?
        ));
        for allow in allows
            .iter()
            .filter(|allow| *allow != deny && allow.starts_with(deny))
        {
            source.push_str(&format!(
                " (require-not ({} \"{}\"))",
                if exact_files.contains(allow) {
                    "literal"
                } else {
                    read_path_filter(allow)
                },
                escape_path(allow)?
            ));
        }
        source.push_str("))\n");
    }
    Ok(())
}

fn read_path_filter(path: &Path) -> &'static str {
    if path.is_file() {
        "literal"
    } else {
        // A missing deny target may become a directory after the profile is
        // installed, so treating it as a subpath keeps future children denied.
        "subpath"
    }
}

pub(crate) fn escape_path(path: &Path) -> Result<String, String> {
    let path = path
        .to_str()
        .ok_or_else(|| format!("Seatbelt path is not valid UTF-8: {}", path.display()))?;
    let mut escaped = String::with_capacity(path.len());
    for character in path.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            character if character.is_control() => {
                return Err(format!(
                    "Seatbelt path contains a control character: {path:?}"
                ));
            }
            character => escaped.push(character),
        }
    }
    Ok(escaped)
}

#[cfg(test)]
mod tests {
    #[test]
    fn seatbelt_read_allow_list_renders_narrow_grants_before_denies() {
        use super::*;

        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let dir = root.join("readable");
        std::fs::create_dir(&dir).unwrap();
        let file = root.join("exact-read");
        let listed = root.join("vanishing-read");
        std::fs::write(&file, "readable").unwrap();
        std::fs::write(&listed, "readable until removed").unwrap();
        let deniable = dir.join("denied");
        let mut profile = SandboxProfile::build(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            vec![dir.clone(), file.clone(), listed.clone()],
            vec![deniable],
            Vec::new(),
            Vec::new(),
            root,
        )
        .unwrap();
        profile.read_allow_listed = vec![listed.clone()];
        std::fs::remove_file(listed).unwrap();
        profile.enforce_macos_read_allow_list = true;
        profile.network = NetworkPolicy::Off;

        let exec = PathBuf::from("/apps/target");
        let interpreter = PathBuf::from("/interpreters/sh");
        let rendered = render_profile_with_exec(&profile, &[exec, interpreter]).unwrap();
        let deny_default = rendered.find("(deny file-read*)\n").unwrap();
        let grant = |filter, path: &Path| {
            rendered
                .find(&format!(
                    "(allow file-read* ({filter} \"{}\"))",
                    escape_path(path).unwrap()
                ))
                .unwrap()
        };
        let dir_grant = grant("subpath", &dir);
        assert!(deny_default < dir_grant);
        assert!(deny_default < grant("literal", &file));
        assert!(deny_default < grant("literal", Path::new("/apps/target")));
        assert!(deny_default < grant("literal", Path::new("/interpreters/sh")));
        assert!(deny_default < grant("literal", Path::new("/")));
        let cryptex = Path::new("/System/Volumes/Preboot/Cryptexes/OS");
        assert!(deny_default < grant("literal", cryptex));
        assert!(deny_default < grant("subpath", &cryptex.join("System/Library/dyld")));
        assert!(!rendered.contains(&format!(
            "(allow file-read* (subpath \"{}\"))",
            cryptex.display()
        )));
        assert!(dir_grant < rendered.find("(deny file-read* (subpath").unwrap());
        assert!(!rendered.contains("vanishing-read"));
        assert!(!rendered.contains("(allow file-read* (subpath \"/System\"))"));
        assert!(!rendered.contains("(allow file-read* (subpath \"/usr\"))"));
        assert!(rendered.ends_with("(deny network*)\n"));
    }

    use super::*;
    #[test]
    fn relaxed_regex_literal_escapes_dot_once() {
        assert_eq!(
            relaxed_filter(Path::new("/tmp/a.b"), false).unwrap(),
            r##"(regex #"^/[tT][mM][pP]/[aA]\.[bB]($|/)")"##
        );
        assert_eq!(
            relaxed_filter(Path::new("/tmp/a.b"), true).unwrap(),
            r##"(regex #"^/[tT][mM][pP]/[aA]\.[bB][^/]*($|/)")"##
        );
        assert!(relaxed_filter(Path::new("/tmp/a\nb"), false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn optional_exact_file_carve_outs_are_literal_even_when_not_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        let common = dir.path().join("common");
        std::fs::create_dir(&common).unwrap();
        let files =
            ["packed-refs", "packed-refs.lock", "packed-refs.new"].map(|name| common.join(name));
        let target = dir.path().join("config");
        std::fs::write(&target, "protected").unwrap();
        std::fs::create_dir(&files[1]).unwrap();
        std::os::unix::fs::symlink(&target, &files[2]).unwrap();
        for operation in ["file-read*", "file-write*"] {
            let mut source = String::new();
            render_data_denies(
                &mut source,
                operation,
                std::slice::from_ref(&common),
                &files,
                &files,
            )
            .unwrap();
            let exceptions = files
                .iter()
                .map(|file| {
                    format!(
                        " (require-not (literal \"{}\"))",
                        escape_path(file).unwrap()
                    )
                })
                .collect::<String>();
            assert_eq!(
                source,
                format!(
                    "(deny {operation} (require-all (subpath \"{}\"){exceptions}))\n",
                    escape_path(&common).unwrap(),
                )
            );
        }
    }

    #[test]
    fn relaxed_nested_checkout_ancestors_are_immutable_without_denying_own_contents() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let work = root.join("Work");
        let own = work.join("own");
        let group = work.join("group");
        let sibling = group.join("sibling");
        let temp = root.join("temp");
        for dir in [&own, &sibling, &temp] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let mut profile = SandboxProfile::build(
            vec![own.clone()],
            Vec::new(),
            vec![work.clone(), sibling.clone()],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            temp,
        )
        .unwrap();
        profile.reads = ReadPolicy::DenyList;
        let source = render_profile(&profile).unwrap();
        for ancestor in [&group, &work, &root] {
            let rule = format!(
                "(deny file-write-unlink (literal \"{}\"))",
                escape_path(ancestor).unwrap()
            );
            assert!(source.contains(&rule), "missing ancestor rule: {rule}");
        }
        assert!(!source.contains(&format!(
            "(deny file-write-unlink (literal \"{}\"))",
            escape_path(&own).unwrap()
        )));
        assert!(source.contains(&format!(
            "(deny file-write* (require-all {} (require-not {})))",
            relaxed_filter(&work, false).unwrap(),
            relaxed_filter(&own, false).unwrap()
        )));
    }

    #[test]
    fn relaxed_private_ancestors_and_equal_checkout_exceptions() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let work = root.join("Work");
        let sibling = work.join("sibling");
        let control = work.join(".git/info");
        let auth = root.join("relay/auth");
        let temp = root.join("temp");
        for dir in [&sibling, &auth, &temp] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let secret = auth.join("connection.json");
        std::fs::write(&secret, "private").unwrap();
        let mut profile = SandboxProfile::build(
            vec![work.clone()],
            vec![control.clone()],
            vec![work.clone(), sibling.clone()],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            temp,
        )
        .unwrap();
        profile.reads = ReadPolicy::DenyList;
        profile.data_policy.deny.push(secret.clone());
        profile.data_policy.read_allow.push(secret.clone());
        profile.data_policy.write_allow.push(secret.clone());
        let source = render_profile(&profile).unwrap();
        assert!(
            source.contains(&format!(
                "(deny file-write-unlink (literal \"{}\"))",
                escape_path(&auth).unwrap()
            )),
            "private file ancestor must be immutable: {source}"
        );
        assert!(
            source.contains(&format!(
                "(deny file-write* (require-all {} (require-not {})))",
                relaxed_filter(&work, false).unwrap(),
                relaxed_filter(&work, false).unwrap()
            )),
            "equal checkout must be writable: {source}"
        );
        assert!(
            source.contains(&format!(
                "(deny file-write* (require-all {}))",
                relaxed_filter(&sibling, false).unwrap()
            )),
            "linked sibling must remain denied: {source}"
        );
        assert!(source.contains(&format!(
            "(deny file-write* {})",
            relaxed_filter(&control, false).unwrap()
        )));
        for operation in ["file-read*", "file-write*"] {
            assert!(
                source.contains(&format!(
                    "(deny {operation} (require-all {}))",
                    relaxed_filter(&secret, false).unwrap()
                )),
                "equal private-file grants must not weaken denies: {source}"
            );
        }
    }

    #[test]
    fn relaxed_granted_folder_carves_work_and_sibling_checkout_denies() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().canonicalize().unwrap();
        let work = home.join("Work");
        let own = work.join("own");
        let sibling = work.join("sibling");
        let granted = sibling.join("granted");
        let temp = home.join("temp");
        let config = granted.join(".git/config");
        for dir in [&own, &granted, &temp] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let mut profile = SandboxProfile::build(
            vec![own.clone(), granted.clone()],
            vec![config.clone()],
            vec![work.clone(), sibling.clone()],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            temp,
        )
        .unwrap();
        profile.reads = ReadPolicy::DenyList;
        let source = render_profile(&profile).unwrap();
        assert!(
            source.contains(&format!(
                "(deny file-write* (require-all {} (require-not {}) (require-not {})))",
                relaxed_filter(&work, false).unwrap(),
                relaxed_filter(&own, false).unwrap(),
                relaxed_filter(&granted, false).unwrap(),
            )),
            "{source}"
        );
        assert!(
            source.contains(&format!(
                "(deny file-write* (require-all {} (require-not {})))",
                relaxed_filter(&sibling, false).unwrap(),
                relaxed_filter(&granted, false).unwrap(),
            )),
            "{source}"
        );
        assert!(
            source.contains(&format!(
                "(deny file-write* {})",
                relaxed_filter(&config, false).unwrap(),
            )),
            "{source}"
        );
    }

    #[test]
    fn relaxed_renderer_is_default_allow_with_scoped_and_case_alias_denies() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let work = root.join("Work");
        let own = work.join("own");
        let temp = root.join("temp");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        let config = own.join(".git/config");
        let mut profile = SandboxProfile::build(
            vec![own.clone()],
            vec![config.clone()],
            vec![work.clone()],
            Vec::new(),
            vec![root.join(".ssh")],
            Vec::new(),
            Vec::new(),
            temp,
        )
        .unwrap();
        profile.reads = ReadPolicy::DenyList;
        profile.deny_prefixes.push(root.join(".cargo/credentials"));
        let source = render_profile(&profile).unwrap();
        assert!(source.starts_with("(version 1)\n(allow default)\n"));
        assert!(!source.contains("(deny file-write*)"));
        assert!(source.contains(&format!(
            "(deny file-write* {})",
            relaxed_filter(&config, false).unwrap()
        )));
        assert!(source.contains(&format!(
            "(require-all {} (require-not {}))",
            relaxed_filter(&work, false).unwrap(),
            relaxed_filter(&own, false).unwrap()
        )));
        assert!(source.contains("[sS][sS][hH]"));
        assert!(source.contains("[^/]*($|/)"));
        assert!(source.contains("file-write-unlink"));
        assert!(!source.contains("network-outbound"));
        assert!(!source.contains("no-sandbox"));
    }
}

// Seatbelt profiles exist only on macOS, and the generated regexes assume its
// slash-separated canonical paths; Windows paths would never match them.
#[cfg(test)]
mod data_ancestor_read_tests {
    use super::*;

    fn nested_profile(root: &Path) -> SandboxProfile {
        let data = root.join("private-data");
        let exception = data.join("checkout-state/worktrees/hash-a/own");
        let seeds = data.join("checkout-state/worktrees/hash-a/.rust-build-seeds");
        let credential_floor = data.join("credentials");
        std::fs::create_dir_all(&exception).unwrap();
        std::fs::create_dir_all(credential_floor.join("checkout")).unwrap();
        std::fs::create_dir_all(data.join("alias")).unwrap();
        std::fs::create_dir(&seeds).unwrap();
        std::fs::write(seeds.join("seed"), "build seed").unwrap();
        let mut profile = SandboxProfile::build(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            vec![credential_floor.clone()],
            Vec::new(),
            Vec::new(),
            root.to_path_buf(),
        )
        .unwrap();
        profile.data_policy.deny = vec![data.clone()];
        profile.data_policy.read_allow =
            vec![exception, credential_floor.join("checkout"), seeds.clone()];
        profile.write_deny.push(seeds);
        profile.data_policy.read_metadata_allow = vec![data.join("alias")];
        profile
    }

    #[test]
    fn own_checkout_read_exceptions_grant_only_ancestor_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mut profile = nested_profile(&root);
        let data = root.join("private-data");
        let intermediate = data.join("checkout-state");
        let worktrees = intermediate.join("worktrees");
        let hash = worktrees.join("hash-a");
        let own = hash.join("own");
        for mode in [ReadPolicy::AllowList, ReadPolicy::DenyList] {
            profile.reads = mode;
            let source = render_profile(&profile).unwrap();
            let grants = source
                .lines()
                .filter(|line| line.starts_with("(allow file-read-metadata file-read-data "))
                .collect::<Vec<_>>();
            assert!(profile.data_policy.read_allow.contains(&own));
            assert!(!profile.data_policy.read_allow.contains(&worktrees));
            assert!(
                grants.is_empty(),
                "ancestor listings must remain denied: {mode:?}"
            );
            for ancestor in [&data, &intermediate, &worktrees, &hash] {
                assert!(source.contains(&format!(
                    "(allow file-read-metadata (literal \"{}\"))",
                    escape_path(ancestor).unwrap()
                )));
                assert!(!source.contains(&format!(
                    "(require-not {})",
                    relaxed_filter(ancestor, false).unwrap()
                )));
                for operation in [
                    "file-read*",
                    "file-read-data",
                    "file-read-metadata file-read-data",
                ] {
                    assert!(!source.contains(&format!(
                        "(allow {operation} (literal \"{}\"))",
                        escape_path(ancestor).unwrap()
                    )));
                    assert!(
                        !source.contains(&format!(
                            "(allow {operation} (subpath \"{}\"))",
                            escape_path(ancestor).unwrap()
                        )),
                        "ancestor grant must not cover descendants: {mode:?}"
                    );
                }
            }
            let own_filter = if mode == ReadPolicy::DenyList {
                relaxed_filter(&own, false).unwrap()
            } else {
                format!("(subpath \"{}\")", escape_path(&own).unwrap())
            };
            assert!(source.contains(&format!("(require-not {own_filter})")));
            assert!(source.contains(&format!(
                "(allow file-read-metadata (literal \"{}\"))",
                escape_path(&data.join("alias")).unwrap()
            )));
        }
    }

    #[test]
    fn exact_ancestor_files_never_become_subtree_or_write_exceptions() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mut profile = nested_profile(&root);
        let container = root.join("private-data/checkout-state/worktrees/hash-a");
        let replaced = container.join(".cargo/config.toml");
        let missing = container.join(".cargo/config");
        std::fs::create_dir_all(&replaced).unwrap();
        profile.data_policy.read_files = vec![replaced.clone(), missing.clone()];
        let transferred: SandboxProfile =
            serde_json::from_slice(&serde_json::to_vec(&profile).unwrap()).unwrap();
        profile = transferred.canonicalize_for_launch().unwrap();
        assert_eq!(profile.data_policy.read_files.len(), 2);
        for mode in [ReadPolicy::AllowList, ReadPolicy::DenyList] {
            profile.reads = mode;
            let source = render_profile(&profile).unwrap();
            let reads = source
                .lines()
                .filter(|line| line.starts_with("(deny file-read* "))
                .collect::<Vec<_>>();
            let writes = source
                .lines()
                .find(|line| line.starts_with("(deny file-write* (require-all "))
                .unwrap();
            for path in [&replaced, &missing] {
                let literal = format!("(literal \"{}\")", escape_path(path).unwrap());
                assert!(
                    reads
                        .iter()
                        .any(|line| line.contains(&format!("(require-not {literal})"))),
                    "{mode:?}"
                );
                assert!(
                    !writes.contains(&literal),
                    "read file must not be a write exception"
                );
                assert!(!source.contains(&format!("(subpath \"{}\")", escape_path(path).unwrap())));
                assert!(!source.contains(&relaxed_filter(path, false).unwrap()));
                assert!(!profile.writable_files.contains(path));
            }
            let seeds = container.join(".rust-build-seeds");
            let directory_filter = if mode == ReadPolicy::DenyList {
                relaxed_filter(&seeds, false).unwrap()
            } else {
                format!("(subpath \"{}\")", escape_path(&seeds).unwrap())
            };
            assert!(reads
                .iter()
                .any(|line| line.contains(&format!("(require-not {directory_filter})"))));
            assert!(!writes.contains(&directory_filter));
            assert!(source.contains(&format!("(deny file-write* {directory_filter})")));
            assert!(!profile.data_policy.read_files.contains(&seeds));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn native_own_checkout_reads_preserve_ancestor_listing_and_sibling_denials() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mut profile = nested_profile(&root);
        let data = root.join("private-data");
        let intermediate = data.join("checkout-state");
        let worktrees = intermediate.join("worktrees");
        let own = worktrees.join("hash-a/own");
        let allowed = own.join("allowed.txt");
        let sibling = worktrees.join("hash-a/sibling/secret.txt");
        let other_repo = worktrees.join("hash-b/other/secret.txt");
        let main = data.join("repositories/main");
        std::fs::create_dir_all(&main).unwrap();
        let git = |args: &[&std::ffi::OsStr]| {
            let output = std::process::Command::new("/usr/bin/git")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init".as_ref(), "-q".as_ref(), main.as_os_str()]);
        git(&[
            "-C".as_ref(),
            main.as_os_str(),
            "-c".as_ref(),
            "user.name=Sandbox Test".as_ref(),
            "-c".as_ref(),
            "user.email=sandbox@example.invalid".as_ref(),
            "commit".as_ref(),
            "--allow-empty".as_ref(),
            "-qm".as_ref(),
            "initial".as_ref(),
        ]);
        git(&[
            "-C".as_ref(),
            main.as_os_str(),
            "worktree".as_ref(),
            "add".as_ref(),
            "--detach".as_ref(),
            own.as_os_str(),
        ]);
        // The linked checkout's common Git directory can itself be inside the
        // private store. Its explicit read exception must survive the boundary.
        profile.data_policy.read_allow.push(main.join(".git"));
        let config = worktrees.join("hash-a/.cargo/config.toml");
        let target = worktrees.join("hash-a/configured-target");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::create_dir(&target).unwrap();
        std::fs::write(&config, format!("[build]\ntarget-dir = {target:?}\n")).unwrap();
        profile.data_policy.read_files.push(config.clone());
        profile.data_policy.read_allow.push(target.clone());
        profile.data_policy.write_allow.push(target.clone());
        profile.writable_roots.push(target.clone());
        let sibling_target = worktrees.join("hash-a/sibling/target/artifact");
        std::fs::create_dir_all(sibling_target.parent().unwrap()).unwrap();
        std::fs::write(&sibling_target, "sibling artifact").unwrap();
        let sibling_seeds = worktrees.join("hash-a/sibling/.rust-build-seeds/seed");
        std::fs::create_dir_all(sibling_seeds.parent().unwrap()).unwrap();
        std::fs::write(&sibling_seeds, "sibling seed").unwrap();
        for path in [&sibling, &other_repo] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "sibling private").unwrap();
        }
        std::fs::write(&allowed, "exception readable").unwrap();
        for mode in [ReadPolicy::AllowList, ReadPolicy::DenyList] {
            profile.reads = mode;
            let rendered = root.join("profile.sb");
            std::fs::write(&rendered, render_profile(&profile).unwrap()).unwrap();
            let output = std::process::Command::new("/usr/bin/sandbox-exec")
                .current_dir(&own)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .args(["-f"])
                .arg(&rendered)
                .args([
                    "/bin/sh",
                    "-c",
                    r#"set -eu
for ancestor in "$1" "$2" "$3" "$3/hash-a"; do
    if /bin/ls "$ancestor" >/dev/null 2>&1; then
        echo 'ancestor directory unexpectedly listable' >&2
        exit 1
    fi
done
for sibling in "$5" "$6"; do
    if /bin/cat "$sibling" >/dev/null 2>&1; then
        echo 'sibling file unexpectedly readable' >&2
        exit 1
    fi
done
[ "$(/bin/cat "$4/allowed.txt")" = 'exception readable' ]
/bin/cat "$4/../.cargo/config.toml" >/dev/null
[ "$(/bin/cat "$4/../.rust-build-seeds/seed")" = 'build seed' ]
if /bin/cat "$4/../sibling/.rust-build-seeds/seed" >/dev/null 2>&1; then
    echo 'sibling seed unexpectedly readable' >&2
    exit 1
fi
if (printf tamper >> "$4/../.rust-build-seeds/seed") 2>/dev/null; then
    echo 'container seed unexpectedly writable' >&2
    exit 1
fi
if (printf tamper > "$4/../.rust-build-seeds/new-seed") 2>/dev/null; then
    echo 'container seed directory unexpectedly writable' >&2
    exit 1
fi
"$7" --version
printf build > "$4/../configured-target/artifact"
[ "$(/bin/cat "$4/../configured-target/artifact")" = build ]
if /bin/cat "$4/../sibling/target/artifact" >/dev/null 2>&1; then
    echo 'sibling target unexpectedly readable' >&2
    exit 1
fi
if (printf tamper >> "$4/../.cargo/config.toml") 2>/dev/null; then
    echo 'container config unexpectedly writable' >&2
    exit 1
fi
status=$(/usr/bin/git -C "$4" status --porcelain)
[ "$status" = '?? allowed.txt' ]
echo 'ancestor listing denials and read boundaries passed'
"#,
                    "ancestor-read-probe",
                ])
                .args([
                    &data,
                    &intermediate,
                    &worktrees,
                    &own,
                    &sibling,
                    &other_repo,
                ])
                .arg(env!("CARGO"))
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{mode:?}: stdout={} stderr={}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(stdout.lines().any(|line| line.starts_with("cargo ")));
            assert!(stdout.ends_with("ancestor listing denials and read boundaries passed\n"));
        }
    }
}

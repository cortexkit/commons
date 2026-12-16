use super::seatbelt;
use crate::{NetworkPolicy, ReadPolicy, ReadableNames, SandboxProfile, SocketScope};
use std::fmt::Write;
#[cfg(target_os = "linux")]
use std::path::Path;

const BYPASS: &str = "=== caller bypass ===\n";

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProfileFixture {
    DenyReadsAndWrites,
    DenyList,
    AllowList,
}

impl ProfileFixture {
    const ALL: [Self; 3] = [Self::DenyReadsAndWrites, Self::DenyList, Self::AllowList];

    fn label(self) -> &'static str {
        match self {
            Self::DenyReadsAndWrites => "deny reads and matching writes",
            Self::DenyList => "deny-list",
            Self::AllowList => "allow-list",
        }
    }

    fn reads(self) -> ReadPolicy {
        match self {
            Self::AllowList => ReadPolicy::AllowList,
            _ => ReadPolicy::DenyList,
        }
    }
}

fn seatbelt_fixture(fixture: ProfileFixture) -> SandboxProfile {
    let temp = tempfile::tempdir().unwrap();
    let mut profile = SandboxProfile::build(
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        temp.path().into(),
    )
    .unwrap();
    profile.reads = fixture.reads();
    profile.temp_dir = "/fixture/task/temp".into();
    profile.scope_signals = true;
    profile.read_deny = vec!["/fixture/private/secret".into()];
    profile.deny_prefixes = vec!["/fixture/cache/credentials".into()];
    profile.socket_deny = vec!["/fixture/socket".into()];
    if fixture == ProfileFixture::DenyReadsAndWrites {
        profile.deny_writes_to_read_denied = true;
        profile.write_deny = profile.read_deny.clone();
    } else {
        profile.case_insensitive_nested_write_denies = true;
        profile.deny_process_inspection = true;
        profile.deny_authorization_services = true;
        profile.keychain_deny = vec!["/fixture/keychains".into()];
        profile.writable_roots = vec!["/fixture/project".into()];
        profile.writable_files = vec!["/fixture/shared/lock".into()];
        profile.write_deny = vec!["/fixture/cache/config".into()];
        profile.write_deny_nested = vec!["/fixture/project/control".into()];
        profile.data_policy.deny = vec!["/fixture/data".into()];
        profile.data_policy.read_allow = vec!["/fixture/data/public".into()];
        profile.data_policy.readable_names_in = Some(ReadableNames {
            dir: "/fixture/data/session".into(),
            prefix: "bash-".into(),
            hex_digits: 16,
            directory_names: vec!["control/metadata.json".into(), "io/stdout".into()],
            flat_names: vec!["json".into(), "stdout".into()],
            max_entries: 500,
        });
        profile.must_be_denied_after_apply = vec!["/fixture/private/secret".into()];
        profile.socket_scope = Some(SocketScope {
            directory: "/fixture/task".into(),
            denied_suffix: ".gh-read.sock".into(),
            allowed: vec!["/fixture/task/temp.gh-read.sock".into()],
        });
        if fixture == ProfileFixture::AllowList {
            profile.loopback_tcp_connect_deny = vec![1776];
        }
    }
    profile
}

#[test]
fn seatbelt_rules_match_original_profiles() {
    let mut rendered = BYPASS.to_owned();
    for fixture in ProfileFixture::ALL {
        let profile = seatbelt_fixture(fixture);
        assert!(serde_json::to_value(&profile)
            .unwrap()
            .get("network")
            .is_none());
        writeln!(rendered, "=== {} ===", fixture.label()).unwrap();
        rendered.push_str(&seatbelt::render_profile(&profile).unwrap());
    }
    assert_eq!(rendered, include_str!("golden/seatbelt.golden"));
}

#[test]
fn seatbelt_network_off_is_the_final_rule_for_every_profile() {
    for fixture in ProfileFixture::ALL {
        let mut profile = seatbelt_fixture(fixture);
        let inherited = seatbelt::render_profile(&profile).unwrap();
        profile.network = NetworkPolicy::Off;
        let isolated = seatbelt::render_profile(&profile).unwrap();
        assert_eq!(isolated, format!("{inherited}(deny network*)\n"));
    }
}

#[cfg(target_os = "linux")]
fn linux_fixture(root: &Path, fixture: ProfileFixture) -> SandboxProfile {
    use crate::LinuxMountPolicy;
    let deny = root.join("credential");
    let project = root.join("project");
    let controls = project.join("control");
    let temp = root.join("temp");
    let stored = root.join("stored");
    let anchor = root.join("anchor");
    for path in [&project, &temp, &stored, &anchor] {
        std::fs::create_dir_all(path).unwrap();
    }
    for path in [
        &deny,
        &controls,
        &stored.join("hidden"),
        &anchor.join("marker"),
    ] {
        std::fs::write(path, b"fixture").unwrap();
    }
    let mut profile = SandboxProfile::build(
        vec![project],
        vec![],
        vec![],
        vec!["/dev/null".into(), temp.clone()],
        vec![deny.clone()],
        vec![],
        vec![],
        temp,
    )
    .unwrap();
    profile.reads = fixture.reads();
    profile.scope_signals = true;
    let mut mounts = LinuxMountPolicy {
        credential_masks: vec![deny],
        ..Default::default()
    };
    if fixture != ProfileFixture::DenyReadsAndWrites {
        mounts.read_only = vec![controls];
        mounts.check_mask_and_deferred_links = true;
        mounts.check_controls_in_all_write_roots = true;
        profile.data_policy.deny = vec![stored];
        mounts.no_search_dirs = vec![anchor];
    }
    profile.linux_mounts = Some(mounts);
    profile
}

#[cfg(target_os = "linux")]
#[test]
fn bubblewrap_rules_match_original_profiles() {
    let mut rendered = BYPASS.to_owned();
    for fixture in ProfileFixture::ALL {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let profile = linux_fixture(&root, fixture);
        writeln!(rendered, "=== {} ===", fixture.label()).unwrap();
        let inherited = super::bubblewrap::golden_mount_args(&profile, &root);
        rendered.push_str(&inherited);
        let mut profile = profile;
        profile.network = NetworkPolicy::Off;
        let isolated = super::bubblewrap::golden_mount_args(&profile, &root);
        let (base, mounts) = inherited.split_once("/\n/\n").unwrap();
        assert_eq!(isolated, format!("{base}/\n/\n--unshare-net\n{mounts}"));
    }
    assert_eq!(rendered, include_str!("golden/bubblewrap.golden"));
}

#[cfg(target_os = "linux")]
const TRACE_ROOT: &str = "CK_SANDBOX_TRACE_ROOT";

#[cfg(target_os = "linux")]
pub(super) fn trace_rule(path: &Path, access: landlock::BitFlags<landlock::AccessFs>) {
    if std::env::var_os(TRACE_ROOT).is_some() {
        println!("fs {access:?} {}", path.display());
    }
}

#[cfg(target_os = "linux")]
pub(super) fn trace_scope() {
    if std::env::var_os(TRACE_ROOT).is_some() {
        println!("scope Signal");
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "trace child called by the Linux parity test"]
fn landlock_capture_child() {
    let Some(root) = std::env::var_os(TRACE_ROOT) else {
        return;
    };
    let level = std::env::var("CK_SANDBOX_TRACE_LEVEL").unwrap();
    let fixture = ProfileFixture::ALL
        .into_iter()
        .find(|f| f.label() == level)
        .unwrap();
    let mut profile = linux_fixture(Path::new(&root), fixture);
    if std::env::var_os("CK_SANDBOX_TRACE_DIRECT").is_some() {
        profile.read_deny.clear();
        super::landlock_backend::apply(&profile, &[]).unwrap();
    } else {
        super::landlock_backend::apply_inside_bubblewrap(&profile).unwrap();
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires native Landlock ABI 3 or newer"]
fn landlock_rules_match_original_profiles() {
    let mut rendered = BYPASS.to_owned();
    let runner = std::env::current_exe().unwrap();
    for fixture in ProfileFixture::ALL {
        writeln!(rendered, "=== {} ===", fixture.label()).unwrap();
        for variant in ["bubblewrap inner", "direct (no mount-only rules)"] {
            let root = tempfile::tempdir().unwrap();
            let root = root.path().canonicalize().unwrap();
            writeln!(rendered, "-- {variant} --").unwrap();
            let mut command = std::process::Command::new(&runner);
            command
                .args([
                    "--exact",
                    "launch::parity::landlock_capture_child",
                    "--ignored",
                    "--nocapture",
                ])
                .env(TRACE_ROOT, &root)
                .env("CK_SANDBOX_TRACE_LEVEL", fixture.label())
                .env_remove("CK_SANDBOX_TRACE_DIRECT");
            if variant.starts_with("direct") {
                command.env("CK_SANDBOX_TRACE_DIRECT", "1");
            }
            let output = command.output().unwrap();
            assert!(output.status.success(), "{output:?}");
            for line in String::from_utf8(output.stdout).unwrap().lines() {
                if line.starts_with("fs ") || line.starts_with("scope ") {
                    writeln!(
                        rendered,
                        "{}",
                        line.replace(root.to_str().unwrap(), "/fixture")
                    )
                    .unwrap();
                }
            }
        }
    }
    assert_eq!(rendered, include_str!("golden/landlock.golden"));
}

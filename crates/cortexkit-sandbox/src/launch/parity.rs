use super::seatbelt;
#[cfg(target_os = "linux")]
use super::test_support::{
    self, AccessFs, BitFlags, DescriptorRole, LandlockPath, ListedReadChild, ReadDirectoryLister,
    Reentry, Scope,
};
use crate::{
    NetworkPolicy, ReadPolicy, ReadableNames, SandboxOptionalRules, SandboxProfile, SocketScope,
};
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
        let legacy = seatbelt::render_profile(&profile).unwrap();
        assert_eq!(
            seatbelt::render(&profile, Some(&SandboxOptionalRules::default()), &[]).unwrap(),
            legacy
        );
        rendered.push_str(&legacy);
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
        assert_eq!(
            seatbelt::render(&profile, Some(&SandboxOptionalRules::default()), &[]).unwrap(),
            isolated
        );
    }
}

#[test]
fn sandbox_v2_seatbelt_profile_appends_exact_rules() {
    use crate::NestedSocketScope;

    let mut profile = seatbelt_fixture(ProfileFixture::DenyList);
    profile.loopback_tcp_connect_deny = vec![4100];
    profile.network = NetworkPolicy::Off;
    let rules = SandboxOptionalRules {
        nested_socket_scopes: vec![NestedSocketScope::new(
            "/fixture/task".into(),
            "call-",
            "endpoint.sock",
            vec!["/fixture/task/call-own/endpoint.sock".into()],
        )],
        loopback_tcp_connect_allow: vec![4200],
        read_only_files: vec!["/fixture/data/public-marker".into()],
        deny_app_launch: true,
        allow_ps: true,
        // Seatbelt keeps root as an owner, so the golden has no rule for this.
        user_owned_files: vec!["/fixture/data/root-owned".into()],
        // Seatbelt ignores these two, so the golden has no rule for them.
        local_sockets: Some(vec!["/fixture/sockets".into()]),
        announced_sockets: Some(crate::AnnouncedSockets::new(
            vec!["/fixture/told".into()],
            9,
        )),
        delete: Some(crate::DeleteRule {
            within: vec!["/fixture/home".into()],
            allow: vec!["/fixture/home/project".into()],
            hidden_in: vec!["/fixture/home".into()],
            deny: vec!["/fixture/home/.credentials".into()],
        }),
    };
    let legacy = seatbelt::render_profile(&profile).unwrap();
    assert!(legacy.contains("(deny network-outbound (path \"/fixture/socket\"))\n"));
    assert!(legacy.contains("temp.gh-read.sock"));
    assert!(!legacy.contains("localhost:4100"));
    assert_eq!(
        seatbelt::render(&profile, Some(&rules), &[]).unwrap(),
        format!(
            "{}{}",
            legacy.strip_suffix("(deny network*)\n").unwrap(),
            include_str!("golden/seatbelt-v2-rules.golden")
        ),
    );
    // Nothing leaves the sandbox unless `allow_ps` says so, and then only this one program.
    let without = SandboxOptionalRules {
        allow_ps: false,
        ..rules.clone()
    };
    assert!(!seatbelt::render(&profile, Some(&without), &[])
        .unwrap()
        .contains("no-sandbox"));
    assert_eq!(
        include_str!("golden/seatbelt-v2-rules.golden")
            .matches("no-sandbox")
            .count(),
        1
    );
    assert_eq!(
        seatbelt::render(&profile, Some(&SandboxOptionalRules::default()), &[]).unwrap(),
        legacy.replace(
            "(deny network*)\n",
            "(deny network-outbound (remote tcp \"localhost:4100\"))\n(deny network*)\n"
        ),
    );
    let explicitly_empty = SandboxOptionalRules {
        delete: Some(crate::DeleteRule::default()),
        ..Default::default()
    };
    assert_eq!(
        serde_json::to_value(&explicitly_empty).unwrap(),
        serde_json::json!({})
    );
    assert_eq!(
        seatbelt::render(&profile, Some(&explicitly_empty), &[]).unwrap(),
        seatbelt::render(&profile, Some(&SandboxOptionalRules::default()), &[]).unwrap()
    );
}

#[cfg(feature = "test-support")]
#[test]
fn sandbox_v2_seatbelt_preview_uses_launch_validation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let file = root.join("input.txt");
    std::fs::write(&file, b"sample").unwrap();
    let mut profile =
        SandboxProfile::build(vec![], vec![], vec![], vec![], vec![], vec![], vec![], root)
            .unwrap();
    let mut rules = SandboxOptionalRules {
        read_only_files: vec![file.clone()],
        ..Default::default()
    };
    let source = crate::test_support::render_seatbelt_v2(&profile, &rules, &[]).unwrap();
    assert!(source.ends_with(&format!(
        "(deny file-write* (literal \"{}\"))\n",
        file.display()
    )));
    std::fs::write(&file, b"preview did not apply the rule").unwrap();
    profile.loopback_tcp_connect_deny = vec![4200];
    rules.loopback_tcp_connect_allow = vec![4200];
    let error = crate::test_support::render_seatbelt_v2(&profile, &rules, &[]).unwrap_err();
    assert!(error.contains("both allowed and denied"));
}

#[test]
fn seatbelt_caller_checks_keep_marker_and_ancestor_rules_byte_identical() {
    use crate::{AppliedChecks, DenyChecks, FailureReason, HookError, LaunchHooks};

    struct Hooks(DenyChecks, bool);

    impl LaunchHooks for Hooks {
        fn deny_checks(&self) -> DenyChecks {
            self.0
        }

        fn after_apply(&mut self, checks: &AppliedChecks<'_>) -> Result<(), HookError> {
            assert_eq!(checks.must_be_denied.len(), 1);
            assert!(checks.denied_when_mounts_apply.is_none());
            self.1 = true;
            Err(HookError::new("caller did not verify the deny"))
        }
    }

    let fixture = tempfile::tempdir().unwrap();
    let parent = fixture.path().canonicalize().unwrap();
    let marker = parent.join("marker");
    std::fs::write(&marker, b"fixture").unwrap();
    let mut profile = seatbelt_fixture(ProfileFixture::DenyList);
    profile.must_be_denied_after_apply = vec![marker.clone()];
    let [library, caller] = [DenyChecks::Library, DenyChecks::Caller].map(|mode| {
        let mut hooks = Hooks(mode, false);
        let mut rendered = String::new();
        // Capture the exact profile the launcher would install. The fixture
        // is readable because this test does not apply the operating-system rules.
        let result = seatbelt::apply_with(&profile, None, &[], &mut hooks, |source| {
            rendered = source;
            Ok(())
        });
        assert_eq!(result.unwrap_err().reason, FailureReason::DenyCheckFailed);
        assert_eq!(hooks.1, mode == DenyChecks::Caller);
        for path in [&marker, &parent] {
            assert!(rendered.contains(&format!(
                "(allow file-read-metadata (literal \"{}\"))",
                path.display()
            )));
        }
        rendered
    });
    assert_eq!(library.as_bytes(), caller.as_bytes());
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
        let inherited = golden_mount_args(&profile, &root);
        rendered.push_str(&inherited);
        let mut profile = profile;
        profile.network = NetworkPolicy::Off;
        let isolated = golden_mount_args(&profile, &root);
        let (base, mounts) = inherited.split_once("/\n/\n").unwrap();
        assert_eq!(isolated, format!("{base}/\n/\n--unshare-net\n{mounts}"));
    }
    assert_eq!(rendered, include_str!("golden/bubblewrap.golden"));
}

#[cfg(target_os = "linux")]
#[test]
fn bubblewrap_no_search_anchors_to_outermost_hard_directory_mask() {
    use crate::ReasonDelivery;
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let outer = root.join("masked");
    let inner = outer.join("also-masked");
    let declared = inner.join("anchor");
    std::fs::create_dir_all(&declared).unwrap();
    let mut profile = linux_fixture(&root, ProfileFixture::DenyReadsAndWrites);
    let policy = profile.linux_mounts.as_mut().unwrap();
    policy.read_masks = vec![outer.clone(), inner.clone()];
    let executable = std::env::current_exe().unwrap();
    let reentry = Reentry {
        executable: &executable,
        prefix: &[],
        target: &["/bin/true".into()],
        mount_args_fd: 9,
        profile_fd: 10,
        setup_fd: 11,
        keep_fds: &[],
        reasons: ReasonDelivery::Caller,
    };
    let mount = |mode: &str| {
        [
            "--perms".into(),
            mode.into(),
            "--tmpfs".into(),
            outer.as_os_str().to_owned(),
            "--remount-ro".into(),
            outer.as_os_str().to_owned(),
        ]
    };
    let old = test_support::plan_bubblewrap(&profile, &reentry).unwrap();
    assert!(old.mount_args.windows(6).any(|args| args == mount("0555")));
    profile.linux_mounts.as_mut().unwrap().no_search_dirs = vec![declared.clone()];
    let plan = test_support::plan_bubblewrap(&profile, &reentry).unwrap();
    assert!(plan.mount_args.windows(6).any(|args| args == mount("0000")));
    assert!(plan
        .mount_args
        .iter()
        .all(|arg| arg != &inner && arg != &declared));
    let mut expected = old.mount_args;
    let index = expected
        .windows(6)
        .position(|args| args == mount("0555"))
        .unwrap();
    expected[index + 1] = "0000".into();
    assert_eq!(plan.mount_args, expected);
    assert!(plan
        .argv
        .windows(2)
        .any(|args| args == ["--setup-fd", "11"]));
    assert!(!plan.argv.iter().any(|arg| arg == "--failure-fd"));
}

#[cfg(target_os = "linux")]
fn golden_mount_args(profile: &SandboxProfile, root: &Path) -> String {
    let exe = std::env::current_exe().unwrap();
    let plan = test_support::plan_bubblewrap(
        profile,
        &Reentry {
            executable: &exe,
            prefix: &["reenter".into()],
            target: &["/bin/true".into()],
            mount_args_fd: 9,
            profile_fd: 10,
            setup_fd: 11,
            keep_fds: &[3, 5],
            reasons: crate::ReasonDelivery::FailureFd,
        },
    )
    .unwrap();
    assert_eq!(plan.program, "/usr/bin/bwrap");
    let base_end = plan.argv.iter().position(|arg| arg == "--args").unwrap();
    let tail: Vec<_> = plan.argv[base_end..]
        .iter()
        .map(|arg| arg.to_str().unwrap())
        .collect();
    assert_eq!(
        tail,
        [
            "--args",
            "9",
            "--",
            exe.to_str().unwrap(),
            "reenter",
            "--bwrap-inner",
            "--profile-fd",
            "10",
            "--failure-fd",
            "11",
            "--keep-fd",
            "3",
            "--keep-fd",
            "5",
            "--",
            "/bin/true"
        ]
    );
    let roles: Vec<_> = plan
        .descriptors
        .iter()
        .filter(|arg| !arg.in_mount_args)
        .map(|arg| (arg.index - base_end, arg.role))
        .collect();
    assert_eq!(
        roles,
        [
            (1, DescriptorRole::MountArgs),
            (7, DescriptorRole::InnerProfile),
            (9, DescriptorRole::InnerSetup),
            (11, DescriptorRole::Kept),
            (13, DescriptorRole::Kept)
        ]
    );
    let root = root.to_str().unwrap();
    let first_mount = plan.mount_args.iter().position(|arg| arg == root).unwrap() - 1;
    let mut rendered = String::new();
    for arg in &plan.argv[..base_end] {
        writeln!(rendered, "{}", arg.to_str().unwrap()).unwrap();
    }
    for (index, arg) in plan.mount_args.iter().enumerate().skip(first_mount) {
        let descriptor = plan.descriptors.iter().any(|entry| {
            entry.in_mount_args && entry.index == index && entry.role == DescriptorRole::EmptyFile
        });
        if descriptor {
            assert!(arg.to_str().unwrap().parse::<i32>().unwrap() >= 3);
            writeln!(rendered, "<data-fd>").unwrap();
        } else {
            writeln!(
                rendered,
                "{}",
                arg.to_str().unwrap().replace(root, "/fixture")
            )
            .unwrap();
        }
    }
    rendered
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "run in the Linux Landlock acceptance lane"]
fn landlock_rules_match_original_profiles() {
    let mut rendered = BYPASS.to_owned();
    let exe = std::env::current_exe().unwrap();
    for fixture in ProfileFixture::ALL {
        writeln!(rendered, "=== {} ===", fixture.label()).unwrap();
        for (variant, path) in [
            (
                "bubblewrap inner",
                LandlockPath::BubblewrapInner { executable: &exe },
            ),
            ("direct (no mount-only rules)", LandlockPath::Direct),
        ] {
            let root = tempfile::tempdir().unwrap();
            let root = root.path().canonicalize().unwrap();
            writeln!(rendered, "-- {variant} --").unwrap();
            let mut profile = linux_fixture(&root, fixture);
            if matches!(path, LandlockPath::Direct) {
                profile.read_deny.clear();
            }
            let trace =
                test_support::trace_landlock(&profile, path, &mut FixtureInventory::default())
                    .unwrap();
            assert_eq!(trace.handled_access.bits(), 0x7fff);
            for (path, access) in trace.rules {
                let path = path
                    .to_str()
                    .unwrap()
                    .replace(root.to_str().unwrap(), "/fixture");
                writeln!(rendered, "fs {access:?} {path}").unwrap();
            }
            assert_eq!(trace.signal_scope, Some(Scope::Signal));
            writeln!(rendered, "scope Signal").unwrap();
        }
    }
    assert_eq!(rendered, include_str!("golden/landlock.golden"));
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct FixtureInventory(std::collections::BTreeMap<std::path::PathBuf, Vec<ListedReadChild>>);

#[cfg(target_os = "linux")]
impl ReadDirectoryLister for FixtureInventory {
    fn children(&mut self, parent: &Path) -> std::io::Result<Vec<ListedReadChild>> {
        Ok(self
            .0
            .remove(parent)
            .unwrap_or_else(|| panic!("unplanned listing: {}", parent.display())))
    }
}

#[cfg(target_os = "linux")]
#[test]
fn landlock_fallback_trace_moves_mount_denies_before_bounded_root_split() {
    use crate::{FailureReason, LandlockFallback};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut profile = linux_fixture(&root, ProfileFixture::DenyReadsAndWrites);
    profile.read_deny.clear();
    profile.landlock_fallback = LandlockFallback::Degrade;
    let denied = root.join("credential");
    let kept = root.join("kept");
    std::fs::write(&kept, b"kept").unwrap();
    let mut inventory = FixtureInventory::default();
    for child in root.ancestors() {
        if let Some(parent) = child.parent() {
            inventory.0.insert(
                parent.to_owned(),
                vec![ListedReadChild {
                    path: child.to_owned(),
                    is_dir: true,
                }],
            );
        }
    }
    inventory.0.insert(
        root,
        vec![
            ListedReadChild {
                path: denied,
                is_dir: false,
            },
            ListedReadChild {
                path: kept.clone(),
                is_dir: false,
            },
        ],
    );
    let trace = test_support::trace_landlock(
        &profile,
        LandlockPath::DirectFallback {
            cause: FailureReason::BubblewrapMissing,
        },
        &mut inventory,
    )
    .unwrap();
    assert!(inventory.0.is_empty());
    let file_rights: BitFlags<AccessFs> = AccessFs::ReadFile | AccessFs::Execute;
    assert_eq!(trace.rules.len(), 2);
    assert_eq!(trace.rules[0].0, Path::new("/"));
    assert!(!trace.rules[0].1.contains(AccessFs::ReadFile));
    assert_eq!(trace.rules[1], (kept, file_rights));
}

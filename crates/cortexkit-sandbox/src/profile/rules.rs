#[cfg(any(target_os = "macos", target_os = "linux"))]
use super::{
    canonicalize_path, canonicalize_required_dir, validate_absolute, validate_normalized,
    SandboxProfileError,
};
use super::{AnnouncedSockets, SandboxProfile};
use serde::{de, Deserialize, Deserializer, Serialize};
use std::fmt;
use std::marker::PhantomData;
use std::path::PathBuf;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::path::{Component, Path};

pub(crate) const PROFILE_ENVELOPE_VERSION: u32 = 2;

/// Seatbelt denies Unix connects to `directory/<folder_prefix>*/<endpoint_name>`,
/// except for exact entries in `allowed`. The wildcard spans at most one folder
/// component. Exceptions do not override other socket or network denies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
#[serde(deny_unknown_fields)]
pub struct NestedSocketScope {
    pub directory: PathBuf,
    pub folder_prefix: String,
    pub endpoint_name: String,
    pub allowed: Vec<PathBuf>,
}

impl NestedSocketScope {
    /// Describe a scope. The launcher checks its pattern and paths before use.
    pub fn new(
        directory: PathBuf,
        folder_prefix: impl Into<String>,
        endpoint_name: impl Into<String>,
        allowed: Vec<PathBuf>,
    ) -> Self {
        Self {
            directory,
            folder_prefix: folder_prefix.into(),
            endpoint_name: endpoint_name.into(),
            allowed,
        }
    }
}

/// Protect directory entries without restricting file contents.
///
/// When Linux cannot confirm that a filesystem compares names byte for byte,
/// protection also matches case and Unicode normalization variants. Exceptions
/// still match only exact names. Linux reports the rule as unapplied if it
/// cannot inspect the target or the kernel lacks killable notification waits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeleteRule {
    /// Protect these directories, their ancestors and their contents.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub within: Vec<PathBuf>,
    /// Exempt contents, but not the directory entries at these paths.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<PathBuf>,
    /// Exempt immediate dot-prefixed entries and their descendants.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden_in: Vec<PathBuf>,
    /// Close exceptions at these paths and below them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub deny: Vec<PathBuf>,
}

impl DeleteRule {
    /// With no protected roots there are no names to protect or exempt.
    pub fn is_empty(&self) -> bool {
        self.within.is_empty()
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn canonicalize(&mut self) -> Result<(), SandboxProfileError> {
        let mut resolved = Default::default();
        for (paths, field) in [
            (&mut self.within, "delete.within"),
            (&mut self.allow, "delete.allow"),
            (&mut self.hidden_in, "delete.hidden_in"),
        ] {
            *paths =
                super::canonicalize_optional_paths(std::mem::take(paths), field, &mut resolved)?;
        }
        let denied = std::mem::take(&mut self.deny);
        self.deny =
            super::canonicalize_optional_paths(denied.clone(), "delete.deny", &mut resolved)?;
        for path in denied {
            // Removing a symlink operates on its entry, not its target. Keep
            // both closed even if the entry is inside a permitted exception.
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                continue;
            };
            if std::fs::symlink_metadata(parent.join(name)).is_ok_and(|info| info.is_symlink()) {
                let parent = canonicalize_required_dir(parent.to_path_buf(), "delete.deny")?;
                self.deny.push(parent.join(name));
            }
        }
        self.deny.sort_unstable();
        self.deny.dedup();
        Ok(())
    }
}

fn delete_is_empty(rule: &Option<DeleteRule>) -> bool {
    rule.as_ref().is_none_or(DeleteRule::is_empty)
}

/// Opt-in rules for a v2 launch envelope. This does not change `SandboxProfile`
/// or the serialization of profiles sent without the envelope.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
#[serde(deny_unknown_fields)]
pub struct SandboxOptionalRules {
    /// Additional Seatbelt scopes. Linux reports Unix connects as unenforced.
    #[serde(
        default,
        deserialize_with = "named_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub nested_socket_scopes: Vec<NestedSocketScope>,
    /// Exact outbound Seatbelt loopback TCP exceptions, including under `Off`.
    /// Linux does not open ports in the isolated network namespace.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loopback_tcp_connect_allow: Vec<u16>,
    /// Existing regular files granted exact read access but not writes on
    /// Seatbelt. Linux requires a read-only bind and refuses if it cannot apply it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_only_files: Vec<PathBuf>,
    /// Seatbelt denies asking macOS to open an app, file or link, and sending
    /// Apple events: what macOS starts on request doesn't inherit the sandbox.
    /// On Linux, bubblewrap hides the sockets of the session bus and of the
    /// user's systemd, and Landlock denies abstract Unix sockets outside the
    /// target. What the computer can't enforce is reported. Direct Landlock
    /// reports the whole rule, unless `local_sockets` closes the ways that the
    /// target could open itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deny_app_launch: bool,
    /// macOS: `/bin/ps` runs without the sandbox. It is a setuid program, and macOS
    /// starts none of those inside one, so without this rule no command sees the list
    /// of processes. `ps` starts no other program and writes only to the streams that it
    /// was given. It shows what every program of this user can read anyway: the
    /// arguments of all processes, and the environment of the user's own. Off by
    /// default. Linux ignores it: `ps` needs nothing there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_ps: bool,
    /// Linux with bubblewrap: show these files read-only at their own path with
    /// the same text, but owned by the target's user. For programs that refuse a
    /// file whose owner isn't root or the user: root is unmapped in the namespace.
    /// The program sees a copy from the start of the sandbox, so a later change of
    /// the real file doesn't reach it. A file that can't be shown this way is
    /// reported and doesn't stop the launch. Other backends ignore the list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub user_owned_files: Vec<PathBuf>,
    /// Linux without bubblewrap: the target connects to a local socket only if
    /// the socket lies below one of these folders, or is one of these entries
    /// itself. Every other Unix connect answers `EPERM`, except to an abstract
    /// socket of the target's own where the kernel can tell it (Linux 6.12).
    /// Each entry must exist at the launch. The target then runs as a grandchild
    /// of the launcher, which ends with the target's status. Other backends ignore
    /// the list; under bubblewrap the mounts decide.
    ///
    /// The rule covers what the target connects itself. The launch is refused if
    /// a standard stream or kept descriptor would lead past it. But a program
    /// outside the sandbox that the target can talk to, through a listed socket
    /// or a pair from the caller, can hand it an open connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_sockets: Option<Vec<PathBuf>>,
    /// Sockets that needn't be in `local_sockets`, which must be set. The caller
    /// gets each connection to one of them over a channel, together with the
    /// process that asked. Ignored where `local_sockets` is.
    #[serde(
        default,
        deserialize_with = "named_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub announced_sockets: Option<AnnouncedSockets>,
    /// Protect names against deletion, moves and replacement. No protection is
    /// applied on Windows.
    #[serde(
        default,
        deserialize_with = "named_option",
        skip_serializing_if = "delete_is_empty"
    )]
    pub delete: Option<DeleteRule>,
}

impl SandboxOptionalRules {
    /// Serialize a named v2 envelope for the launcher's existing profile fd or
    /// file. Requires a v2-capable launcher. Opting in also enables configured
    /// loopback TCP denies in relaxed Seatbelt profiles, even for empty rules.
    pub fn with_profile<'a>(&'a self, profile: &'a SandboxProfile) -> impl Serialize + 'a {
        #[derive(Serialize)]
        struct Envelope<'a> {
            v: u32,
            profile: &'a SandboxProfile,
            rules: &'a SandboxOptionalRules,
        }
        Envelope {
            v: PROFILE_ENVELOPE_VERSION,
            profile,
            rules: self,
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn validate(&self, profile: &SandboxProfile) -> Result<(), SandboxProfileError> {
        if self.loopback_tcp_connect_allow.contains(&0)
            || profile.loopback_tcp_connect_deny.contains(&0)
        {
            return Err(SandboxProfileError::new(
                "loopback TCP ports must be nonzero",
            ));
        }
        if self
            .loopback_tcp_connect_allow
            .iter()
            .any(|port| profile.loopback_tcp_connect_deny.contains(port))
        {
            return Err(SandboxProfileError::new(
                "a loopback TCP port cannot be both allowed and denied",
            ));
        }
        for (index, scope) in self.nested_socket_scopes.iter().enumerate() {
            scope.validate()?;
            if self.nested_socket_scopes[..index].iter().any(|other| {
                other.directory == scope.directory
                    && other.endpoint_name == scope.endpoint_name
                    && (other.folder_prefix.starts_with(&scope.folder_prefix)
                        || scope.folder_prefix.starts_with(&other.folder_prefix))
            }) {
                return Err(SandboxProfileError::new(
                    "nested socket scope patterns overlap",
                ));
            }
        }
        if self.announced_sockets.is_some() && self.local_sockets.is_none() {
            return Err(SandboxProfileError::new(
                "announced_sockets requires local_sockets",
            ));
        }
        for file in &self.read_only_files {
            validate_absolute(file, "read_only_files")?;
            validate_normalized(file, "read_only_files")?;
        }
        #[cfg(target_os = "linux")]
        self.validate_session_sockets(profile, &super::session::SessionDirs::of_launcher())?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn validate_session_sockets(
        &self,
        profile: &SandboxProfile,
        session: &super::session::SessionDirs,
    ) -> Result<(), SandboxProfileError> {
        let Some(mounts) = profile
            .linux_mounts
            .as_ref()
            .filter(|_| self.deny_app_launch)
        else {
            return Ok(());
        };
        for socket in &mounts.allowed_sockets {
            if socket.is_absolute() && session.hides(socket) {
                return Err(SandboxProfileError::new(format!(
                    "linux_mounts.allowed_sockets keeps {} available, but deny_app_launch hides it; remove one of the two",
                    socket.display()
                )));
            }
        }
        Ok(())
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn canonicalize(
        &mut self,
        profile: &SandboxProfile,
    ) -> Result<(), SandboxProfileError> {
        self.validate(profile)?;
        if let Some(delete) = self.delete.as_mut().filter(|rule| !rule.is_empty()) {
            delete.canonicalize()?;
        }
        for scope in &mut self.nested_socket_scopes {
            let directory = canonicalize_required_dir(
                scope.directory.clone(),
                "nested_socket_scopes.directory",
            )?;
            for path in &mut scope.allowed {
                let relative = path
                    .strip_prefix(&scope.directory)
                    .expect("validated nested endpoint");
                let expected = directory.join(relative);
                // A symlink within the pattern must not move an exception to
                // a different folder or endpoint.
                if canonicalize_path(path).ok().as_deref() != Some(&expected)
                    || !std::fs::symlink_metadata(&expected).is_ok_and(|metadata| {
                        use std::os::unix::fs::FileTypeExt;
                        metadata.file_type().is_socket()
                    })
                {
                    return Err(SandboxProfileError::new(format!(
                        "nested socket exception is not an existing socket at its canonical endpoint: {}",
                        path.display()
                    )));
                }
                *path = expected;
            }
            scope.directory = directory;
        }
        for file in &mut self.read_only_files {
            let canonical = canonicalize_path(file).map_err(|error| {
                SandboxProfileError::new(format!(
                    "cannot resolve read-only file {}: {error}",
                    file.display()
                ))
            })?;
            if !canonical.is_file()
                || !std::fs::symlink_metadata(&*file).is_ok_and(|metadata| metadata.is_file())
            {
                return Err(SandboxProfileError::new(format!(
                    "read-only path is not a regular file: {}",
                    file.display()
                )));
            }
            *file = canonical;
        }
        self.validate(profile)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl NestedSocketScope {
    fn validate(&self) -> Result<(), SandboxProfileError> {
        validate_absolute(&self.directory, "nested_socket_scopes.directory")?;
        validate_normalized(&self.directory, "nested_socket_scopes.directory")?;
        let literal_component = |text: &str| {
            !matches!(text, "" | "." | "..")
                && !text.contains(['/', '\\', '*', '?', '[', ']'])
                && !text.chars().any(char::is_control)
        };
        if !literal_component(&self.folder_prefix) || !literal_component(&self.endpoint_name) {
            return Err(SandboxProfileError::new(
                "nested socket scope requires a literal folder prefix and endpoint name",
            ));
        }
        for path in &self.allowed {
            validate_normalized(path, "nested_socket_scopes.allowed")?;
            if !self.matches(path) {
                return Err(SandboxProfileError::new(
                    "socket exception does not match its nested scope",
                ));
            }
        }
        Ok(())
    }

    fn matches(&self, path: &Path) -> bool {
        let Ok(relative) = path.strip_prefix(&self.directory) else {
            return false;
        };
        let mut components = relative.components();
        matches!(
            (components.next(), components.next(), components.next()),
            (Some(Component::Normal(folder)), Some(Component::Normal(endpoint)), None)
                if folder.to_str().is_some_and(|s| s.starts_with(&self.folder_prefix))
                    && endpoint == self.endpoint_name.as_str()
        )
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProfileV2 {
    #[serde(rename = "v")]
    pub _version: u32,
    pub profile: Named<SandboxProfile>,
    pub rules: Named<SandboxOptionalRules>,
}

/// The embedded v1 value still uses the v1 model, but positional struct
/// encodings accepted by Serde's v1 decoder are not part of the v2 protocol.
/// Run this shape check on the original bytes, after typed field validation.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn require_nested_profile_objects(bytes: &[u8]) -> serde_json::Result<()> {
    use super::{LinuxMountPolicy, ReadableNames, SocketScope};

    #[derive(Deserialize)]
    struct Envelope {
        #[serde(rename = "profile")]
        _profile: Named<ProfileObjects>,
    }

    #[derive(Deserialize)]
    struct ProfileObjects {
        #[serde(default, rename = "data_policy")]
        _data: Option<Named<DataObjects>>,
        #[serde(default, rename = "socket_scope")]
        _socket: Option<Named<SocketScope>>,
        #[serde(default, rename = "linux_mounts")]
        _mounts: Option<Named<LinuxMountPolicy>>,
    }

    #[derive(Deserialize)]
    struct DataObjects {
        #[serde(default, rename = "readable_names_in")]
        _names: Option<Named<ReadableNames>>,
    }

    serde_json::from_slice::<Named<Envelope>>(bytes).map(drop)
}

/// Derive checks duplicate and unknown fields. Require maps as well: derive
/// would otherwise accept positional sequences for struct values.
pub(crate) struct Named<T>(pub T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Named<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MapOnly<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> de::Visitor<'de> for MapOnly<T> {
            type Value = Named<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object with named fields")
            }

            fn visit_map<M: de::MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(de::value::MapAccessDeserializer::new(map)).map(Named)
            }
        }
        deserializer.deserialize_map(MapOnly(PhantomData))
    }
}

fn named_list<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<NestedSocketScope>, D::Error> {
    Vec::<Named<NestedSocketScope>>::deserialize(deserializer)
        .map(|scopes| scopes.into_iter().map(|Named(scope)| scope).collect())
}

fn named_option<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Option::<Named<T>>::deserialize(deserializer).map(|value| value.map(|Named(value)| value))
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[test]
fn sandbox_v2_rejects_conflicting_ports_and_ambiguous_socket_scopes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut profile = SandboxProfile::build(
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        root.clone(),
    )
    .unwrap();
    let mut rules = SandboxOptionalRules::default();
    profile.loopback_tcp_connect_deny = vec![4100];
    rules.loopback_tcp_connect_allow = vec![4100];
    assert!(rules
        .validate(&profile)
        .unwrap_err()
        .to_string()
        .contains("both allowed and denied"));
    rules.loopback_tcp_connect_allow = vec![4200];
    let scope = |prefix, name, allowed| NestedSocketScope::new(root.clone(), prefix, name, allowed);
    rules.nested_socket_scopes = vec![
        scope("call-", "endpoint.sock", vec![]),
        scope("call-own", "endpoint.sock", vec![]),
    ];
    assert!(rules
        .validate(&profile)
        .unwrap_err()
        .to_string()
        .contains("overlap"));
    for (prefix, name) in [
        ("call-*", "endpoint.sock"),
        ("call-", "*.sock"),
        ("", "endpoint.sock"),
        ("call-", "more/endpoint.sock"),
    ] {
        rules.nested_socket_scopes = vec![scope(prefix, name, vec![])];
        assert!(rules.validate(&profile).is_err());
    }
    for path in [
        "different/endpoint.sock",
        "call-own/site/endpoint.sock",
        "call-own/endpointXsock",
        "endpoint.sock",
    ] {
        rules.nested_socket_scopes = vec![scope("call-", "endpoint.sock", vec![root.join(path)])];
        assert!(rules.validate(&profile).is_err(), "accepted {path}");
    }
    rules.nested_socket_scopes = vec![
        scope(
            "call-",
            "endpoint.sock",
            vec![root.join("call-/endpoint.sock")],
        ),
        scope("other-", "endpoint.sock", vec![]),
    ];
    rules.validate(&profile).unwrap();
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[test]
fn user_owned_files_are_optional_and_leave_other_forms_unchanged() {
    let old = r#"{"read_only_files":["/fixture"],"deny_app_launch":true}"#;
    let mut rules: SandboxOptionalRules = serde_json::from_str(old).unwrap();
    assert!(rules.user_owned_files.is_empty());
    assert_eq!(serde_json::to_string(&rules).unwrap(), old);
    assert_eq!(
        serde_json::to_string(&SandboxOptionalRules::default()).unwrap(),
        "{}"
    );

    rules.user_owned_files = vec!["/etc/fixture".into()];
    let new = serde_json::to_string(&rules).unwrap();
    assert!(
        new.ends_with(r#","user_owned_files":["/etc/fixture"]}"#),
        "{new}"
    );
    assert_eq!(
        serde_json::from_str::<SandboxOptionalRules>(&new).unwrap(),
        rules
    );
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[test]
fn local_socket_rules_have_named_fields_and_need_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let profile =
        SandboxProfile::build(vec![], vec![], vec![], vec![], vec![], vec![], vec![], root)
            .unwrap();
    // An empty list closes every socket, so it must not be read as no list.
    let mut rules: SandboxOptionalRules = serde_json::from_str(r#"{"local_sockets":[]}"#).unwrap();
    assert_eq!(rules.local_sockets, Some(vec![]));
    assert_eq!(
        serde_json::to_string(&rules).unwrap(),
        r#"{"local_sockets":[]}"#
    );
    rules.validate(&profile).unwrap();

    rules.announced_sockets = Some(AnnouncedSockets::new(vec!["/fixture".into()], 7));
    let text = serde_json::to_string(&rules).unwrap();
    assert!(
        text.ends_with(r#","announced_sockets":{"paths":["/fixture"],"channel":7}}"#),
        "{text}"
    );
    assert_eq!(
        serde_json::from_str::<SandboxOptionalRules>(&text).unwrap(),
        rules
    );
    let positional = r#"{"local_sockets":[],"announced_sockets":[["/fixture"],7]}"#;
    assert!(serde_json::from_str::<SandboxOptionalRules>(positional).is_err());
    rules.validate(&profile).unwrap();
    rules.local_sockets = None;
    assert_eq!(
        rules.validate(&profile).unwrap_err().to_string(),
        "announced_sockets requires local_sockets"
    );
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn deny_app_launch_refuses_an_allowed_session_socket() {
    use super::session::SessionDirs;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let users = root.join("users");
    let other = root.join("other");
    std::fs::create_dir_all(users.join("7")).unwrap();
    std::fs::create_dir(&other).unwrap();
    std::fs::write(users.join("7/bus"), b"").unwrap();
    std::os::unix::fs::symlink(&users, root.join("alias")).unwrap();
    std::os::unix::fs::symlink(users.join("7/bus"), root.join("bus-link")).unwrap();
    let generated = root.join("generated");
    std::fs::create_dir(&generated).unwrap();
    let address = format!(
        "unix:path={0}/session%2dbus;unix:dir={0}/generated",
        root.display()
    );
    let session = SessionDirs::new(
        users.clone(),
        7,
        Some(other.clone().into()),
        Some(address.into()),
    );

    let mut profile = SandboxProfile::build(
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        root.clone(),
    )
    .unwrap();
    let mut rules = SandboxOptionalRules {
        deny_app_launch: true,
        ..Default::default()
    };
    let mut check = |socket: PathBuf, rules: &SandboxOptionalRules| {
        profile.linux_mounts = Some(super::LinuxMountPolicy {
            allowed_sockets: vec![socket],
            ..Default::default()
        });
        rules.validate_session_sockets(&profile, &session)
    };
    for socket in [
        users.join("7/bus"),
        users.join("7/systemd/private"),
        other.join("dbus-1/later"),
        root.join("alias/7/bus"),
        root.join("bus-link"),
        root.join("session-bus"),
        generated.join("dbus-x1"),
    ] {
        assert_eq!(
            check(socket.clone(), &rules).unwrap_err().to_string(),
            format!(
                "linux_mounts.allowed_sockets keeps {} available, but deny_app_launch hides it; remove one of the two",
                socket.display()
            )
        );
    }
    check(users.join("7/keyring"), &rules).unwrap();
    check(users.join("8/bus"), &rules).unwrap();
    check(generated.join("other"), &rules).unwrap();
    rules.deny_app_launch = false;
    check(users.join("7/bus"), &rules).unwrap();
}

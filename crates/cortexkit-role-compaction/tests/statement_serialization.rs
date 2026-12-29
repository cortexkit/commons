use cortexkit_role_compaction::{
    notice::Conditions,
    read::Cursor,
    ride::RideCause,
    rules::{EditCost, ProviderRules, SignedParts},
    setup::{ForkedFrom, Limits, ModelRef, PageLimits, SetupAnswer, SetupRequest, WindowLimits},
    tokens::SurfaceTokens,
    view::AppliedView,
    SignedFloor,
};

// Captured from the 0.3.7 derived serializers with every non-ordering optional
// field set. Literal bytes pin key order, which a serde_json::Value would lose.
const SETUP_LEGACY: &str = r#"{"signed_floor":{"through":"floor-entry"},"preset":"example-preset","child_harness":"example-harness","model":{"provider":"example-provider","model":"example-model","variant":"example-variant","service_tier":"example-tier"},"accepts_images":true,"view_anchor":true,"limits":{"page":{"max_entries":10,"max_bytes":20},"select_max":30,"window":{"entries":40,"bytes":50}},"context_window":200000,"output_reserve":8000,"rules":{"signed_parts":"bound","history_edit_cost":"suffix"},"detects":["over_limit"],"applied_view":{"version":3,"checksum":"view-checksum"},"newest":{"ordinal":7,"mid":"newest-entry","digest":"entry-digest"},"now":17}"#;
const CONDITIONS_LEGACY: &str = r#"{"model":{"provider":"example-provider","model":"example-model","variant":"example-variant","service_tier":"example-tier"},"signed_floor":{"through":"floor-entry"},"accepts_images":true,"context_window":200000,"output_reserve":8000,"rules":{"signed_parts":"bound","history_edit_cost":"suffix"},"last_prompt_tokens":1234,"last_prompt_view":3,"system_tokens":{"count":111,"exact":true},"tools_tokens":{"count":222,"exact":false},"notes_tokens":{"count":333,"exact":true},"window_over_budget":true}"#;

fn model() -> ModelRef {
    ModelRef::new("example-provider", "example-model")
        .with_variant("example-variant")
        .with_service_tier("example-tier")
}

fn rules() -> ProviderRules {
    ProviderRules::new(SignedParts::Bound, EditCost::Suffix)
}

fn setup() -> SetupRequest {
    let mut setup = SetupRequest::new(
        "example-preset",
        model(),
        200_000,
        8_000,
        rules(),
        vec![RideCause::OverLimit],
        17,
    );
    setup.signed_floor = Some(SignedFloor::new("floor-entry"));
    setup.child_harness = Some("example-harness".into());
    setup.accepts_images = Some(true);
    setup.view_anchor = Some(true);
    setup.limits = Some(
        Limits::new()
            .with_page(PageLimits::new().with_max_entries(10).with_max_bytes(20))
            .with_select_max(30)
            .with_window(WindowLimits::new().with_entries(40).with_bytes(50)),
    );
    setup.applied_view = Some(AppliedView::new(3, "view-checksum"));
    setup.newest = Some(Cursor::new(7, "newest-entry", "entry-digest"));
    setup
}

fn conditions() -> Conditions {
    let mut conditions = Conditions::new(model(), 200_000, 8_000, rules());
    conditions.signed_floor = Some(SignedFloor::new("floor-entry"));
    conditions.accepts_images = Some(true);
    conditions.last_prompt_tokens = Some(1_234);
    conditions.last_prompt_view = Some(3);
    conditions.system_tokens = Some(SurfaceTokens::new(111, true));
    conditions.tools_tokens = Some(SurfaceTokens::new(222, false));
    conditions.notes_tokens = Some(SurfaceTokens::new(333, true));
    conditions.window_over_budget = Some(true);
    conditions
}

#[test]
fn legacy_statements_keep_derive_key_order() {
    assert_eq!(
        [
            serde_json::to_string(&setup()).unwrap(),
            serde_json::to_string(&conditions()).unwrap()
        ],
        [SETUP_LEGACY, CONDITIONS_LEGACY],
    );
}

#[test]
fn view_in_setup_is_absent_unless_stated_and_follows_view_anchor() {
    assert!(!SETUP_LEGACY.contains("view_in_setup"));
    for flag in [true, false] {
        let wire = serde_json::to_string(&setup().with_view_in_setup(flag)).unwrap();
        assert_eq!(
            wire,
            SETUP_LEGACY.replacen(
                r#""view_anchor":true,"#,
                &format!(r#""view_anchor":true,"view_in_setup":{flag},"#),
                1
            )
        );
        let read: SetupRequest = serde_json::from_str(&wire).unwrap();
        assert_eq!(read.view_in_setup, Some(flag));
    }
}

/// A provider that doesn't declare the capability never sees the member, and
/// no statement changes for a host that didn't compact by itself.
#[test]
fn the_hosts_own_compaction_is_named_only_to_a_provider_that_declares_it() {
    let through = || Cursor::new(4, "message-d", "message-digest");
    assert!(!SETUP_LEGACY.contains("host_compacted_through"));
    for declared in [true, false] {
        let setup_wire =
            serde_json::to_string(&setup().with_host_compacted_through(through(), declared))
                .unwrap();
        assert_eq!(setup_wire == SETUP_LEGACY, !declared);
        let read: SetupRequest = serde_json::from_str(&setup_wire).unwrap();
        assert_eq!(read.host_compacted_through, declared.then(through));
        let provides = [if declared {
            cortexkit_role_compaction::COMPACTION_HOST_COMPACTED_PROVIDES.to_owned()
        } else {
            "compaction-host-compacted/v1-extra".to_owned()
        }];
        assert_eq!(
            cortexkit_role_compaction::provides_host_compacted(&provides),
            declared
        );
    }
}

#[test]
fn a_host_that_can_compact_says_so_and_an_answer_leaves_it_to_the_host() {
    assert!(!SETUP_LEGACY.contains("host_can_compact"));
    for flag in [true, false] {
        let wire = serde_json::to_string(&setup().with_host_can_compact(flag)).unwrap();
        let read: SetupRequest = serde_json::from_str(&wire).unwrap();
        assert_eq!(read.host_can_compact, Some(flag));
    }
    for head in [true, false] {
        let wire = format!(r#"{{"answer":"host_compacts","head":{head}}}"#);
        let read: SetupAnswer = serde_json::from_str(&wire).unwrap();
        assert_eq!(read, SetupAnswer::HostCompacts { head });
        assert_eq!(serde_json::to_string(&read).unwrap(), wire);
    }
    // Without `head` a runner couldn't tell whether views will come.
    assert!(serde_json::from_str::<SetupAnswer>(r#"{"answer":"host_compacts"}"#).is_err());
}

/// A fork's origin is named only to a provider that can copy from it, and
/// without the whole origin the member doesn't read at all.
#[test]
fn a_forks_origin_is_named_only_to_a_provider_that_declares_it() {
    let origin = || {
        ForkedFrom::new(
            "example-harness",
            "example-origin",
            Cursor::new(4, "message-d", "message-digest"),
            "origin-message-d",
        )
    };
    assert!(!SETUP_LEGACY.contains("forked_from"));
    for declared in [true, false] {
        let wire = serde_json::to_string(&setup().with_forked_from(origin(), declared)).unwrap();
        assert_eq!(wire == SETUP_LEGACY, !declared);
        let read: SetupRequest = serde_json::from_str(&wire).unwrap();
        assert_eq!(read.forked_from, declared.then(origin));
        let provides = [if declared {
            cortexkit_role_compaction::COMPACTION_FORKS_PROVIDES.to_owned()
        } else {
            "compaction-forks/v1-extra".to_owned()
        }];
        assert_eq!(
            cortexkit_role_compaction::provides_forks(&provides),
            declared
        );
    }
    let whole = serde_json::to_value(origin()).unwrap();
    for member in ["harness", "session", "through", "origin_mid"] {
        let mut part = whole.clone();
        part.as_object_mut().unwrap().remove(member);
        assert!(
            serde_json::from_value::<ForkedFrom>(part).is_err(),
            "an origin without {member} was read"
        );
    }
}

#[test]
fn stamped_statements_put_epoch_and_stamp_first() {
    let setup = setup()
        .with_statement_order("89abcdef0123456789abcdef01234567", 42, true)
        .unwrap();
    let conditions = conditions()
        .with_statement_order("89abcdef0123456789abcdef01234567", 42, true)
        .unwrap();
    let prefix = r#"{"statement_epoch":"89abcdef0123456789abcdef01234567","statement_seq":42,"#;
    assert_eq!(
        serde_json::to_string(&setup).unwrap(),
        format!("{prefix}{}", &SETUP_LEGACY[1..])
    );
    assert_eq!(
        serde_json::to_string(&conditions).unwrap(),
        format!("{prefix}{}", &CONDITIONS_LEGACY[1..])
    );
}

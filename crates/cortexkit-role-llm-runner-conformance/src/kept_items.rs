//! Refresh checks that distinguish a silent catalog from a withdrawn tool.

use std::{
    collections::BTreeSet,
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use cortexkit_role_harness::CrashDriver;
use cortexkit_role_llm_runner::{
    baseline::Baseline,
    capabilities as groups, errors, ops, rungs,
    send::SendReply,
    session_change::{FlushPrefixRequest, RefreshRequest},
};
use serde_json::{json, Map, Value};

use crate::{
    cases::{Case, Ending, Session},
    drive::{call, decode, expect_error, expect_ok, wait_run_end, Mint},
    send_helpers::send,
    session_change::{applied, baseline, check_accepted, run_once, tool_rungs},
    Capability, LlmRunnerSubject, ModelRequestObservation, RunnerRoute, Script, ScriptedPart,
    ScriptedToolCall, ScriptedTurn, SCRIPTED_TOOL,
};

pub(crate) const RESTART: &str = "kept_items_second_refresh_and_restart";

/// What the scripted provider or daemon does when asked for the tool catalog.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum KeptItemsCatalog {
    /// Answer with the original definition of [`SCRIPTED_TOOL`].
    Available,
    /// Answer with the provider's `store_damaged` error, not retryable and
    /// without a `field`. A catalog failure is not a tool-call failure.
    StoreDamaged,
    /// Withhold the catalog reply until the runner or transport's short test
    /// fetch deadline expires. Do not send a provider error named `timeout`.
    Timeout,
    /// Answer successfully but omit [`SCRIPTED_TOOL`] from the catalog.
    WithoutTool,
    /// The daemon reports no such module, not a module expected back later.
    UnknownModule,
    /// Answer with a refusal naming the item's `preset` in `field`.
    RefusePreset,
}

/// A session's first-send fields and a provider-side catalog journal counter.
/// The fixture is shared with the adapter so the kit can establish that a
/// refresh exercised the scripted outcome instead of reusing a cache.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct KeptItemsFixture {
    pub provider: String,
    pub first_send_fields: Map<String, Value>,
    fetches: Arc<AtomicUsize>,
}

impl KeptItemsFixture {
    pub fn new(provider: impl Into<String>, first_send_fields: Map<String, Value>) -> Self {
        Self {
            provider: provider.into(),
            first_send_fields,
            fetches: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Call at the provider boundary for each actual incoming catalog request,
    /// including requests whose reply is withheld. Never count fixture setup.
    pub fn record_fetch(&self) {
        self.fetches.fetch_add(1, Ordering::SeqCst);
    }

    fn fetch_count(&self) -> usize {
        self.fetches.load(Ordering::SeqCst)
    }

    fn refresh_plan(
        &self,
        generation: u64,
        change_preset: bool,
    ) -> Result<Map<String, Value>, String> {
        let mut plan = self
            .first_send_fields
            .get("plan")
            .and_then(Value::as_object)
            .cloned()
            .ok_or("optional provider fixture supplied no first-send plan")?;
        let items = plan
            .get_mut("tool_items")
            .and_then(Value::as_array_mut)
            .ok_or("optional provider fixture supplied no tool_items")?;
        let mut items = items
            .iter_mut()
            .filter(|item| item["provider"] == self.provider);
        let item = items
            .next()
            .ok_or("optional provider fixture is missing its tool item")?;
        if items.next().is_some() || item["optional"] != true || !item["preset"].is_string() {
            return Err(
                "expected one optional tool item with a preset for the fixture provider".into(),
            );
        }
        if change_preset {
            item["preset"] = json!(format!("{}-changed", item["preset"].as_str().unwrap()));
        }
        // Change the plan identity without changing what the item asks the
        // provider for. A generation alone would not exercise a changed plan.
        plan.insert("conformance_refresh".into(), json!(generation));
        Ok(plan)
    }
}

type Check<T = ()> = Result<T, String>;

fn gap(reason: impl Into<String>) -> Ending {
    Ending::Skipped {
        missing: vec![],
        reason: reason.into(),
    }
}

fn outcome_gap(outcome: KeptItemsCatalog) -> Ending {
    gap(format!(
        "adapter cannot arrange the kept_items catalog outcome {outcome:?}"
    ))
}

async fn configure<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    outcome: KeptItemsCatalog,
) -> Check<Option<KeptItemsFixture>> {
    case.subject
        .kept_items_fixture(&session.name, outcome)
        .await
        .map_err(|e| format!("configuring the kept_items catalog to {outcome:?}: {e}"))
}

const OPENING: &str = "kept items opening prompt";
const OPENING_ANSWER: &str = "kept items opening answer";

fn text(text: &str) -> ScriptedTurn {
    ScriptedTurn::new(vec![ScriptedPart::Text(text.into())])
}

fn tool_turn(tool: &ScriptedToolCall) -> ScriptedTurn {
    ScriptedTurn::new(vec![ScriptedPart::ToolCall(tool.clone())])
}

fn definition(request: &ModelRequestObservation) -> Check<&Value> {
    if !request.tools.iter().any(|name| name == SCRIPTED_TOOL) {
        return Err(format!(
            "expected model request to offer {SCRIPTED_TOOL}, got {:?}",
            request.tools
        ));
    }
    request
        .tool_definitions
        .as_ref()
        .and_then(|tools| tools.get(SCRIPTED_TOOL))
        .filter(|definition| definition.is_object())
        .ok_or_else(|| format!("expected the captured model-facing definition of {SCRIPTED_TOOL}"))
}

fn is_absent(baseline: &Baseline, fixture: &KeptItemsFixture) -> bool {
    baseline
        .absent_items_in_force()
        .iter()
        .any(|item| item.provider == fixture.provider)
}

/// A prefix need not contain an item that was added by an append. If it does,
/// its digest still describes the frozen prefix, not a later fetch.
fn item_digest<'a>(baseline: &'a Baseline, fixture: &KeptItemsFixture) -> Check<Option<&'a str>> {
    let mut items = baseline
        .items
        .iter()
        .filter(|item| item.provider == fixture.provider);
    match (items.next(), items.next()) {
        (item, None)
            if !is_absent(baseline, fixture)
                && item.is_none_or(|item| !item.item_digest.is_empty()) =>
        {
            Ok(item.map(|item| item.item_digest.as_str()))
        }
        _ => Err(format!(
            "expected optional item from {} not absent from the current plan; prefix items {:?}, current absent_items {:?}",
            fixture.provider, baseline.items, baseline.absent_items_in_force()
        )),
    }
}

fn prefix_digest<'a>(baseline: &'a Baseline, fixture: &KeptItemsFixture) -> Check<&'a str> {
    item_digest(baseline, fixture)?
        .ok_or_else(|| format!("expected {} in the frozen prefix's items", fixture.provider))
}

fn absent(baseline: &Baseline, fixture: &KeptItemsFixture) -> Check {
    if !is_absent(baseline, fixture)
        || (baseline.effective.is_none()
            && baseline
                .items
                .iter()
                .any(|item| item.provider == fixture.provider))
    {
        return Err(format!(
            "expected optional item from {} absent from the current plan; prefix items {:?}, current absent_items {:?}",
            fixture.provider, baseline.items, baseline.absent_items_in_force()
        ));
    }
    Ok(())
}

fn kept(before: &Baseline, after: &Baseline, fixture: &KeptItemsFixture) -> Check {
    let (old, new) = (
        prefix_digest(before, fixture)?,
        item_digest(after, fixture)?,
    );
    if new.is_some_and(|new| old != new) {
        return Err(format!(
            "expected optional item from {} to keep its digest {old}, got {new:?}",
            fixture.provider
        ));
    }
    Ok(())
}

fn unchanged_input(first: &ModelRequestObservation, next: &ModelRequestObservation) -> Check {
    if definition(first)? != definition(next)? {
        return Err(format!(
            "expected the identical model-facing definition of {SCRIPTED_TOOL}"
        ));
    }
    if first.rendered.is_empty()
        || next.rendered.is_empty()
        || first.system_text.is_none()
        || next.system_text.is_none()
    {
        return Err(
            "expected model-ingress text and system text observations for kept_items".into(),
        );
    }
    // History gains ordinary turns. The scripted prompts and answers never
    // mention the tool, so a new mention is not part of that growing history.
    if first.system_text != next.system_text
        || next
            .rendered
            .iter()
            .any(|text| text.contains(SCRIPTED_TOOL) && !first.rendered.contains(text))
    {
        return Err(format!(
            "expected unchanged system text and no model note about {SCRIPTED_TOOL} going away"
        ));
    }
    Ok(())
}

fn not_offered(request: &ModelRequestObservation) -> Check {
    if request.tools.iter().any(|name| name == SCRIPTED_TOOL) {
        return Err(format!(
            "expected {SCRIPTED_TOOL} not to be offered after the item went away; tools {:?}",
            request.tools
        ));
    }
    Ok(())
}

async fn check_call<S: LlmRunnerSubject>(subject: &S, tool: &ScriptedToolCall) -> Check {
    let count = subject.tool_invocations(&tool.arguments).await;
    if count != 1 {
        return Err(format!(
            "expected one real call of the kept tool at its provider, got {count}"
        ));
    }
    Ok(())
}

fn request(
    fixture: &KeptItemsFixture,
    generation: u64,
    policy: &str,
    change_preset: bool,
    refetch: bool,
) -> Check<RefreshRequest> {
    let request = RefreshRequest::new(
        fixture.refresh_plan(generation, change_preset)?,
        policy,
        generation,
    );
    Ok(if refetch {
        request.with_refetch(vec![fixture.provider.clone()])
    } else {
        request
    })
}

async fn fetch<R: RunnerRoute>(
    route: &R,
    fixture: &KeptItemsFixture,
    outcome: KeptItemsCatalog,
    request: &RefreshRequest,
) -> Check<crate::route::Reply> {
    let before = fixture.fetch_count();
    let reply = call(route, ops::SESSION_REFRESH, json!(request)).await?;
    if outcome != KeptItemsCatalog::UnknownModule && before == fixture.fetch_count() {
        return Err(format!("expected a fresh catalog request to {} exercising {outcome:?}, but the provider saw none", fixture.provider));
    }
    Ok(reply)
}

async fn accept<R: RunnerRoute>(
    route: &R,
    fixture: &KeptItemsFixture,
    outcome: KeptItemsCatalog,
    request: &RefreshRequest,
) -> Check {
    check_accepted(
        fetch(route, fixture, outcome, request).await?,
        &request.policy,
        request.generation,
    )?;
    let accepted = baseline(route).await?.accepted_generation;
    if accepted != request.generation {
        return Err(format!(
            "expected baseline accepted_generation {}, got {accepted}",
            request.generation
        ));
    }
    Ok(())
}

async fn flush_if_needed<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    route: &S::Route,
    policy: &str,
) -> Check
where
    S::Route: RunnerRoute,
{
    if policy == rungs::ON_PREFIX_REBUILD {
        expect_ok(
            "session.flush_prefix",
            call(
                route,
                ops::SESSION_FLUSH_PREFIX,
                json!(FlushPrefixRequest::new(case.mint.next("kept-items-flush"))),
            )
            .await?,
        )?;
    }
    Ok(())
}

fn tool_change_policy(before: &Baseline) -> Check<Option<&'static str>> {
    let supported = tool_rungs(before)?;
    Ok([rungs::IMMEDIATELY, rungs::ON_PREFIX_REBUILD]
        .into_iter()
        .find(|rung| supported.iter().any(|supported| supported == rung)))
}

async fn open<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
    turns: Vec<ScriptedTurn>,
) -> Check<Session<S::Route>>
where
    S::Route: RunnerRoute,
{
    case.open(
        name,
        Script {
            turns: std::iter::once(text(OPENING_ANSWER)).chain(turns).collect(),
        },
    )
    .await
}

async fn admit<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
    fixture: &KeptItemsFixture,
) -> Check<(String, Baseline, ModelRequestObservation)>
where
    S::Route: RunnerRoute,
{
    let fetches = fixture.fetch_count();
    let reply = send(
        case,
        session,
        Some(&fixture.first_send_fields),
        OPENING,
        &Map::new(),
    )
    .await?;
    let run = wait_run_end(case.subject, &session.route, case.declared, None, &reply)
        .await?
        .run_id;
    if fixture.fetch_count() == fetches {
        return Err(format!(
            "expected admission to fetch the optional item from {}",
            fixture.provider
        ));
    }
    let first = first_after(case.subject, &session.name, 0).await?;
    Ok((run, baseline(&session.route).await?, first))
}

async fn first_after<S: LlmRunnerSubject>(
    subject: &S,
    session: &str,
    index: usize,
) -> Check<ModelRequestObservation> {
    subject
        .model_requests(session)
        .await
        .map_err(|e| format!("observing kept_items model requests: {e}"))?
        .into_iter()
        .nth(index)
        .ok_or_else(|| format!("expected a model request at index {index}"))
}

pub(crate) async fn run<S: LlmRunnerSubject>(case: &Case<'_, S>, name: &str) -> Check<Ending>
where
    S::Route: RunnerRoute,
{
    let describe = case.checked_describe().await?;
    if !describe.declares(groups::KEPT_ITEMS) {
        return Err("subject declares kept_items but role.describe does not".into());
    }
    let tool_versions = describe.declares(groups::TOOL_VERSIONS);
    if name == "kept_items_refetch_unavailable" && !tool_versions {
        return Ok(Ending::Inapplicable("tool_versions is not declared".into()));
    }
    use KeptItemsCatalog::*;
    match name {
        "kept_items_refusal" => retained(case, name, StoreDamaged).await,
        "kept_items_timeout" => retained(case, name, Timeout).await,
        "kept_items_refetch_unavailable" => refetch_unavailable(case, name).await,
        "kept_items_answer_without_tool" => gone(case, name, WithoutTool, false).await,
        "kept_items_unknown_module" => gone(case, name, UnknownModule, false).await,
        "kept_items_refused_preset" => gone(case, name, RefusePreset, false).await,
        "kept_items_changed_preset" => gone(case, name, StoreDamaged, true).await,
        "kept_items_never_answered" => never_answered(case, name, tool_versions).await,
        _ => Err(format!("unknown kept_items case {name}")),
    }
}

async fn retained<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
    outcome: KeptItemsCatalog,
) -> Check<Ending>
where
    S::Route: RunnerRoute,
{
    let tool = case.mint.call(&case.mint.next("kept-call"));
    let mut session = open(case, name, vec![tool_turn(&tool), text("tool call done")]).await?;
    let Some(fixture) = configure(case, &session, KeptItemsCatalog::Available).await? else {
        return Ok(outcome_gap(KeptItemsCatalog::Available));
    };
    let (opening, before, first) = admit(case, &mut session, &fixture).await?;
    let generation = before.accepted_generation + 1;
    if configure(case, &session, outcome).await?.is_none() {
        return Ok(outcome_gap(outcome));
    }
    let request = request(&fixture, generation, rungs::IMMEDIATELY, false, false)?;
    accept(&session.route, &fixture, outcome, &request).await?;
    run_once(case, &mut session, Some(&opening)).await?;
    applied(&session.route, generation).await?;
    kept(&before, &baseline(&session.route).await?, &fixture)?;
    unchanged_input(&first, &first_after(case.subject, &session.name, 1).await?)?;
    check_call(case.subject, &tool).await?;
    Ok(Ending::Passed)
}

async fn gone<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
    outcome: KeptItemsCatalog,
    change_preset: bool,
) -> Check<Ending>
where
    S::Route: RunnerRoute,
{
    let mut session = open(case, name, vec![text("after removal")]).await?;
    let Some(fixture) = configure(case, &session, KeptItemsCatalog::Available).await? else {
        return Ok(outcome_gap(KeptItemsCatalog::Available));
    };
    let (opening, before, first) = admit(case, &mut session, &fixture).await?;
    prefix_digest(&before, &fixture)?;
    definition(&first)?;
    let Some(policy) = tool_change_policy(&before)? else {
        return Ok(gap(
            "the session cannot apply a tool change immediately or with flush_prefix",
        ));
    };
    if configure(case, &session, outcome).await?.is_none() {
        return Ok(outcome_gap(outcome));
    }
    let generation = before.accepted_generation + 1;
    let request = request(&fixture, generation, policy, change_preset, false)?;
    accept(&session.route, &fixture, outcome, &request).await?;
    flush_if_needed(case, &session.route, policy).await?;
    run_once(case, &mut session, Some(&opening)).await?;
    applied(&session.route, generation).await?;
    not_offered(&first_after(case.subject, &session.name, 1).await?)?;
    if outcome != KeptItemsCatalog::WithoutTool {
        absent(&baseline(&session.route).await?, &fixture)?;
    }
    Ok(Ending::Passed)
}

async fn refetch_unavailable<S: LlmRunnerSubject>(case: &Case<'_, S>, name: &str) -> Check<Ending>
where
    S::Route: RunnerRoute,
{
    use KeptItemsCatalog::{Available, StoreDamaged};
    let tool = case.mint.call(&case.mint.next("refetch-call"));
    let mut session = open(case, name, vec![tool_turn(&tool), text("tool call done")]).await?;
    let Some(fixture) = configure(case, &session, Available).await? else {
        return Ok(outcome_gap(Available));
    };
    let (opening, before, first) = admit(case, &mut session, &fixture).await?;
    prefix_digest(&before, &fixture)?;
    definition(&first)?;
    if configure(case, &session, StoreDamaged).await?.is_none() {
        return Ok(outcome_gap(StoreDamaged));
    }
    let request = request(
        &fixture,
        before.accepted_generation + 1,
        rungs::IMMEDIATELY,
        false,
        true,
    )?;
    let snapshot = || {
        case.subject
            .upfront_durable_state(case.handle.inner(), &session.name)
    };
    let durable = snapshot().await.map_err(|e| e.to_string())?;
    let reply = fetch(&session.route, &fixture, StoreDamaged, &request).await?;
    let expected = format!(
        "expected retryable fetch_unavailable naming {} for an explicit refetch",
        fixture.provider
    );
    let error = expect_error(&expected, reply)?;
    if error.code != errors::FETCH_UNAVAILABLE
        || !error.detail.as_ref().is_some_and(|detail| {
            detail["provider"] == fixture.provider && detail["retryable"] == true
        })
    {
        return Err(format!("{expected}; got {error:?}"));
    }
    if baseline(&session.route).await? != before
        || snapshot().await.map_err(|e| e.to_string())? != durable
    {
        return Err("expected a refused refetch to write nothing and leave the entire baseline, including accepted_generation, unchanged".into());
    }
    run_once(case, &mut session, Some(&opening)).await?;
    unchanged_input(&first, &first_after(case.subject, &session.name, 1).await?)?;
    check_call(case.subject, &tool).await?;
    if configure(case, &session, Available).await?.is_none() {
        return Ok(outcome_gap(Available));
    }
    accept(&session.route, &fixture, Available, &request).await?;
    Ok(Ending::Passed)
}

async fn never_answered<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
    tool_versions: bool,
) -> Check<Ending>
where
    S::Route: RunnerRoute,
{
    use KeptItemsCatalog::{Available, StoreDamaged};
    let tool = case.mint.call(&case.mint.next("recovered-call"));
    let mut session = open(case, name, vec![tool_turn(&tool), text("tool call done")]).await?;
    let Some(fixture) = configure(case, &session, StoreDamaged).await? else {
        return Ok(outcome_gap(StoreDamaged));
    };
    let (opening, before, first) = admit(case, &mut session, &fixture).await?;
    absent(&before, &fixture)?;
    not_offered(&first)?;
    if !tool_versions {
        return Ok(Ending::PassedWithInapplicableRule(
            "recovery by refetch requires tool_versions".into(),
        ));
    }
    let Some(policy) = tool_change_policy(&before)? else {
        return Ok(gap(
            "the session cannot apply a tool change immediately or with flush_prefix",
        ));
    };
    if configure(case, &session, Available).await?.is_none() {
        return Ok(outcome_gap(Available));
    }
    let generation = before.accepted_generation + 1;
    let mut request = request(&fixture, generation, policy, false, true)?;
    // Nothing about the caller's plan changed. The new fetch must come from
    // refetch, not from a different plan identity after the provider recovered.
    request.plan.remove("conformance_refresh");
    accept(&session.route, &fixture, Available, &request).await?;
    flush_if_needed(case, &session.route, policy).await?;
    run_once(case, &mut session, Some(&opening)).await?;
    applied(&session.route, generation).await?;
    if is_absent(&baseline(&session.route).await?, &fixture) {
        return Err(format!(
            "{} is still absent after refetch",
            fixture.provider
        ));
    }
    definition(&first_after(case.subject, &session.name, 1).await?)?;
    check_call(case.subject, &tool).await?;
    Ok(Ending::Passed)
}

pub(crate) async fn restart<S: LlmRunnerSubject>(
    subject: &S,
    driver: &mut CrashDriver<'_, S>,
    work_dir: &Path,
    declared: &BTreeSet<Capability>,
    mint: &Mint,
) -> Check<Ending>
where
    S::Route: RunnerRoute,
{
    use KeptItemsCatalog::{Available, StoreDamaged};
    let root = work_dir.join(RESTART);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let handle = driver.spawn(&root).await.map_err(|e| e.to_string())?;
    let case = Case {
        subject,
        handle: &handle,
        declared,
        mint,
    };
    if !case.checked_describe().await?.declares(groups::KEPT_ITEMS) {
        return Err("subject declares kept_items but role.describe does not".into());
    }
    let tool = mint.call(&mint.next("restart-call"));
    let mut session = open(
        &case,
        RESTART,
        vec![
            text("after first refresh"),
            tool_turn(&tool),
            text("tool call done"),
        ],
    )
    .await?;
    let Some(fixture) = configure(&case, &session, Available).await? else {
        return Ok(outcome_gap(Available));
    };
    let (opening, before, first) = admit(&case, &mut session, &fixture).await?;
    if configure(&case, &session, StoreDamaged).await?.is_none() {
        return Ok(outcome_gap(StoreDamaged));
    }
    let generation = before.accepted_generation + 1;
    let first_refresh = request(&fixture, generation, rungs::IMMEDIATELY, false, false)?;
    accept(&session.route, &fixture, StoreDamaged, &first_refresh).await?;
    let second_run = run_once(&case, &mut session, Some(&opening)).await?;
    applied(&session.route, generation).await?;
    kept(&before, &baseline(&session.route).await?, &fixture)?;
    unchanged_input(&first, &first_after(subject, &session.name, 1).await?)?;

    let second_refresh = request(&fixture, generation + 1, rungs::IMMEDIATELY, false, false)?;
    accept(&session.route, &fixture, StoreDamaged, &second_refresh).await?;
    // Leave the second change pending so a restart has to recover its saved
    // answer while the catalog still cannot give a new one.
    let params = case.params(&session, "next run", &mint.next("restart-send"), None);
    let Session { name, route, .. } = session;
    drop(route);
    drop(handle);
    let handle = subject.restart(&root).await.map_err(|e| e.to_string())?;
    let route = subject
        .session_route(&handle, &name, &subject.owner_stamp())
        .await
        .map_err(|e| e.to_string())?;
    let sent: SendReply = decode(
        "session.send after restart",
        expect_ok(
            "session.send after restart",
            call(&route, ops::SESSION_SEND, params).await?,
        )?,
    )?;
    wait_run_end(subject, &route, declared, Some(&second_run), &sent).await?;
    applied(&route, generation + 1).await?;
    kept(&before, &baseline(&route).await?, &fixture)?;
    unchanged_input(&first, &first_after(subject, &name, 2).await?)?;
    check_call(subject, &tool).await?;
    Ok(Ending::Passed)
}

#[cfg(test)]
mod baseline_checks {
    use super::*;
    use cortexkit_role_llm_runner::baseline::{
        applied_by, AbsentItem, BaselineItem, EffectiveBaseline,
    };

    fn optional_absence() -> Vec<AbsentItem> {
        serde_json::from_value(json!([{
            "provider":"optional", "kind":"tool", "reason":"timeout"
        }]))
        .unwrap()
    }

    #[test]
    fn without_an_effective_baseline_the_prefix_says_what_is_present() {
        let fixture = KeptItemsFixture::new("optional", Map::new());
        let missing =
            Baseline::new(Vec::new(), "prefix", Vec::new()).with_absent_items(optional_absence());
        absent(&missing, &fixture).unwrap();
        assert!(item_digest(&missing, &fixture).is_err());

        let present = Baseline::new(
            vec![BaselineItem::new("optional", "old-digest")],
            "prefix",
            Vec::new(),
        );
        assert!(absent(&present, &fixture).is_err());
        assert_eq!(item_digest(&present, &fixture).unwrap(), Some("old-digest"));
    }

    #[test]
    fn an_append_changes_current_absences_but_not_the_prefix_digests() {
        let fixture = KeptItemsFixture::new("optional", Map::new());
        let append = EffectiveBaseline::new(1, applied_by::APPEND, "applied");
        let lost = Baseline::new(
            vec![BaselineItem::new("optional", "old-digest")],
            "prefix",
            Vec::new(),
        )
        .with_effective(append.clone().with_absent_items(optional_absence()));
        absent(&lost, &fixture).unwrap();
        assert!(item_digest(&lost, &fixture).is_err());

        let kept = lost.with_effective(append.clone());
        assert!(absent(&kept, &fixture).is_err());
        assert_eq!(item_digest(&kept, &fixture).unwrap(), Some("old-digest"));

        let recovered = Baseline::new(Vec::new(), "prefix", Vec::new())
            .with_absent_items(optional_absence())
            .with_effective(append);
        assert!(absent(&recovered, &fixture).is_err());
        assert_eq!(item_digest(&recovered, &fixture).unwrap(), None);
    }
}

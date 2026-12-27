//! First-plan admission for imported chats leaves their existing history alone.

use super::*;
use crate::drive::{self, head_model_selection};
use cortexkit_role_llm_runner::{delivery_order::PlanSender, head_selection::PlanModel};

pub(super) async fn run<S>(case: &Case<'_, S>, name: &str) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    if !case.subject.supports_adopt_import() {
        return Ok(Ending::Inapplicable(
            "the adapter cannot import an unplanned session (supports_adopt_import)".into(),
        ));
    }
    let describe = case.checked_describe().await?;
    for group in [groups::ADOPT_IMPORT, groups::ADOPT, groups::PLANS] {
        if !describe.declares(group) {
            return Err(format!("role.describe does not declare {group}"));
        }
    }
    if name == "adopt_import_admits_the_senders"
        && !(describe.declares(groups::HEAD_SENDER) && describe.declares(groups::DELIVERY_ORDER))
    {
        return Ok(Ending::Inapplicable(
            "named-sender admission requires both head_sender and delivery_order".into(),
        ));
    }
    let owner = case.subject.owner_stamp();
    if !owner
        .scope
        .as_ref()
        .is_some_and(|scope| scope.owner == owner.principal)
    {
        return Err("adopt_import requires an attested plain-scope owner route".into());
    }
    let session = case.mint.next(name);
    let (part, answer) = case.mint.text("import-first-answer");
    case.subject
        .install_script(
            &session,
            Script {
                turns: vec![ScriptedTurn::new(vec![part])],
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    let (bad_plan, refusal) = case
        .subject
        .import_session_for_adopt(case.handle.inner(), &session, &owner)
        .await
        .map_err(|e| format!("importing {session}: {e}"))?;
    let route = case
        .subject
        .session_route(case.handle.inner(), &session, &owner)
        .await
        .map_err(|e| e.to_string())?;
    let before = transcript(&route).await?;
    if before.1.len() < 2
        || before.0.last_ordinal != before.1.last().map(|message| message.ordinal)
        // A runner may keep the import itself as a run that has ended.
        || before
            .0
            .last_run_state
            .as_ref()
            .is_some_and(|run| run.state != run_states::COMPLETED)
    {
        return Err("the import fixture must have several committed messages and no run but the import itself".into());
    }
    let before_baseline = owner_baseline(&route).await?;
    let facts: BaselineReply = decode("imported session.baseline", before_baseline.clone())?;
    if facts
        .baseline
        .as_ref()
        .is_some_and(|baseline| baseline.composition_digest.is_some())
    {
        return Err("the imported session already has a plan".into());
    }
    let fixture = Import {
        name: session,
        route,
        before,
        before_baseline,
    };
    fixture.no_dispatch(case).await?;
    if name == "adopt_import_admits_the_senders" {
        return admits_sender(case, &fixture, &owner, &answer).await;
    }
    let plan = host_plan(case, &fixture.name, false)?;
    match name {
        "adopt_import_gives_the_plan" => {
            fixture.apply(case, &case.mint.next("adopt"), &plan).await?;
        }
        "adopt_import_refusal_writes_nothing" => {
            if bad_plan == plan {
                return Err("the fixture's rejected and valid plans are identical".into());
            }
            let what = "adopt_import with a plan that fails admission";
            let error = expect_error(
                what,
                adopt_raw(&fixture.route, &case.mint.next("adopt"), &bad_plan).await?,
            )?;
            expect_code(what, &error, &refusal)?;
            fixture.unwritten(case, what).await?;
            fixture.apply(case, &case.mint.next("adopt"), &plan).await?;
        }
        "adopt_import_repeat_and_drift" => repeat_and_drift(case, &fixture, &plan).await?,
        "adopt_import_non_owner_refused" => non_owner(case, &fixture, &owner, &plan).await?,
        other => return Err(format!("unknown adopt_import case {other}")),
    }
    Ok(Ending::Passed)
}

struct Import<R> {
    name: String,
    route: R,
    before: Transcript,
    before_baseline: Value,
}

async fn owner_baseline<R: RunnerRoute>(route: &R) -> Result<Value, String> {
    expect_ok("imported owner's session.baseline", baseline(route).await?)
}

impl<R: RunnerRoute> Import<R> {
    async fn no_dispatch<S: LlmRunnerSubject>(&self, case: &Case<'_, S>) -> Check {
        if !case
            .subject
            .model_requests(&self.name)
            .await
            .map_err(|e| format!("observing model requests for {}: {e}", self.name))?
            .is_empty()
        {
            return Err("the model received a request before the first admitted send".into());
        }
        Ok(())
    }

    async fn unwritten<S: LlmRunnerSubject>(&self, case: &Case<'_, S>, what: &str) -> Check {
        unchanged(&self.route, &self.before, what).await?;
        if owner_baseline(&self.route).await? != self.before_baseline {
            return Err(format!("{what} changed the imported owner's baseline"));
        }
        self.no_dispatch(case).await
    }

    async fn apply<S: LlmRunnerSubject>(
        &self,
        case: &Case<'_, S>,
        id: &str,
        plan: &Map<String, Value>,
    ) -> Result<AdoptReply, String> {
        let reply = adopt(&self.route, id, plan).await?;
        self.applied(case, &reply).await?;
        Ok(reply)
    }

    async fn applied<S: LlmRunnerSubject>(&self, case: &Case<'_, S>, reply: &AdoptReply) -> Check {
        last_ordinal_matches(reply, &self.before.0)?;
        let ready: BaselineReply = decode("session.baseline", owner_baseline(&self.route).await?)?;
        if ready.state != baseline_states::READY
            || !ready
                .baseline
                .is_some_and(|facts| facts.composition_digest.is_some())
        {
            return Err("adopting the import did not produce a ready baseline with a plan".into());
        }
        unchanged(&self.route, &self.before, "adopting the imported session").await?;
        self.no_dispatch(case).await
    }

    fn alternate<S: LlmRunnerSubject>(
        &self,
        case: &Case<'_, S>,
        plan: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let other = host_plan(case, &self.name, true)?;
        if &other == plan {
            return Err("the alternate plan equals the import plan".into());
        }
        Ok(other)
    }
}

async fn repeat_and_drift<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    import: &Import<S::Route>,
    plan: &Map<String, Value>,
) -> Check
where
    S::Route: RunnerRoute,
{
    let other = import.alternate(case, plan)?;
    let id = case.mint.next("adopt");
    let first = expect_ok("first adopt", adopt_raw(&import.route, &id, plan).await?)?;
    let first_reply = checked_adopt_reply(first.clone())?;
    import.applied(case, &first_reply).await?;
    let replay = expect_ok("exact repeat", adopt_raw(&import.route, &id, plan).await?)?;
    if first != replay {
        return Err("the exact repeat did not replay the original adopt reply".into());
    }
    let again = import.apply(case, &case.mint.next("adopt"), plan).await?;
    same_reply("the same plan under a new id", &first_reply, &again)?;

    let what = "a different plan under a new id";
    let error = expect_error(
        what,
        adopt_raw(&import.route, &case.mint.next("adopt"), &other).await?,
    )?;
    expect_code(what, &error, errors::PLAN_DRIFT)?;
    let detail: PlanDriftDetail = decode("plan_drift", error.detail.unwrap_or(Value::Null))?;
    if detail.frozen.as_deref() != Some(&first_reply.applied_plan_digest)
        || detail.sent == first_reply.applied_plan_digest
    {
        return Err(format!("plan_drift named the wrong identities: {detail:?}"));
    }
    let what = "a different plan under the original id";
    let error = expect_error(what, adopt_raw(&import.route, &id, &other).await?)?;
    expect_field(what, &error, errors::SEND_ID_REUSE, PLAN_FIELD)?;
    let replay = expect_ok(
        "exact repeat after refusals",
        adopt_raw(&import.route, &id, plan).await?,
    )?;
    if first != replay {
        return Err("an adopt refusal changed the stored reply".into());
    }
    import.applied(case, &first_reply).await
}

async fn non_owner<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    import: &Import<S::Route>,
    owner: &RouteStamp,
    plan: &Map<String, Value>,
) -> Check
where
    S::Route: RunnerRoute,
{
    if case.subject.stranger_stamp().principal == owner.principal {
        return Err("the stranger must have a different principal from the owner".into());
    }
    let route = stranger(case, &import.name).await?;
    let id = case.mint.next("adopt");
    let what = "a non-owner adopting the import";
    // Without a retention policy: only the owner may send one, so a runner
    // could refuse the policy instead of the adoption.
    let refused = drive::request(&route, ops::SESSION_ADOPT, request(&id, plan)).await?;
    let error = expect_error(what, refused)?;
    expect_code(what, &error, errors::SCOPE_OWNER_MISMATCH)?;
    import.unwritten(case, what).await?;
    // Using a different plan under the refused id detects a stray reservation.
    let other = import.alternate(case, plan)?;
    import.apply(case, &id, &other).await.map(|_| ())
}

async fn admits_sender<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    import: &Import<S::Route>,
    owner: &RouteStamp,
    answer: &str,
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let sender = case
        .subject
        .plan_sender()
        .ok_or("adapter supplies no plan sender")?;
    if sender.stamp.principal == owner.principal {
        return Err("the planned sender must be different from the importing owner".into());
    }
    let members = json!({"senders": [PlanSender::new(sender.module).with_idle_start()]});
    let plan = case
        .subject
        .send_fields_with_plan(&import.name, true, members.as_object().unwrap())
        .and_then(|fields| fields.get("plan").and_then(Value::as_object).cloned())
        .ok_or("adapter cannot build the imported session's sender plan")?;
    let model: PlanModel = decode(
        "sender fixture plan.model",
        plan.get("model")
            .cloned()
            .ok_or("sender plan has no model")?,
    )?;
    let expected = (
        model.provider.as_str(),
        model.model.as_str(),
        model.variant.as_deref(),
    );
    let route = case
        .subject
        .session_route(case.handle.inner(), &import.name, &sender.stamp)
        .await
        .map_err(|e| e.to_string())?;
    let prompt = case.mint.next("import-sender-prompt");
    let mut params = send_params(
        case.subject,
        &import.name,
        false,
        &prompt,
        &case.mint.next("send"),
        Some(groups::QUEUE),
    );
    // The sender uses the adopted plan; it never submits a plan of its own.
    params.as_object_mut().unwrap().remove("plan");
    let what = "named sender before adoption";
    // The sender never sends a retention policy: that is the owner's.
    let refused = drive::request(&route, ops::SESSION_SEND, params.clone()).await?;
    let error = expect_error(what, refused)?;
    expect_code(what, &error, errors::SCOPE_OWNER_MISMATCH)?;
    import.unwritten(case, what).await?;
    import.apply(case, &case.mint.next("adopt"), &plan).await?;

    let what = "named sender after adoption";
    let reply: SendReply = decode(
        what,
        expect_ok(
            what,
            drive::request(&route, ops::SESSION_SEND, params).await?,
        )?,
    )?;
    wait_run_end(case.subject, &import.route, case.declared, None, &reply).await?;
    let (_, messages) = read_all(&import.route).await?;
    if !messages.starts_with(&import.before.1)
        || holding(&messages, &prompt) != 1
        || holding(&messages, answer) != 1
    {
        return Err("the first run did not append the sender's prompt and answer once".into());
    }
    let requests = case
        .subject
        .model_requests(&import.name)
        .await
        .map_err(|e| e.to_string())?;
    match requests.first() {
        None => Err("the sender's first run made no observed model request".into()),
        Some(request) => match request.model.as_ref() {
            None => Ok(Ending::PassedWithInapplicableRule(
                "the named sender started the first run; the adapter did not capture its model"
                    .into(),
            )),
            Some(actual) if head_model_selection(actual) == expected => Ok(Ending::Passed),
            Some(actual) => Err(format!(
                "the first run used {actual:?}, expected plan model {expected:?}"
            )),
        },
    }
}

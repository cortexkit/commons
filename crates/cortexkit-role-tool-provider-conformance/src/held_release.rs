//! Live-route checks for releasing a held call (`held-release/v1`, CONTRACT
//! §4.6.1). The cases run only when the adapter supplies a held-release
//! fixture; without one they are not applicable, never passed.

use crate::{single_terminal, CallSpec, ObservedFrame, ToolRoute};
use cortexkit_role_tool_provider::{
    call_yield::YieldAnswer,
    late_results::{kinds, LateEntry, LateResultsReply},
    withdraw::{CompletedResult, WithdrawAnswer},
    CALL_YIELD_DEADLINE_MS,
};
use serde_json::{json, Value};
use std::{
    future::Future,
    time::{Duration, Instant},
};

pub(crate) const ACCEPTED: &str = "held_release_accepted_single_result";
pub(crate) const REPEAT: &str = "held_release_repeat_unknown_call";
pub(crate) const SETTLED_FIRST: &str = "held_release_settled_first_unknown_call";
pub(crate) const RUNNER_RESTART: &str = "held_release_runner_restart_unknown_call";
pub(crate) const OTHER_SCOPE: &str = "held_release_other_scope_unknown_call";
pub(crate) const UNDECLARED: &str = "held_release_undeclared_route_unknown_call";
pub(crate) const WITHDRAW: &str = "held_release_withdraw_completed";

/// The routes one case uses. Every route is opened by the adapter under the
/// call's own carrier; only the scope and the bind declarations differ.
pub(crate) struct Routes<'a, R> {
    /// Carries the held call. Declares `tool-result/v1`, `held-reply/v1` and
    /// `call-yield/v1`, so the provider may answer with a held reply.
    pub hold: &'a R,
    /// A fresh route under the call's scope declaring all four capabilities a
    /// release needs, as a runner opens it to send the release.
    pub release: &'a R,
    /// The same four declarations, under the scope owner's other scope.
    pub other_scope: &'a R,
    /// The call's scope, declaring everything except `held-release/v1`.
    pub undeclared: &'a R,
}

fn response(exchange: crate::Exchange) -> Result<Value, String> {
    match single_terminal(&exchange).map_err(|e| e.to_string())? {
        ObservedFrame::Response(value) => Ok(value.clone()),
        other => Err(format!("expected a response value, got {other:?}")),
    }
}

async fn ask<R: ToolRoute>(route: &R, body: Value) -> Result<Value, String> {
    response(route.request(body).await.map_err(|e| e.message)?)
}

async fn yield_answer<R: ToolRoute>(
    route: &R,
    key: &str,
    reason: &str,
) -> Result<YieldAnswer, String> {
    let body = json!({"name":"tool.yield","arguments":{"call_key":key,"reason":reason}});
    let value = ask(route, body).await?;
    serde_json::from_value(value.clone())
        .map_err(|e| format!("yield answer {value} does not decode: {e}"))
}

/// Every terminal late entry for `key` in the carrier's whole feed. Held
/// updates are not answers and are left out.
async fn terminal_entries<R: ToolRoute>(route: &R, key: &str) -> Result<Vec<LateEntry>, String> {
    let mut since = Value::Null;
    let mut entries = Vec::new();
    loop {
        let value = ask(
            route,
            json!({"name":"late_results","arguments":{"since":since}}),
        )
        .await?;
        let mut page: LateResultsReply = serde_json::from_value(value.clone())
            .map_err(|e| format!("late_results reply {value} does not decode: {e}"))?;
        entries.append(&mut page.entries);
        let next = serde_json::to_value(&page.cursor).expect("cursor serializes");
        if !page.more || next == since {
            break;
        }
        since = next;
    }
    Ok(entries
        .into_iter()
        .filter(|entry| {
            entry.call_key == key
                && [kinds::RESULT, kinds::NOT_STARTED, kinds::EXPIRED]
                    .contains(&entry.kind.as_str())
        })
        .collect())
}

/// Wait until the call's terminal entry is recorded, at most the five
/// seconds an accepted release allows.
async fn released_entry<R: ToolRoute>(route: &R, key: &str) -> Result<LateEntry, String> {
    let deadline = Instant::now() + Duration::from_millis(CALL_YIELD_DEADLINE_MS);
    loop {
        let mut entries = terminal_entries(route, key).await?;
        match entries.len() {
            0 if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            0 => return Err("accepted release recorded no terminal late entry within 5 s".into()),
            1 => return Ok(entries.remove(0)),
            count => {
                return Err(format!(
                    "accepted release left {count} terminal late entries"
                ))
            }
        }
    }
}

fn check_release_entry(entry: &LateEntry) -> Result<(), String> {
    if entry.kind != kinds::RESULT {
        return Err(format!("release entry has kind {}, not result", entry.kind));
    }
    let result = entry
        .result
        .as_ref()
        .ok_or("release entry carries no result")?;
    if result.get("held").is_some() {
        return Err("release result carries a held member".into());
    }
    Ok(())
}

async fn expect_unknown<R: ToolRoute>(
    route: &R,
    lookup: &R,
    key: &str,
    reason: &str,
    what: &str,
) -> Result<(), String> {
    let answer = yield_answer(route, key, reason).await?;
    if answer != YieldAnswer::UnknownCall {
        return Err(format!("{what} answered {answer:?}, not unknown_call"));
    }
    let entries = terminal_entries(lookup, key).await?;
    if !entries.is_empty() {
        return Err(format!(
            "{what} changed the hold: {} terminal entries",
            entries.len()
        ));
    }
    Ok(())
}

/// Run one held-release case. `settle` lets the call's real work finish and
/// resolves once its terminal entry is recorded; only the settled-first case
/// awaits it.
pub(crate) async fn check<R, F>(
    name: &str,
    routes: Routes<'_, R>,
    key: &str,
    spec: CallSpec,
    settle: F,
) -> Result<(), String>
where
    R: ToolRoute,
    F: Future<Output = Result<(), crate::harness::HarnessError>>,
{
    let first = ask(
        routes.hold,
        json!({"name":spec.0,"arguments":spec.1,"call_key":key}),
    )
    .await?;
    let held = first
        .get("held")
        .ok_or("the fixture's first reply is not a held reply")?;
    if held.get("yielded") == Some(&Value::Bool(true)) {
        return Err("the fixture's first reply answers a yield".into());
    }
    match name {
        SETTLED_FIRST => {
            settle.await.map_err(|e| e.to_string())?;
            let before = terminal_entries(routes.release, key).await?;
            let [settled] = before.as_slice() else {
                return Err(format!(
                    "settling the call left {} terminal entries",
                    before.len()
                ));
            };
            let answer = yield_answer(routes.release, key, "person_message").await?;
            if answer != YieldAnswer::UnknownCall {
                return Err(format!(
                    "a yield after the call settled answered {answer:?}, not unknown_call"
                ));
            }
            let after = terminal_entries(routes.release, key).await?;
            if after.as_slice() != [settled.clone()] {
                return Err("the settled entry is no longer the call's one terminal entry".into());
            }
            Ok(())
        }
        RUNNER_RESTART => {
            expect_unknown(
                routes.release,
                routes.release,
                key,
                "runner_restart",
                "a runner_restart yield for a held call",
            )
            .await
        }
        OTHER_SCOPE => {
            expect_unknown(
                routes.other_scope,
                routes.release,
                key,
                "person_message",
                "a yield on a route under another scope",
            )
            .await
        }
        UNDECLARED => {
            expect_unknown(
                routes.undeclared,
                routes.release,
                key,
                "person_message",
                "a yield on a route without held-release/v1",
            )
            .await
        }
        ACCEPTED | REPEAT | WITHDRAW => {
            let answer = yield_answer(routes.release, key, "person_message").await?;
            if answer != YieldAnswer::Accepted {
                return Err(format!("the held-release fixture answered {answer:?}"));
            }
            let entry = released_entry(routes.release, key).await?;
            check_release_entry(&entry)?;
            if name == REPEAT {
                let again = yield_answer(routes.release, key, "person_message").await?;
                if again != YieldAnswer::UnknownCall {
                    return Err(format!("a second release answered {again:?}"));
                }
                let entries = terminal_entries(routes.release, key).await?;
                if entries.len() != 1 {
                    return Err(format!(
                        "a second release left {} terminal entries",
                        entries.len()
                    ));
                }
            }
            if name == WITHDRAW {
                let body = ask(
                    routes.hold,
                    json!({"name":"tool.withdraw","arguments":{"call_key":key}}),
                )
                .await?;
                let answer = WithdrawAnswer::decode(&body).map_err(|e| e.to_string())?;
                let expected = WithdrawAnswer::Completed {
                    result: CompletedResult::Retained(entry.result.clone().unwrap_or_default()),
                };
                if answer != expected {
                    return Err(format!(
                        "withdrawing a released call answered {body}, not completed with the release result"
                    ));
                }
            }
            Ok(())
        }
        other => Err(format!("unknown held-release case {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Exchange, RouteFailure};
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};

    const CASES: [&str; 7] = [
        ACCEPTED,
        REPEAT,
        SETTLED_FIRST,
        RUNNER_RESTART,
        OTHER_SCOPE,
        UNDECLARED,
        WITHDRAW,
    ];

    /// One deliberate contract violation per case.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Fault {
        None,
        /// The release result keeps the `held` marker.
        HeldMember,
        /// A released call is released again.
        Repeat,
        /// A call whose real result is recorded is still released.
        SettledFirst,
        /// A `runner_restart` yield releases a held call.
        RunnerRestart,
        /// The lookup ignores the route's scope.
        OtherScope,
        /// The lookup ignores the route's `held-release/v1` declaration.
        Undeclared,
        /// Withdrawing a released call stops it instead of answering completed.
        WithdrawStops,
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Hold,
        Release,
        OtherScope,
        Undeclared,
    }

    #[derive(Default)]
    struct State {
        released: bool,
        settled: bool,
        entries: Vec<Value>,
    }

    struct Provider {
        fault: Fault,
        state: Mutex<State>,
    }

    impl Provider {
        fn record(&self, state: &mut State, text: &str) {
            let mut result = json!({"content":[{"type":"text","text":text}]});
            if self.fault == Fault::HeldMember {
                result["held"] = json!({"reason":"running"});
            }
            let seq = state.entries.len();
            state.entries.push(json!({
                "kind":"result","owner":"reserved:owner","ref":"scope","scope_epoch":1,
                "custodian":"reserved:carrier","call_key":"call-1",
                "event_id":format!("event-{seq}"),"settled_at":1,"result":result
            }));
        }

        fn settle(&self) {
            let mut state = self.state.lock().unwrap();
            state.settled = true;
            self.record(&mut state, "finished");
        }
    }

    struct Route {
        provider: Arc<Provider>,
        kind: Kind,
    }

    fn reply(value: Value) -> Result<Exchange, RouteFailure> {
        Ok(Exchange {
            frames: vec![ObservedFrame::Response(value)],
        })
    }

    #[async_trait]
    impl ToolRoute for Route {
        async fn request(&self, body: Value) -> Result<Exchange, RouteFailure> {
            let p = &self.provider;
            let mut state = p.state.lock().unwrap();
            match body["name"].as_str().unwrap() {
                "tool.yield" => {
                    let reason = body["arguments"]["reason"].as_str().unwrap();
                    let unknown = (self.kind == Kind::OtherScope && p.fault != Fault::OtherScope)
                        || (self.kind == Kind::Undeclared && p.fault != Fault::Undeclared)
                        || (state.released && p.fault != Fault::Repeat)
                        || (state.settled && p.fault != Fault::SettledFirst)
                        || (reason == "runner_restart" && p.fault != Fault::RunnerRestart);
                    if unknown {
                        return reply(json!({"answer":"unknown_call"}));
                    }
                    state.released = true;
                    p.record(&mut state, "still running in the background as task 7");
                    reply(json!({"answer":"accepted"}))
                }
                "late_results" => reply(json!({
                    "entries": state.entries,
                    "cursor": {"provider_incarnation":"one","seq":state.entries.len()},
                    "more": false
                })),
                "tool.withdraw" => {
                    if p.fault == Fault::WithdrawStops {
                        return reply(json!({"answer":"withdrawn"}));
                    }
                    let result = state.entries[0]["result"].clone();
                    reply(json!({"answer":"completed","result":result,"result_retained":true}))
                }
                _ => reply(json!({
                    "content":[{"type":"text","text":"Work continues; its result arrives later."}],
                    "held":{"reason":"running"}
                })),
            }
        }
        async fn request_then_cancel(&self, body: Value) -> Result<Exchange, RouteFailure> {
            self.request(body).await
        }
    }

    async fn run(name: &str, fault: Fault) -> Result<(), String> {
        let provider = Arc::new(Provider {
            fault,
            state: Mutex::new(State::default()),
        });
        let route = |kind| Route {
            provider: provider.clone(),
            kind,
        };
        let (hold, release, other_scope, undeclared) = (
            route(Kind::Hold),
            route(Kind::Release),
            route(Kind::OtherScope),
            route(Kind::Undeclared),
        );
        let settler = provider.clone();
        check(
            name,
            Routes {
                hold: &hold,
                release: &release,
                other_scope: &other_scope,
                undeclared: &undeclared,
            },
            "call-1",
            ("work".into(), json!({})),
            async move {
                settler.settle();
                Ok(())
            },
        )
        .await
        .map_err(|error| format!("{name}: {error}"))
    }

    #[test]
    fn held_release_cases_are_listed() {
        for name in CASES {
            assert!(
                crate::CASES.iter().any(|spec| spec.name == name),
                "missing {name}"
            );
        }
    }

    #[tokio::test]
    async fn held_release_faithful_provider_passes_every_case() {
        for name in CASES {
            run(name, Fault::None).await.unwrap();
        }
    }

    #[tokio::test]
    async fn held_release_faulty_providers_fail_each_named_case() {
        for (name, fault, why) in [
            (
                ACCEPTED,
                Fault::HeldMember,
                "release result carries a held member",
            ),
            (REPEAT, Fault::Repeat, "a second release answered Accepted"),
            (
                SETTLED_FIRST,
                Fault::SettledFirst,
                "a yield after the call settled answered Accepted",
            ),
            (
                RUNNER_RESTART,
                Fault::RunnerRestart,
                "a runner_restart yield for a held call answered Accepted",
            ),
            (
                OTHER_SCOPE,
                Fault::OtherScope,
                "a yield on a route under another scope answered Accepted",
            ),
            (
                UNDECLARED,
                Fault::Undeclared,
                "a yield on a route without held-release/v1 answered Accepted",
            ),
            (
                WITHDRAW,
                Fault::WithdrawStops,
                "withdrawing a released call answered",
            ),
        ] {
            let error = run(name, fault).await.unwrap_err();
            assert!(error.starts_with(name), "{error}");
            assert!(error.contains(why), "{error}");
        }
    }
}

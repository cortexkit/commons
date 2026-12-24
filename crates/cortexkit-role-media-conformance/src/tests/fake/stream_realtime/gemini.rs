use super::*;
use cortexkit_role_media::realtime::{
    CallReportBody, CallReportRequest, CallReports, ToolCallRequest, WatchTool, ASK_TIMEOUT_RESULT,
    HAND_OFF_EMPTY_RESULT,
};
use tokio::sync::oneshot;

#[derive(Default)]
pub(super) struct GeminiCall {
    reports: ReportState,
    tools: BTreeMap<String, PendingTool>,
}

#[derive(Clone, Default)]
struct ReportState {
    applied: CallReports,
    turns: u64,
    totals: Option<u64>,
}

impl ReportState {
    fn apply(&mut self, body: CallReportBody, double_repeat: bool) -> SubjectResult<()> {
        let repeated = double_repeat.then(|| body.clone());
        let delta = self
            .applied
            .apply(body)
            .map_err(|e| refuse(&e.code, e.field.as_deref()))?;
        if let Some(delta) = delta.or(repeated) {
            for event in delta.usage {
                let Some(tokens) = event["input_tokens"].as_u64() else {
                    continue;
                };
                match event["type"].as_str() {
                    Some("kit_turn") => self.turns += tokens,
                    Some("kit_totals") => self.totals = Some(tokens),
                    _ => (),
                }
            }
        }
        Ok(())
    }
}

struct PendingTool {
    request: ToolCallRequest,
    deadline: u64,
    answer: Option<Value>,
    waiters: Vec<oneshot::Sender<Value>>,
}

impl GeminiCall {
    pub(super) fn measurements(&self) -> Value {
        let quantity = self
            .reports
            .totals
            .unwrap_or(self.reports.turns)
            .to_string();
        json!([{"role":"input","unit":"token","quantity":quantity,"measure":"billed","source":"vendor_reply"}])
    }

    pub(super) fn incomplete(&self) -> bool {
        self.reports.totals.is_none()
    }

    pub(super) fn deadlines(&self) -> impl Iterator<Item = u64> + '_ {
        self.tools
            .values()
            .filter(|tool| tool.answer.is_none())
            .map(|tool| tool.deadline)
    }

    pub(super) fn finish_tools(&mut self, now: u64, ended: bool) {
        for tool in self.tools.values_mut() {
            if tool.answer.is_none() && (ended || tool.deadline <= now) {
                let answer = if ended {
                    ended_tool()
                } else {
                    json!({"result":ASK_TIMEOUT_RESULT,"is_error":true})
                };
                for waiter in tool.waiters.drain(..) {
                    let _ = waiter.send(answer.clone());
                }
                tool.answer = Some(answer);
            }
        }
    }
}

fn ended_tool() -> Value {
    json!({"result":"Call has ended.","is_error":true})
}

impl Fake {
    pub(in crate::tests::fake) async fn gemini_tool_call(
        &self,
        p: &str,
        params: Value,
    ) -> SubjectResult<Value> {
        let receiver = {
            let mut state = self.state.lock().unwrap();
            state.start_gemini_tool(p, params)?
        };
        receiver
            .await
            .map_err(|_| SubjectError::new("Gemini fixture did not answer tool call"))
    }
}

impl State {
    fn start_gemini_tool(
        &mut self,
        p: &str,
        params: Value,
    ) -> SubjectResult<oneshot::Receiver<Value>> {
        let key = (p.into(), params["call_id"].as_str().unwrap_or("").into());
        let now = self.now();
        let duplicate_event = self.fault("gemini_live_tool_idempotency");
        let reset_deadline = self.fault("gemini_live_tool_deadline");
        let late_event = self.fault("gemini_live_ended_unchanged");
        let prefix_unknown = self.fault("gemini_live_tool_name_prefix");
        let prefix_differs = self.fault("tool_prefix_is_another_repeat");
        let prefix_watched = self.fault("tool_prefix_in_watch");
        let call = self
            .extra
            .calls
            .get_mut(&key)
            .filter(|call| call.token.interaction.is_some())
            .ok_or_else(|| refuse("unknown_call", None))?;
        let request: ToolCallRequest =
            serde_json::from_value(params).map_err(|_| refuse("invalid_params", Some("params")))?;
        request
            .validate()
            .map_err(|e| refuse(&e.code, e.field.as_deref()))?;
        let watch = self.extra.watches.get_mut(&key);
        let (sender, receiver) = oneshot::channel();
        let tool = if prefix_unknown {
            request.name.clone()
        } else {
            request.tool()
        };
        let watched = if prefix_watched {
            request.name.clone()
        } else {
            tool.clone()
        };
        let event = || json!({"type":"tool_call","tool":watched,"call_id":key.1,"at_ms":now});
        if call.ended {
            if let Some(events) = watch.filter(|_| late_event) {
                events.push(event());
            }
            let _ = sender.send(ended_tool());
            return Ok(receiver);
        }
        let deadline = now + 15_000u64.saturating_sub(request.elapsed_ms);
        if let Some(tool) = call.gemini.tools.get_mut(&request.tool_call_id) {
            if tool.request.tool() != request.tool()
                || tool.request.arguments != request.arguments
                || (prefix_differs && tool.request.name != request.name)
            {
                return Err(refuse("invalid_params", Some("tool_call_id")));
            }
            if let Some(events) = watch.filter(|_| duplicate_event) {
                events.push(event());
            }
            if let Some(answer) = &tool.answer {
                let _ = sender.send(answer.clone());
            } else {
                if reset_deadline {
                    tool.deadline = deadline;
                }
                tool.waiters.push(sender);
            }
        } else {
            if let Some(events) = watch {
                events.push(event());
            }
            let answer = match tool {
                WatchTool::Ask => None,
                WatchTool::HandOff => {
                    Some(json!({"result":HAND_OFF_EMPTY_RESULT,"is_error":false}))
                }
                _ => Some(json!({"result":"Unknown tool.","is_error":true})),
            };
            let waiters = if let Some(answer) = &answer {
                let _ = sender.send(answer.clone());
                Vec::new()
            } else {
                vec![sender]
            };
            call.gemini.tools.insert(
                request.tool_call_id.clone(),
                PendingTool {
                    request,
                    deadline,
                    answer,
                    waiters,
                },
            );
            call.gemini.finish_tools(now, false);
        }
        Ok(receiver)
    }

    pub(super) fn gemini_report(&mut self, p: &str, params: Value) -> SubjectResult<Value> {
        let key = (p.into(), params["call_id"].as_str().unwrap_or("").into());
        let double_repeat = self.fault("gemini_live_report_once");
        let accept_live = self.fault("openai_live_relay_unknown_call");
        let call = self
            .extra
            .calls
            .get_mut(&key)
            .filter(|call| call.token.interaction.is_some() || (accept_live && call.live.is_some()))
            .ok_or_else(|| refuse("unknown_call", None))?;
        let request: CallReportRequest =
            serde_json::from_value(params).map_err(|_| refuse("invalid_params", Some("params")))?;
        let seq = request.seq;
        if !call.ended {
            call.gemini
                .reports
                .apply(request.into_body(), double_repeat)?;
        }
        Ok(json!({"acked_seq":seq}))
    }

    pub(super) fn gemini_final(
        &mut self,
        key: &(String, String),
        request: CallEndedRequest,
    ) -> SubjectResult<()> {
        if self.fault("gemini_live_final_reports") {
            return Ok(());
        }
        let accept_other = self.fault("call_ended_refuses_other_protocol_members");
        let Some(call) = self.extra.calls.get_mut(key).filter(|c| !c.ended) else {
            return Ok(());
        };
        if call.token.interaction.is_none() && !accept_other {
            return Err(refuse("invalid_params", Some("final")));
        }
        request
            .validate()
            .map_err(|e| refuse(&e.code, e.field.as_deref()))?;
        if let Some(final_report) = request.final_report {
            let mut candidate = call.gemini.reports.clone();
            for body in final_report.reports {
                candidate.apply(body, false)?;
            }
            call.gemini.reports = candidate;
        }
        Ok(())
    }

    pub(in crate::tests::fake) fn gemini_reply(
        &mut self,
        p: &str,
        id: &str,
        text: &str,
    ) -> SubjectResult<()> {
        let key = (p.into(), id.into());
        let should_send = self.extra.calls.get(&key).is_some_and(|call| {
            !call.ended
                && (call.token.interaction.is_some()
                    || (call.live.is_some() && self.fault("openai_live_no_say")))
        });
        if should_send {
            let now = self.now();
            if let Some(events) = self.extra.watches.get_mut(&key) {
                events.push(json!({"type":"say","call_id":id,"at_ms":now,"say_id":"fixture-say-1","text":text}));
            }
        }
        Ok(())
    }
}

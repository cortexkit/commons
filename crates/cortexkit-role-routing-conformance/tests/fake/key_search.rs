use super::*;
use cortexkit_role_routing_conformance::{
    wire::errors::{NoOtherKeyDetail, SpendLimitReached},
    KeySearchBudget, KeySearchBudgetTrace, KeySearchReply,
};

type Identity = (String, String);

#[derive(Default)]
pub(super) struct Budget {
    pub fixture: Option<KeySearchBudget>,
    questions: Vec<Value>,
    cards: usize,
    pub pending: HashMap<Identity, usize>,
    grants: HashMap<Identity, (Value, Value)>,
    ended: BTreeSet<Identity>,
    /// Admissions whose every key was refused by its own limit.
    exhausted: BTreeSet<Identity>,
    pins: HashMap<String, (usize, u64)>,
    /// A grant for another key: its conversation, its key, and the pin's
    /// generation when it was given.
    provisional: HashMap<Identity, (String, usize, Option<u64>)>,
}

impl Budget {
    pub(super) fn trace(&self) -> KeySearchBudgetTrace {
        KeySearchBudgetTrace::new(self.questions.clone(), self.cards)
    }

    fn ask(
        &mut self,
        id: &str,
        credential: &str,
        strict: bool,
        no_card: bool,
    ) -> Option<KeySearchReply> {
        let mut question = json!({"request_id":id,"credential_id":credential});
        if strict {
            question["strict_placement"] = json!(true);
        }
        if no_card {
            question["card"] = json!("never");
        }
        self.questions.push(question);
        let result = self
            .fixture
            .as_ref()
            .unwrap()
            .replies
            .iter()
            .find_map(|(key, reply)| (key == credential).then(|| reply.clone()));
        if !no_card
            && result
                .as_ref()
                .is_some_and(|reply| *reply != KeySearchReply::NoAnswer)
        {
            self.cards += 1;
        }
        result
    }
}

fn limited(key: &str, reply: &KeySearchReply, exhausted: bool) -> Refusal {
    let (scope, id) = match reply {
        KeySearchReply::ProjectLimit => ("project", "key-search-project"),
        KeySearchReply::OtherKeyLimit(other) => ("sign_in", other.as_str()),
        _ => ("sign_in", key),
    };
    let mut detail: SpendLimitReached = serde_json::from_value(json!({"limit": {
        "scope":scope, "id":id, "period":"day", "limit_nanos":100, "spent_nanos":100, "resets_at_ms":1900000300000_u64,
    }})).unwrap();
    if exhausted {
        detail = detail.with_keys_exhausted();
    }
    Refusal::with(
        RefusalCode::SpendLimitReached,
        "a spending limit refused the question",
        &detail,
    )
}

impl FakeRoute {
    pub(super) fn search_key(&self, state: &mut State, params: &Value) -> Result<Value, Refusal> {
        let catalog = Self::catalog(state);
        let budget = state.key_search.as_mut().unwrap();
        let req =
            cortexkit_role_routing_conformance::wire::account::parse_account_for_request_serving(
                params,
                &["account_for_card", "account_for_other_key"],
            )?;
        let id = (self.principal().into(), req.admission_id.clone());
        let fault = |name| req.admission_id.starts_with(name) && self.fault(name);
        if let Some((first, grant)) = budget.grants.get(&id) {
            if first != params {
                return Err(Refusal::new(
                    RefusalCode::AdmissionConflict,
                    "admission changed",
                ));
            }
            if !fault("key_search_repeat_after_prior_end") || req.other_key.is_none() {
                return Ok(grant.clone());
            }
        }
        let mut available: Vec<_> = catalog
            .accounts
            .iter()
            .enumerate()
            .filter(|(_, a)| a.provider == req.provider)
            .map(|(i, _)| i)
            .collect();
        if let Some(candidates) = &req.candidates {
            available.retain(|i| {
                let key = &catalog.accounts[*i].credential_id;
                candidates.accounts.iter().any(|c| c.credential_id == *key)
            });
        }
        let pin = budget.pins.get(&req.conversation_key).copied();
        let mut force = req
            .requested_account
            .as_ref()
            .and_then(|r| r.credential_id.as_ref())
            .and_then(|key| {
                available
                    .iter()
                    .copied()
                    .find(|i| catalog.accounts[*i].credential_id == *key)
            });
        if req.mode() != AccountMode::Admit {
            let expected = req.expected_pin.as_ref().unwrap();
            if pin.is_none_or(|(_, generation)| generation != expected.generation) {
                return Err(Refusal::new(
                    RefusalCode::PinGenerationConflict,
                    "pin changed",
                ));
            }
            if req.mode() == AccountMode::Renew {
                force = pin.map(|(i, _)| i);
            } else {
                available.retain(|i| pin.is_none_or(|(pinned, _)| *i != pinned));
            }
        } else if let Some((pinned, _)) = pin {
            // The conversation's own key comes first.
            available.sort_by_key(|i| *i != pinned);
        }
        let provisional = if let Some(other) = &req.other_key {
            let parent = (id.0.clone(), other.admission_id.clone());
            let Some((first, _)) = budget.grants.get(&parent) else {
                let detail = NoOtherKeyDetail::new();
                return Err(Refusal::no_other_key(&if fault(
                    "key_search_unknown_or_foreign_admission",
                ) {
                    detail.with_keys_exhausted()
                } else {
                    detail
                }));
            };
            if budget.ended.contains(&parent) || first["conversation_key"] != req.conversation_key {
                return Err(Refusal::invalid_request(
                    "other_key.admission_id",
                    "not the present admission",
                ));
            }
            available.retain(|i| {
                !other
                    .limited_keys
                    .contains(&catalog.accounts[*i].credential_id)
            });
            if available.is_empty() {
                let detail = NoOtherKeyDetail::new();
                return Err(Refusal::no_other_key(&if fault("key_search_full_list") {
                    detail
                } else {
                    detail.with_keys_exhausted()
                }));
            }
            true
        } else {
            false
        };
        if let Some(index) =
            force.filter(|_| !(fault("key_search_pinned") && req.requested_account.is_some()))
        {
            available.retain(|i| *i == index);
        }
        let strict_owner = budget.fixture.as_ref().unwrap().strict_placement;
        let strict = strict_owner || fault("key_search_older_owner");
        let no_card = req.card.is_some() || provisional;
        let search = strict && available.len() > 1;
        let first = *available
            .first()
            .ok_or_else(|| Refusal::account_pool_exhausted(None))?;
        let offset = budget.pending.remove(&id).unwrap_or_default();
        let mut granted = None;
        let mut refused = None;
        if search && !no_card && budget.exhausted.contains(&id) {
            let key = &catalog.accounts[first].credential_id;
            let Some(reply) = budget.ask(&id.1, key, strict, false) else {
                budget.exhausted.remove(&id);
                return self.search_key(state, params);
            };
            granted = available[1..].iter().copied().find(|&index| {
                let key = &catalog.accounts[index].credential_id;
                reply == KeySearchReply::OwnLimit
                    && !fault("key_search_raised_second")
                    && budget.ask(&id.1, key, strict, true).is_none()
            });
            if granted.is_none() {
                return Err(limited(key, &reply, reply == KeySearchReply::OwnLimit));
            }
        }
        for (position, &index) in available.iter().enumerate().skip(offset) {
            if granted.is_some() {
                break;
            }
            let key = &catalog.accounts[index].credential_id;
            let never = (search || no_card) && !(provisional && fault("key_search_provisional"));
            match budget.ask(&id.1, key, strict, never) {
                None => {
                    granted = Some(index);
                    break;
                }
                Some(KeySearchReply::NoAnswer) => {
                    budget.pending.insert(id, position);
                    return Err(Self::spend_check_refusal());
                }
                Some(reply) => {
                    let own = reply == KeySearchReply::OwnLimit
                        || (matches!(reply, KeySearchReply::OtherKeyLimit(_))
                            && fault("key_search_another_key_limit"));
                    refused = Some((index, reply, own));
                    if !search || !own || fault("key_search_admits_second") {
                        break;
                    }
                }
            }
        }
        let Some(index) = granted else {
            let (last, reply, own) = refused.unwrap();
            if provisional && own {
                return Err(Refusal::no_other_key(
                    &NoOtherKeyDetail::new().with_keys_exhausted(),
                ));
            }
            let index = if own || fault("key_search_wider_limit") {
                first
            } else {
                last
            };
            let key = &catalog.accounts[index].credential_id;
            let final_reply = if search && !no_card {
                budget.ask(&id.1, key, strict, false).unwrap_or(reply)
            } else {
                reply
            };
            if search && !no_card && own {
                budget.exhausted.insert(id);
            }
            let exhausted = self.keys_exhausted_consumer
                && own
                && (search || strict_owner)
                && !fault("key_search_exhaustion");
            return Err(limited(key, &final_reply, exhausted));
        };
        let generation = pin.map_or(1, |(_, generation)| {
            generation + u64::from(req.mode() == AccountMode::Reassign)
        });
        if provisional {
            let at_grant = pin.map(|(_, generation)| generation);
            budget
                .provisional
                .insert(id.clone(), (req.conversation_key.clone(), index, at_grant));
        } else {
            budget
                .pins
                .insert(req.conversation_key.clone(), (index, generation));
        }
        let selected = &catalog.accounts[index];
        let grant = json!({
            "admission":{"id":id.1,"state":"admitted"},
            "account":{"provider":req.provider,"account_id":selected.account_id,"credential_id":selected.credential_id,"method":"apikey"},
            "pin":{"id":"key-search-pin","generation":generation,"affinity_expires_at_ms":1900000300000_u64,"admission_valid_until_ms":1900000300000_u64,"lease_valid_until_ms":1900000300000_u64,"mode":"admit"},
            "reason":{"code":"decision","decision_id":req.decision_id,"policy_version":"fixture","quota_age_band":"unknown"},
        });
        budget.grants.insert(id, (params.clone(), grant.clone()));
        Ok(grant)
    }

    pub(super) fn observe_key(&self, state: &mut State, params: &Value) -> Result<Value, Refusal> {
        let budget = state.key_search.as_mut().unwrap();
        let id = (
            self.principal().into(),
            params["admission_id"].as_str().unwrap().into(),
        );
        if params["kind"] == "admission_started" {
            if let Some((conversation, index, at_grant)) = budget.provisional.remove(&id) {
                let now = budget.pins.get(&conversation).map(|(_, at)| *at);
                let same = now == at_grant || self.fault("key_search_provisional_overwrites");
                if same && !self.fault("key_search_provisional_never_moves") {
                    let generation = now.unwrap_or(0) + 1;
                    budget.pins.insert(conversation, (index, generation));
                }
            }
        }
        if params["kind"] == "run_finished" {
            budget.ended.insert(id);
        }
        Ok(
            json!({"observation":{"id":"observed-key-search","duplicate":false,"bound":true,"effects":[]}}),
        )
    }
}

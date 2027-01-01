use super::*;

#[derive(Clone, Copy)]
pub(super) struct Seal {
    through: u64,
    damaged: Option<bool>,
}

pub(super) fn install(module: &Module, session: &str, through: u64) {
    module.world.test_seals.lock().unwrap().insert(
        session.into(),
        Seal {
            through,
            damaged: None,
        },
    );
}

pub(super) fn damage(handle: &FakeHandle, session: &str, keep: bool) -> bool {
    let mut seals = handle.0.world.test_seals.lock().unwrap();
    let Some(seal) = seals.get_mut(session) else {
        return false;
    };
    seal.damaged = Some(keep);
    true
}

fn seal(module: &Module, session: &str) -> Seal {
    module
        .world
        .test_seals
        .lock()
        .unwrap()
        .get(session)
        .copied()
        .unwrap_or(Seal {
            through: 0,
            damaged: None,
        })
}

pub(super) fn head(module: &Module, session: &str, mut reply: Reply) -> Reply {
    if module.world.serves(groups::SEALED_FIRST) {
        if let Reply::Response(body) = &mut reply {
            body["sealed_through"] = json!(seal(module, session).through);
            bump_at_seal(module, session, body);
        }
    }
    reply
}

pub(super) fn read(module: &Module, session: &str, params: &Value) -> Reply {
    serve(module, session, params, Module::read, true)
}

pub(super) fn history(module: &Module, session: &str, params: &Value) -> Reply {
    serve(module, session, params, Module::history, false)
}

fn serve(
    module: &Module,
    session: &str,
    params: &Value,
    read: fn(&Module, &str, &Value) -> Reply,
    is_read: bool,
) -> Reply {
    if !module.world.serves(groups::SEALED_FIRST) {
        return read(module, session, params);
    }
    let mut plain = params.clone();
    let fields = plain.as_object_mut().expect("params object");
    let preferred = fields
        .remove("sealed_first")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    fields.remove("include_sealed");
    let mut reply = read(module, session, &plain);
    let Reply::Response(body) = &mut reply else {
        return reply;
    };
    bump_at_seal(module, session, body);
    if !preferred {
        return reply;
    }
    let seal = seal(module, session);
    let fault = module.world.defects.sealed_first;
    let beg = body["messages"]
        .as_array()
        .and_then(|rows| rows.first())
        .and_then(|row| row["ordinal"].as_u64());
    let touches_seal = beg.is_some_and(|beg| beg <= seal.through);
    if touches_seal
        && (seal.damaged == Some(false) || (seal.damaged.is_some() && fault == Some("no_fallback")))
    {
        return refuse(
            errors::SEALED_PART_UNREADABLE,
            Some(json!({"reason":"damaged"})),
        );
    }
    let through = if seal.damaged.is_some() {
        0
    } else {
        seal.through
    };
    if fault != Some("omit_zero") || through != 0 {
        body["sealed_through"] = json!(through);
    }
    if touches_seal
        && through != 0
        && plain["form"] != "display"
        && fault != Some("retain_harness_shape")
    {
        body["row_shape"] = json!("broca");
        let rows = body["messages"].as_array_mut().unwrap();
        if let Some(index) = rows
            .iter()
            .position(|row| row["ordinal"].as_u64().unwrap() > through)
        {
            let next = rows[index]["ordinal"].clone();
            rows.truncate(index);
            if plain.get("ordinals").is_some() {
                body["next_ordinal"] = next;
            } else if is_read {
                body["next_from_ordinal"] = next;
            }
        }
    }
    reply
}

fn bump_at_seal(module: &Module, session: &str, body: &mut Value) {
    if module.world.defects.sealed_first == Some("seal_bumps_version")
        && seal(module, session).through > 0
    {
        body["history_version"] = json!(body["history_version"].as_u64().unwrap() + 1);
    }
}

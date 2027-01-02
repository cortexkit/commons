//! The names under which a person knows CortexKit's modules.

/// Module id and name, ordered by id. The same table is in
/// `cortexkit-windows-program-info`, which only build scripts use, and in the
/// CortexKit service. A name that changes there changes here, too.
const MODULES: &[(&str, &str)] = &[
    ("aft", "Agent Foundational Toolkit"),
    ("astrocyte", "Spending Tracker"),
    ("basal", "Automations"),
    ("broca", "Model Runner"),
    ("callosum", "Connected Devices"),
    ("cerebellum", "Browser and Computer Use"),
    ("cingulate", "Approvals"),
    ("ckbus", "Message Bus"),
    ("claustrum", "Credential Vault"),
    ("colliculus", "Voice and Media"),
    ("engram", "Backup and Restore"),
    ("entorhinal", "Fonsos and Projects"),
    ("fusiform", "Model Catalog"),
    ("inspect", "Process Inspector"),
    ("insula", "Usage Limits"),
    ("magic-context", "Context and Memory Manager"),
    ("motor", "Remote Builds"),
    ("nats-hub", "Message Bus Hub"),
    ("nats-server", "Message Bus Server"),
    ("occipital", "Chat Views"),
    ("plexus", "Service Connections"),
    ("prefrontal", "Agent Coordination"),
    ("striatum", "AI Model Routing"),
    ("subc-mcp", "MCP Gateway"),
    ("synapse", "Local AI Engine"),
    ("thalamus-harness", "Third-Party Harnesses"),
    ("wernicke", "Chat Bots"),
];

/// What the confirmation prompt calls the module: its name, or the id of a
/// module that isn't CortexKit's own.
pub(super) fn module_name(id: &str) -> &str {
    MODULES
        .iter()
        .find(|(module, _)| *module == id)
        .map_or(id, |(_, name)| name)
}

#[cfg(test)]
#[test]
fn a_person_reads_the_name_of_a_part_and_not_its_id() {
    assert_eq!(module_name("callosum"), "Connected Devices");
    assert_eq!(module_name("my-weather"), "my-weather");
    assert!(MODULES.windows(2).all(|pair| pair[0].0 < pair[1].0));
}

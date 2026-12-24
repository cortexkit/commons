//! The plain names of CortexKit's modules.

/// Module id and name, ordered by id. CortexKit shows a person the same names in
/// its list of modules, so a name changes in both places.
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

/// The plain name of the CortexKit module `id`, for [`Program::description`].
///
/// `id` is the module's id (`magic-context`), not its program's file name
/// (`ck-mc`).
///
/// # Panics
///
/// If the table in this crate has no such module. In a build script that stops
/// the build.
///
/// [`Program::description`]: crate::Program::description
pub fn module_name(id: &str) -> &'static str {
    MODULES
        .iter()
        .find(|(module, _)| *module == id)
        .map(|(_, name)| *name)
        .unwrap_or_else(|| {
            panic!("cortexkit-windows-program-info names no module {id:?} (src/modules.rs)")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_module_is_found_by_its_id() {
        assert_eq!(module_name("ckbus"), "Message Bus");
        assert_eq!(module_name("magic-context"), "Context and Memory Manager");
    }

    #[test]
    #[should_panic(expected = "names no module \"ck-example\"")]
    fn a_module_that_the_table_lacks_stops_the_build() {
        module_name("ck-example");
    }

    #[test]
    fn each_module_stands_once_in_the_table_and_has_a_name_of_its_own() {
        assert!(MODULES.windows(2).all(|pair| pair[0].0 < pair[1].0));
        let mut names: Vec<&str> = MODULES.iter().map(|(_, name)| *name).collect();
        names.sort_unstable();
        assert!(names.windows(2).all(|pair| pair[0] != pair[1]), "{names:?}");
    }
}

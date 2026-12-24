//! A build for Windows on an unknown processor. The only test in this file, because
//! it sets variables of the whole process.

use cortexkit_windows_program_info::{embed, Program};

#[test]
#[should_panic(expected = "writes nothing for Windows on \"x86\"")]
fn an_unknown_processor_stops_the_build() {
    std::env::set_var("CARGO_CFG_TARGET_OS", "windows");
    std::env::set_var("CARGO_CFG_TARGET_ARCH", "x86");
    embed(&Program {
        file: "ck-example",
        description: "CortexKit example",
        version: "1.2.3",
    });
}

use std::io::{self, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    cortexkit_sandbox::ready_confined_helper()?;
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    io::copy(&mut stdin, &mut stdout)?;
    stdout.flush()?;
    Ok(())
}

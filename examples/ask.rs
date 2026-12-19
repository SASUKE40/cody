//! Run with `cargo run --example ask -- "Run the tests"`.
use cody_agent::Agent;

fn main() -> Result<(), cody_agent::Error> {
    let task = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let result = Agent::new().max_turns(12).run(&task, |code| {
        eprintln!("{}\nRun this Python code? [y/N]", code.escape_debug());
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer).is_ok() && answer.trim() == "y"
    })?;
    println!("{}", result.final_message);
    Ok(())
}

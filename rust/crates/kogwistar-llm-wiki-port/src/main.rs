use std::process::ExitCode;

use kogwistar_llm_wiki_port::binary::{environment_from_pairs, run_cli_binary};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let environment = environment_from_pairs(std::env::vars());
    let result = run_cli_binary(&arguments, &environment);
    match result {
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}

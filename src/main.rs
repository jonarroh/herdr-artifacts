use std::process::ExitCode;

use clap::Parser;
use proyector::cli::{self, Cli};

fn main() -> ExitCode {
    cli::run(Cli::parse())
}

use clap::Parser;

use cairn::cli::{run, Cli};

fn main() {
    let cli = Cli::parse();
    if let Err(error) = run(cli) {
        eprintln!("cairn: {error:#}");
        std::process::exit(1);
    }
}

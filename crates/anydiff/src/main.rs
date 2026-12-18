use clap::Parser;

#[derive(Parser)]
#[command(name = "anydiff", version, about)]
struct Cli {}

fn main() {
    Cli::parse();
}

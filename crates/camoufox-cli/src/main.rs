//! `camoufox` CLI entry point.

#[cfg(feature = "automation")]
mod auto;
mod cli;

fn main() {
    cli::main();
}

//! Manual smoke test: run a Tavily search from the command line without the rpi host.
//!
//! Usage:
//!   TAVILY_API_KEY=tvly-... cargo run --example smoke -- "your query"
//!
//! Reads TAVILY_API_KEY (or ~/.rpi/agent/tavily.json). Prints the tool result JSON
//! on success, or the error message on failure; exits non-zero on failure.

use serde_json::json;

fn main() {
    let query = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let query = query.trim();
    if query.is_empty() {
        eprintln!("usage: cargo run --example smoke -- \"your query\"");
        std::process::exit(2);
    }
    match rpi_tavily::tool::run_search(&json!({ "query": query })) {
        Ok(result) => {
            println!("{result}");
        }
        Err(error) => {
            eprintln!("error: {error}");
            std::process::exit(1);
        }
    }
}

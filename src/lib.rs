//! rpi-tavily: a Tavily web search extension for the rpi Rust agent.

#![forbid(unsafe_code)]

pub mod client;
pub mod tool;

rpi_plugin_sdk::export_shared_plugin!(tool::register);

# rpi-tavily

A [Tavily](https://tavily.com/) web search extension for the [rpi](https://github.com/pi-rust/rpi-extension) Rust agent.

Repository: <https://github.com/zyxisme/rpi-tavily>

Registers one tool, `tavily_search`, that calls the Tavily Search API and returns ranked results with an optional synthesized answer, snippets and raw page content.

## Features

- **Tool `tavily_search`** with validated parameters:
  - `query` (required, trimmed, max 2000 chars)
  - `max_results` (default 5, clamped to 1..20)
  - `search_depth`: `basic` (default), `fast`, `ultra-fast`, `advanced`
  - `topic`: `general` (default), `news`, `finance`
  - `time_range`: `day`, `week`, `month`, `year`
  - `days` (1..365, only with `topic: "news"`)
  - `include_answer`: boolean or `basic` / `advanced`
  - `include_raw_content`: boolean or `markdown` / `text`
  - `include_domains` (max 300), `exclude_domains` (max 150) — bare domains only
- Bounded output: text content truncates long snippets/raw content, and structured `details` caps content at 4,000 chars and raw content at 8,000 chars.
- Clear error messages for missing key, 401, 429, 432/433 plan limits and network failures.
- API key stays in the `Authorization: Bearer` header; it is never sent in the request body or written to output.
- Network timeout: 45 s total, 10 s connect.

## API key configuration

The key is resolved in this order:

1. `TAVILY_API_KEY` environment variable
2. `~/.rpi/agent/tavily.json` (override path with `RPI_TAVILY_CONFIG`):

```json
{ "apiKey": "tvly-..." }
```

Recommended file permissions:

```sh
chmod 600 ~/.rpi/agent/tavily.json
```

`api_key` is also accepted as a field name in the config file.

### Other environment variables

| Variable | Purpose | Default |
| --- | --- | --- |
| `TAVILY_API_KEY` | Tavily API key (takes precedence over the config file) | — |
| `TAVILY_API_BASE_URL` | Override API base URL (a trailing `/search` is optional) | `https://api.tavily.com` |
| `RPI_TAVILY_CONFIG` | Override the config file path | `~/.rpi/agent/tavily.json` |

`TAVILY_API_BASE_URL` is useful for a proxy or mock server during testing.

## Build and test

Requires Rust 1.88+ and a C compiler (for `rustls`).

```sh
cargo test
cargo build --release
```

Artifacts: `target/release/librpi_tavily.so` (Linux), `.dylib` (macOS), `.dll` (Windows).

Manual smoke test without the host (uses the same key resolution):

```sh
TAVILY_API_KEY=tvly-... cargo run --example smoke -- "rust async runtime"
```

## Local install / development

```sh
# Global install built from source
rpi install --path . --force

# Install from GitHub (once a release with prebuilt archives exists)
rpi install rpi-tavily --github zyxisme/rpi-tavily
```

Or for quick reload during development:

```sh
rpi dev --path .
```

Verify the tool is registered:

```sh
rpi extension list --scope global
```

Then in an rpi session ask the agent to run a search, or call it from a prompt such as:

```text
Use tavily_search to find the latest Rust release notes.
```

## Security notes

- Returned web content is untrusted data; verify important claims against source pages.
- Do not put secrets or private data in search queries; queries are sent to `api.tavily.com`.
- The extension writes no local files.

## License

MIT

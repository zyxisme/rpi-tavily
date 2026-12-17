//! Behavior tests for the tool schema contract and the HTTP flow (using a local mock server).

use rpi_tavily::client::{search_with, SearchRequest, TavilyConfig};
use rpi_tavily::tool;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread;

struct CapturedRequest {
    request_line: String,
    headers: Vec<(String, String)>,
    body: String,
}

fn header<'a>(captured: &'a CapturedRequest, name: &str) -> Option<&'a str> {
    captured
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn start_mock_server(
    status_line: &'static str,
    response_body: &'static str,
) -> (String, thread::JoinHandle<CapturedRequest>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let addr = listener.local_addr().expect("mock addr");
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept request");
        let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
        let mut request_line = String::new();
        reader
            .read_line(&mut request_line)
            .expect("read request line");
        let mut headers = Vec::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).expect("read header");
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some((key, value)) = trimmed.split_once(':') {
                headers.push((key.trim().to_string(), value.trim().to_string()));
            }
        }
        let content_length = headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, value)| value.parse::<usize>().ok())
            .unwrap_or(0);
        let mut body = vec![0u8; content_length];
        if content_length > 0 {
            reader.read_exact(&mut body).expect("read body");
        }
        let mut stream = stream;
        let response = format!(
            "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
            response_body.len()
        );
        stream
            .write_all(response.as_bytes())
            .expect("write response");
        stream.flush().ok();
        CapturedRequest {
            request_line,
            headers,
            body: String::from_utf8(body).expect("utf8 body"),
        }
    });
    (format!("http://{addr}"), handle)
}

#[test]
fn success_round_trip_sends_bearer_key_and_parses_results() {
    let response_body = r##"{
        "query": "rust async",
        "answer": "Tokio is the most used async runtime.",
        "results": [{
            "title": "Tokio",
            "url": "https://tokio.rs/",
            "content": "An asynchronous runtime for Rust.",
            "score": 0.97,
            "raw_content": "# Tokio\nAsync runtime"
        }],
        "response_time": 0.31,
        "request_id": "req-123",
        "usage": {"credits": 1}
    }"##;
    let (base_url, server) = start_mock_server("200 OK", response_body);
    let client = rpi_tavily::client::build_client().expect("client");
    let config = TavilyConfig::new("tvly-test-key", base_url);
    let request = SearchRequest::from_params(&json!({
        "query": "rust async",
        "max_results": 3,
        "include_answer": true,
        "include_domains": ["tokio.rs"],
        "__rpi": {"sessionId": "ignored"}
    }))
    .expect("valid params");

    let response = search_with(&client, &config, &request).expect("search succeeds");
    assert_eq!(response.count(), 1);
    assert_eq!(
        response.answer.as_deref(),
        Some("Tokio is the most used async runtime.")
    );
    assert_eq!(response.request_id.as_deref(), Some("req-123"));
    assert_eq!(response.usage, Some(json!({"credits": 1})));
    let text = response.format_text();
    assert!(text.contains("Tokio"));
    assert!(text.contains("https://tokio.rs/"));

    let captured = server.join().expect("mock server finished");
    assert_eq!(captured.request_line.trim_end(), "POST /search HTTP/1.1");
    assert_eq!(
        header(&captured, "authorization"),
        Some("Bearer tvly-test-key")
    );
    assert!(header(&captured, "content-type")
        .unwrap_or("")
        .starts_with("application/json"));
    let body: Value = serde_json::from_str(&captured.body).expect("json request body");
    assert_eq!(body["query"], "rust async");
    assert_eq!(body["max_results"], 3);
    assert_eq!(body["include_answer"], true);
    assert_eq!(body["include_domains"], json!(["tokio.rs"]));
    assert!(body.get("api_key").is_none());
}

#[test]
fn unauthorized_response_is_reported_clearly() {
    let (base_url, server) = start_mock_server(
        "401 Unauthorized",
        r#"{"detail":{"error":"Unauthorized: missing or invalid API key."}}"#,
    );
    let client = rpi_tavily::client::build_client().expect("client");
    let config = TavilyConfig::new("bad-key", base_url);
    let request = SearchRequest::from_params(&json!({"query": "x"})).expect("valid params");

    let error = search_with(&client, &config, &request).expect_err("must fail");
    assert!(error.contains("authentication failed (401)"), "{error}");
    assert!(
        error.contains("Unauthorized: missing or invalid API key."),
        "{error}"
    );
    assert!(error.contains("TAVILY_API_KEY"), "{error}");
    server.join().expect("mock server finished");
}

#[test]
fn invalid_json_response_is_reported() {
    let (base_url, server) = start_mock_server("200 OK", "not-json");
    let client = rpi_tavily::client::build_client().expect("client");
    let config = TavilyConfig::new("tvly-test-key", base_url);
    let request = SearchRequest::from_params(&json!({"query": "x"})).expect("valid params");

    let error = search_with(&client, &config, &request).expect_err("must fail");
    assert!(error.contains("invalid JSON"), "{error}");
    server.join().expect("mock server finished");
}

#[test]
fn schema_contract_is_exposed_for_the_host() {
    let schema = tool::tool_schema();
    assert_eq!(rpi_plugin_sdk::stb_text!(schema.name), "tavily_search");
    let description = rpi_plugin_sdk::stb_text!(schema.description);
    for guidance in [
        "TAVILY_API_KEY",
        "untrusted",
        "verify",
        "45-second",
        "No local files",
    ] {
        assert!(
            description.contains(guidance),
            "missing guidance: {guidance}"
        );
    }
    let params: Value = serde_json::from_str(&rpi_plugin_sdk::stb_text!(schema.parameters))
        .expect("valid schema json");
    assert_eq!(params["type"], "object");
    assert_eq!(params["required"], json!(["query"]));
    assert_eq!(params["additionalProperties"], true);
    assert_eq!(params["properties"]["max_results"]["minimum"], 1);
    assert_eq!(params["properties"]["max_results"]["maximum"], 20);
    assert_eq!(params["properties"]["include_domains"]["maxItems"], 300);
    assert_eq!(params["properties"]["exclude_domains"]["maxItems"], 150);

    let metadata: Value =
        serde_json::from_str(&tool::tool_prompt_metadata()).expect("valid prompt json");
    assert!(metadata["promptSnippet"]
        .as_str()
        .is_some_and(|text| !text.is_empty()));
    assert!(metadata["promptGuidelines"]
        .as_array()
        .is_some_and(|items| items.len() >= 2));
}

#[test]
fn bad_params_fail_before_any_network_or_key_lookup() {
    let error = tool::run_search(&json!({"query": "   "})).expect_err("must reject");
    assert_eq!(error, "query must not be empty");
    let error = tool::run_search(&json!({"query": "x", "topic": "news", "days": 0}))
        .expect_err("must reject");
    assert!(error.contains("days must be between 1 and 365"), "{error}");
}

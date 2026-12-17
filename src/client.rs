//! Tavily API request construction, API key resolution, HTTP calls and result formatting.

use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_BASE_URL: &str = "https://api.tavily.com";
pub const USER_AGENT: &str = concat!("rpi-tavily/", env!("CARGO_PKG_VERSION"));
pub const DEFAULT_MAX_RESULTS: u64 = 5;
pub const MAX_MAX_RESULTS: u64 = 20;
pub const MAX_QUERY_CHARS: usize = 2000;
pub const REQUEST_TIMEOUT_SECS: u64 = 45;
pub const CONNECT_TIMEOUT_SECS: u64 = 10;
pub const MAX_CONFIG_BYTES: u64 = 64 * 1024;
pub const CONFIG_RELATIVE_PATH: &str = ".rpi/agent/tavily.json";

const MAX_INCLUDE_DOMAINS: usize = 300;
const MAX_EXCLUDE_DOMAINS: usize = 150;
const MAX_ANSWER_CHARS: usize = 4_000;
const MAX_CONTENT_CHARS: usize = 4_000;
const MAX_RAW_CONTENT_CHARS: usize = 8_000;
const MAX_TEXT_CONTENT_CHARS: usize = 1_200;
const MAX_TEXT_RAW_CHARS: usize = 1_200;
const MAX_ERROR_DETAIL_CHARS: usize = 300;

const SEARCH_DEPTHS: [&str; 4] = ["basic", "advanced", "fast", "ultra-fast"];
const TOPICS: [&str; 3] = ["general", "news", "finance"];
const TIME_RANGES: [&str; 4] = ["day", "week", "month", "year"];
const ANSWER_MODES: [&str; 2] = ["basic", "advanced"];
const RAW_CONTENT_MODES: [&str; 2] = ["markdown", "text"];

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push_str(" ... [truncated]");
    out
}

fn optional_choice(
    params: &Value,
    field: &str,
    default: Option<&str>,
    choices: &[&str],
) -> Result<Option<String>, String> {
    match params.get(field) {
        None | Some(Value::Null) => Ok(default.map(str::to_string)),
        Some(Value::String(raw)) => {
            let value = raw.trim().to_ascii_lowercase();
            if choices.contains(&value.as_str()) {
                Ok(Some(value))
            } else {
                Err(format!(
                    "{field} must be one of: {} (got {raw:?})",
                    choices.join(", ")
                ))
            }
        }
        Some(_) => Err(format!(
            "{field} must be a string, one of: {}",
            choices.join(", ")
        )),
    }
}

fn optional_bool_or_choice(
    params: &Value,
    field: &str,
    choices: &[&str],
) -> Result<Option<Value>, String> {
    match params.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(Value::Bool(*flag))),
        Some(Value::String(raw)) => {
            let value = raw.trim().to_ascii_lowercase();
            if choices.contains(&value.as_str()) {
                Ok(Some(Value::String(value)))
            } else {
                Err(format!(
                    "{field} must be a boolean or one of: {} (got {raw:?})",
                    choices.join(", ")
                ))
            }
        }
        Some(_) => Err(format!(
            "{field} must be a boolean or one of: {}",
            choices.join(", ")
        )),
    }
}

fn optional_u64(params: &Value, field: &str) -> Result<Option<u64>, String> {
    match params.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("{field} must be a non-negative integer")),
    }
}

fn parse_domains(params: &Value, field: &str, max: usize) -> Result<Vec<String>, String> {
    let Some(raw) = params.get(field) else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let Some(items) = raw.as_array() else {
        return Err(format!("{field} must be an array of domain names"));
    };
    let mut seen = std::collections::HashSet::new();
    let mut domains = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let Some(text) = item.as_str() else {
            return Err(format!("{field}[{index}] must be a string"));
        };
        let domain = text.trim();
        if domain.is_empty() {
            return Err(format!("{field}[{index}] must not be empty"));
        }
        if domain.contains("://") || domain.contains('/') || domain.contains(char::is_whitespace) {
            return Err(format!(
                "{field}[{index}] must be a bare domain like \"example.com\" (no scheme, path or whitespace)"
            ));
        }
        let key = domain.to_ascii_lowercase();
        if seen.insert(key) {
            domains.push(domain.to_string());
        }
    }
    if domains.len() > max {
        return Err(format!(
            "{field} accepts at most {max} domains (got {})",
            domains.len()
        ));
    }
    Ok(domains)
}

/// Validated `tavily_search` tool parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchRequest {
    pub query: String,
    pub max_results: u64,
    pub search_depth: String,
    pub topic: String,
    pub time_range: Option<String>,
    pub days: Option<u64>,
    pub include_answer: Option<Value>,
    pub include_raw_content: Option<Value>,
    pub include_domains: Vec<String>,
    pub exclude_domains: Vec<String>,
}

impl SearchRequest {
    pub fn from_params(params: &Value) -> Result<Self, String> {
        let query = params
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .ok_or("query is required and must be a string")?;
        if query.is_empty() {
            return Err("query must not be empty".into());
        }
        let query_chars = query.chars().count();
        if query_chars > MAX_QUERY_CHARS {
            return Err(format!(
                "query is too long: {query_chars} characters (max {MAX_QUERY_CHARS})"
            ));
        }

        let max_results = optional_u64(params, "max_results")?
            .unwrap_or(DEFAULT_MAX_RESULTS)
            .clamp(1, MAX_MAX_RESULTS);
        let search_depth = optional_choice(params, "search_depth", Some("basic"), &SEARCH_DEPTHS)?
            .unwrap_or_else(|| "basic".into());
        let topic = optional_choice(params, "topic", Some("general"), &TOPICS)?
            .unwrap_or_else(|| "general".into());
        let time_range = optional_choice(params, "time_range", None, &TIME_RANGES)?;

        let days = optional_u64(params, "days")?;
        if let Some(days) = days {
            if !(1..=365).contains(&days) {
                return Err("days must be between 1 and 365".into());
            }
            if topic != "news" {
                return Err("days is only supported when topic is \"news\"".into());
            }
        }

        let include_answer = optional_bool_or_choice(params, "include_answer", &ANSWER_MODES)?;
        let include_raw_content =
            optional_bool_or_choice(params, "include_raw_content", &RAW_CONTENT_MODES)?;
        let include_domains = parse_domains(params, "include_domains", MAX_INCLUDE_DOMAINS)?;
        let exclude_domains = parse_domains(params, "exclude_domains", MAX_EXCLUDE_DOMAINS)?;

        Ok(Self {
            query: query.to_string(),
            max_results,
            search_depth,
            topic,
            time_range,
            days,
            include_answer,
            include_raw_content,
            include_domains,
            exclude_domains,
        })
    }

    /// JSON body sent to `POST {base}/search`. The API key is never placed in the body.
    pub fn payload(&self) -> Value {
        let mut body = Map::new();
        body.insert("query".into(), json!(self.query));
        body.insert("max_results".into(), json!(self.max_results));
        body.insert("search_depth".into(), json!(self.search_depth));
        body.insert("topic".into(), json!(self.topic));
        if let Some(time_range) = &self.time_range {
            body.insert("time_range".into(), json!(time_range));
        }
        if let Some(days) = self.days {
            body.insert("days".into(), json!(days));
        }
        if let Some(include_answer) = &self.include_answer {
            body.insert("include_answer".into(), include_answer.clone());
        }
        if let Some(include_raw_content) = &self.include_raw_content {
            body.insert("include_raw_content".into(), include_raw_content.clone());
        }
        if !self.include_domains.is_empty() {
            body.insert("include_domains".into(), json!(self.include_domains));
        }
        if !self.exclude_domains.is_empty() {
            body.insert("exclude_domains".into(), json!(self.exclude_domains));
        }
        Value::Object(body)
    }
}

/// Resolved endpoint and API key used for a search call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TavilyConfig {
    pub api_key: String,
    pub endpoint: String,
}

impl TavilyConfig {
    pub fn new(api_key: impl Into<String>, base_url: impl Into<String>) -> Self {
        let base = base_url.into();
        let trimmed = base.trim().trim_end_matches('/');
        let endpoint = if trimmed.ends_with("/search") {
            trimmed.to_string()
        } else {
            format!("{trimmed}/search")
        };
        Self {
            api_key: api_key.into(),
            endpoint,
        }
    }

    pub fn from_env() -> Result<Self, String> {
        let api_key = resolve_api_key()?;
        let base = std::env::var("TAVILY_API_BASE_URL")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        Ok(Self::new(api_key, base))
    }
}

pub fn config_path() -> PathBuf {
    if let Some(path) = std::env::var_os("RPI_TAVILY_CONFIG") {
        let path = PathBuf::from(path);
        if !path.as_os_str().is_empty() {
            return path;
        }
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from));
    match home {
        Some(home) => home.join(CONFIG_RELATIVE_PATH),
        None => PathBuf::from(CONFIG_RELATIVE_PATH),
    }
}

fn missing_key_message(path: &Path) -> String {
    format!(
        "Tavily API key is not configured. Set the TAVILY_API_KEY environment variable, \
or create {} with {{\"apiKey\":\"tvly-...\"}} (recommended file mode 0600).",
        path.display()
    )
}

/// Parse a config file body: `{"apiKey": "tvly-..."}` (also accepts `api_key`).
pub fn parse_api_key_json(text: &str) -> Result<Option<String>, String> {
    let value: Value =
        serde_json::from_str(text).map_err(|e| format!("Tavily config is not valid JSON: {e}"))?;
    let Some(object) = value.as_object() else {
        return Err("Tavily config must be a JSON object with an \"apiKey\" field".into());
    };
    for key in ["apiKey", "api_key"] {
        let Some(raw) = object.get(key) else {
            continue;
        };
        if raw.is_null() {
            continue;
        }
        let Some(text) = raw.as_str() else {
            return Err(format!("Tavily config field \"{key}\" must be a string"));
        };
        let text = text.trim();
        if text.is_empty() {
            return Err(format!("Tavily config field \"{key}\" must not be empty"));
        }
        return Ok(Some(text.to_string()));
    }
    Ok(None)
}

fn read_api_key_file(path: &Path) -> Result<Option<String>, String> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "failed to read Tavily config {}: {error}",
                path.display()
            ))
        }
    };
    if metadata.len() > MAX_CONFIG_BYTES {
        return Err(format!(
            "Tavily config {} is too large ({} bytes, max {MAX_CONFIG_BYTES})",
            path.display(),
            metadata.len()
        ));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("failed to read Tavily config {}: {error}", path.display()))?;
    parse_api_key_json(&text)
        .map_err(|error| format!("invalid Tavily config {}: {error}", path.display()))
}

/// Resolve the API key: `TAVILY_API_KEY` env var first, then the config file.
pub fn resolve_api_key() -> Result<String, String> {
    if let Some(key) = std::env::var("TAVILY_API_KEY")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        return Ok(key);
    }
    let path = config_path();
    match read_api_key_file(&path)? {
        Some(key) => Ok(key),
        None => Err(missing_key_message(&path)),
    }
}

pub fn build_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .user_agent(USER_AGENT)
        .build()
        .map_err(|error| format!("failed to build HTTP client: {error}"))
}

fn api_error_detail(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    for key in ["detail", "error", "message"] {
        let Some(field) = value.get(key) else {
            continue;
        };
        let text = field.as_str().map(str::to_string).or_else(|| {
            field
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        if let Some(text) = text {
            let text = text.trim();
            if !text.is_empty() {
                return Some(truncate_chars(text, MAX_ERROR_DETAIL_CHARS));
            }
        }
    }
    None
}

fn api_error_message(status: u16, body: &str) -> String {
    let detail = api_error_detail(body).unwrap_or_else(|| {
        let trimmed = body.trim();
        if trimmed.is_empty() {
            "empty response body".to_string()
        } else {
            truncate_chars(trimmed, MAX_ERROR_DETAIL_CHARS)
        }
    });
    let detail = detail.trim().trim_end_matches('.').to_string();
    match status {
        401 => format!(
            "Tavily authentication failed (401): {detail}. Check TAVILY_API_KEY and that the key is active."
        ),
        429 => format!("Tavily rate limit exceeded (429): {detail}. Retry later."),
        432 | 433 => format!(
            "Tavily account limit reached ({status}): {detail}. Check your Tavily plan and usage limits."
        ),
        _ => format!("Tavily request failed with HTTP {status}: {detail}"),
    }
}

fn bound_result(item: &Value) -> Value {
    let mut object = item.as_object().cloned().unwrap_or_default();
    for (key, limit) in [
        ("content", MAX_CONTENT_CHARS),
        ("raw_content", MAX_RAW_CONTENT_CHARS),
    ] {
        if let Some(Value::String(text)) = object.get(key) {
            let bounded = truncate_chars(text, limit);
            object.insert(key.to_string(), Value::String(bounded));
        }
    }
    Value::Object(object)
}

/// Parsed and size-bounded Tavily search response.
#[derive(Debug, Clone)]
pub struct SearchResponse {
    pub query: String,
    pub answer: Option<String>,
    pub results: Vec<Value>,
    pub response_time: Option<Value>,
    pub usage: Option<Value>,
    pub request_id: Option<String>,
}

impl SearchResponse {
    pub fn from_api_value(query: &str, value: Value) -> Self {
        let answer = value
            .get("answer")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| truncate_chars(text, MAX_ANSWER_CHARS));
        let results = value
            .get("results")
            .and_then(Value::as_array)
            .map(|items| items.iter().map(bound_result).collect())
            .unwrap_or_default();
        let request_id = value
            .get("request_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        Self {
            query: query.to_string(),
            answer,
            results,
            response_time: value.get("response_time").cloned(),
            usage: value.get("usage").cloned(),
            request_id,
        }
    }

    pub fn count(&self) -> usize {
        self.results.len()
    }

    /// Structured payload returned to the host as tool `details`.
    pub fn details(&self) -> Value {
        json!({
            "query": self.query,
            "answer": self.answer,
            "count": self.count(),
            "results": self.results,
            "response_time": self.response_time,
            "usage": self.usage,
            "request_id": self.request_id,
        })
    }

    /// Bounded text summary returned to the model as tool content.
    pub fn format_text(&self) -> String {
        let mut out = if self.results.is_empty() {
            format!("Tavily returned no results for \"{}\".", self.query)
        } else {
            format!(
                "Found {} Tavily result(s) for \"{}\":",
                self.results.len(),
                self.query
            )
        };
        if let Some(answer) = &self.answer {
            out.push_str("\n\nAnswer: ");
            out.push_str(answer);
        }
        for (index, hit) in self.results.iter().enumerate() {
            let title = hit
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let url = hit
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            out.push_str(&format!(
                "\n\n{}. {}",
                index + 1,
                if title.is_empty() {
                    "(untitled)"
                } else {
                    title
                }
            ));
            if !url.is_empty() {
                out.push_str(&format!("\n   {url}"));
            }
            let mut meta: Vec<String> = Vec::new();
            if let Some(score) = hit.get("score").and_then(Value::as_f64) {
                meta.push(format!("score {score:.3}"));
            }
            if let Some(date) = hit
                .get("published_date")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                meta.push(format!("published {date}"));
            }
            if !meta.is_empty() {
                out.push_str(&format!("\n   {}", meta.join(" | ")));
            }
            if let Some(content) = hit
                .get("content")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                out.push_str("\n   ");
                out.push_str(&truncate_chars(content, MAX_TEXT_CONTENT_CHARS));
            }
            if let Some(raw) = hit
                .get("raw_content")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                out.push_str("\n   Raw content: ");
                out.push_str(&truncate_chars(raw, MAX_TEXT_RAW_CHARS));
            }
        }
        out
    }
}

/// Execute one Tavily search using an already-built client and explicit config.
pub fn search_with(
    client: &reqwest::blocking::Client,
    config: &TavilyConfig,
    request: &SearchRequest,
) -> Result<SearchResponse, String> {
    let api_key = config.api_key.trim();
    if api_key.is_empty() {
        return Err(
            "Tavily API key is empty. Set TAVILY_API_KEY or configure ~/.rpi/agent/tavily.json."
                .into(),
        );
    }
    let response = client
        .post(&config.endpoint)
        .bearer_auth(api_key)
        .header("accept", "application/json")
        .json(&request.payload())
        .send()
        .map_err(|error| format!("Tavily request failed: {error}"))?;
    let status = response.status();
    let body = response
        .text()
        .map_err(|error| format!("failed to read Tavily response: {error}"))?;
    if !status.is_success() {
        return Err(api_error_message(status.as_u16(), &body));
    }
    let value: Value = serde_json::from_str(&body).map_err(|error| {
        format!(
            "Tavily returned invalid JSON: {error} (body: {})",
            truncate_chars(body.trim(), MAX_ERROR_DETAIL_CHARS)
        )
    })?;
    Ok(SearchResponse::from_api_value(&request.query, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_payload() {
        let request = SearchRequest::from_params(&json!({"query": "  rust language  "})).unwrap();
        assert_eq!(request.query, "rust language");
        assert_eq!(request.max_results, 5);
        assert_eq!(request.search_depth, "basic");
        assert_eq!(request.topic, "general");
        assert_eq!(
            request.payload(),
            json!({
                "query": "rust language",
                "max_results": 5,
                "search_depth": "basic",
                "topic": "general"
            })
        );
    }

    #[test]
    fn full_payload_and_dedupe_domains() {
        let request = SearchRequest::from_params(&json!({
            "query": "ai news",
            "max_results": 99,
            "search_depth": "advanced",
            "topic": "news",
            "days": 3,
            "time_range": "week",
            "include_answer": "advanced",
            "include_raw_content": "markdown",
            "include_domains": ["Example.com", "example.com", " docs.rs "],
            "exclude_domains": ["spam.example"]
        }))
        .unwrap();
        assert_eq!(request.max_results, MAX_MAX_RESULTS);
        let payload = request.payload();
        assert_eq!(payload["days"], 3);
        assert_eq!(payload["time_range"], "week");
        assert_eq!(payload["include_answer"], "advanced");
        assert_eq!(payload["include_raw_content"], "markdown");
        assert_eq!(
            payload["include_domains"],
            json!(["Example.com", "docs.rs"])
        );
        assert_eq!(payload["exclude_domains"], json!(["spam.example"]));
        assert!(payload.get("api_key").is_none());
    }

    #[test]
    fn max_results_is_clamped() {
        let low = SearchRequest::from_params(&json!({"query": "x", "max_results": 0})).unwrap();
        assert_eq!(low.max_results, 1);
        let high = SearchRequest::from_params(&json!({"query": "x", "max_results": 1000})).unwrap();
        assert_eq!(high.max_results, MAX_MAX_RESULTS);
    }

    #[test]
    fn rejects_invalid_params() {
        assert!(SearchRequest::from_params(&json!({})).is_err());
        assert!(SearchRequest::from_params(&json!({"query": "   "})).is_err());
        assert!(SearchRequest::from_params(&json!({"query": 42})).is_err());
        assert!(SearchRequest::from_params(&json!({"query": "x".repeat(2001)})).is_err());
        assert!(
            SearchRequest::from_params(&json!({"query": "x", "search_depth": "deep"})).is_err()
        );
        assert!(SearchRequest::from_params(&json!({"query": "x", "topic": "sports"})).is_err());
        assert!(SearchRequest::from_params(&json!({"query": "x", "days": 7})).is_err());
        assert!(
            SearchRequest::from_params(&json!({"query": "x", "topic": "news", "days": 0})).is_err()
        );
        assert!(
            SearchRequest::from_params(&json!({"query": "x", "topic": "news", "days": 366}))
                .is_err()
        );
        assert!(SearchRequest::from_params(
            &json!({"query": "x", "include_domains": ["https://example.com"]})
        )
        .is_err());
        assert!(
            SearchRequest::from_params(&json!({"query": "x", "include_domains": [1]})).is_err()
        );
        assert!(
            SearchRequest::from_params(&json!({"query": "x", "include_answer": "max"})).is_err()
        );
        assert!(SearchRequest::from_params(&json!({"query": "x", "max_results": -1})).is_err());
        assert!(SearchRequest::from_params(&json!({"query": "x", "max_results": "5"})).is_err());
    }

    #[test]
    fn boots_answer_and_raw_content_accept_booleans() {
        let request = SearchRequest::from_params(&json!({
            "query": "x",
            "include_answer": true,
            "include_raw_content": false
        }))
        .unwrap();
        let payload = request.payload();
        assert_eq!(payload["include_answer"], true);
        assert_eq!(payload["include_raw_content"], false);
    }

    #[test]
    fn endpoint_normalization() {
        assert_eq!(
            TavilyConfig::new("k", "https://api.tavily.com/").endpoint,
            "https://api.tavily.com/search"
        );
        assert_eq!(
            TavilyConfig::new("k", "http://127.0.0.1:8080/search").endpoint,
            "http://127.0.0.1:8080/search"
        );
    }

    #[test]
    fn parses_api_key_json() {
        assert_eq!(
            parse_api_key_json(r#"{"apiKey":"  tvly-abc  "}"#).unwrap(),
            Some("tvly-abc".into())
        );
        assert_eq!(
            parse_api_key_json(r#"{"api_key":"tvly-def"}"#).unwrap(),
            Some("tvly-def".into())
        );
        assert_eq!(parse_api_key_json(r#"{}"#).unwrap(), None);
        assert_eq!(parse_api_key_json(r#"{"apiKey":null}"#).unwrap(), None);
        assert!(parse_api_key_json("not json").is_err());
        assert!(parse_api_key_json(r#"[]"#).is_err());
        assert!(parse_api_key_json(r#"{"apiKey":123}"#).is_err());
        assert!(parse_api_key_json(r#"{"apiKey":"   "}"#).is_err());
    }

    #[test]
    fn error_messages_map_status_and_detail() {
        let unauthorized = api_error_message(401, r#"{"detail":{"error":"Unauthorized"}}"#);
        assert!(unauthorized.contains("authentication failed (401)"));
        assert!(unauthorized.contains("Unauthorized"));
        assert!(unauthorized.contains("TAVILY_API_KEY"));
        let limited = api_error_message(429, r#"{"detail":"rate limit"}"#);
        assert!(limited.contains("rate limit exceeded (429)"));
        let plan = api_error_message(432, r#"{"detail":"plan limit"}"#);
        assert!(plan.contains("account limit reached (432)"));
        let plain = api_error_message(500, "boom");
        assert!(plain.contains("HTTP 500: boom"));
    }

    #[test]
    fn formats_text_and_bounds_raw_content() {
        let long_raw = "x".repeat(20_000);
        let response = SearchResponse::from_api_value(
            "rust",
            json!({
                "answer": "Rust is a language.",
                "results": [{
                    "title": "Rust",
                    "url": "https://www.rust-lang.org/",
                    "content": "A language",
                    "score": 0.98,
                    "published_date": "2026-01-01",
                    "raw_content": long_raw
                }],
                "response_time": 0.42,
                "request_id": "req-1"
            }),
        );
        assert_eq!(response.count(), 1);
        let raw = response.results[0]["raw_content"].as_str().unwrap();
        assert!(raw.ends_with("[truncated]"));
        assert!(raw.chars().count() <= MAX_RAW_CONTENT_CHARS + 32);
        let text = response.format_text();
        assert!(text.contains("Found 1 Tavily result(s)"));
        assert!(text.contains("Answer: Rust is a language."));
        assert!(text.contains("https://www.rust-lang.org/"));
        assert!(text.contains("score 0.980"));
        assert!(text.chars().count() < 5_000);
        let details = response.details();
        assert_eq!(details["count"], 1);
        assert_eq!(details["request_id"], "req-1");
        assert_eq!(details["usage"], Value::Null);
    }

    #[test]
    fn formats_empty_results() {
        let response = SearchResponse::from_api_value("missing", json!({"results": []}));
        assert_eq!(
            response.format_text(),
            "Tavily returned no results for \"missing\"."
        );
        assert_eq!(response.details()["count"], 0);
    }
}

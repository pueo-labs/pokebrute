//! Local loopback-only model client, bounded planners, and worker-budget
//! measurement harness (#169, #170).
//!
//! Safety boundaries:
//! - Zero cloud/paid services and zero external hosts: only explicit `http://`
//!   loopback endpoints (`127.0.0.1`, `[::1]`, or `localhost` resolving
//!   strictly to loopback addresses) are permitted, and the player must opt in
//!   (`user_approved_local_server = true`) before any socket is opened.
//! - Zero raw buttons, zero save writes, and zero direct policy overrides:
//!   - `Say` produces bounded commentary only and presses nothing.
//!   - `Propose` produces a checked `PlanProposal` (wrapping `BattlePlan` and
//!     `TeamPlan`) that must beat a random sweep in play (#170).
//!   - `Choose` produces a legal `eval::ChoiceReply` tied to the asked
//!     `DecisionRecord`, falling back cleanly to the scripted option on any
//!     timeout, transport error, oversized reply, or invalid JSON (#171).

use crate::{
    Result,
    eval::{
        ChoiceReply, DecisionRecord, FallbackReason, MAX_REPLY_LATENCY_MS, ResolvedChoice,
        resolve_reply,
    },
    game::{read_json, write_no_follow},
    routine::BattlePlan,
    skill::SkillMenu,
};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs},
    path::Path,
    time::{Duration, Instant},
};

/// Default bounded response limit for loopback model HTTP calls (256 KiB).
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 256 * 1024;
/// Hard upper cap for loopback model HTTP responses (4 MiB).
pub const HARD_MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum HTTP response header section size (16 KiB).
const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Hard upper cap for per-request timeout (120 seconds for offline planning).
pub const HARD_MAX_TIMEOUT_MS: u64 = 120_000;
/// Maximum file size for a checked `PlanProposal` JSON file (64 KiB).
pub const MAX_PLAN_PROPOSAL_BYTES: usize = 64 * 1024;
/// Maximum character length for a model choice rationale.
pub const MAX_RATIONALE_CHARS: usize = 240;
/// Maximum character length for a commentary (`Say`) line.
pub const MAX_SAY_CHARS: usize = 280;
/// Maximum allowed worker slowdown percentage beside a local model (#169).
pub const MAX_WORKER_SLOWDOWN_PCT: f64 = 10.0;
/// Minimum paired benchmark runs required to classify model placement (#169).
pub const DEFAULT_REQUIRED_RUNS: usize = 5;
/// Required win-rate improvement (points, 0..=100) for model plans vs sweep (#170).
pub const PLAN_PROMOTION_MARGIN_POINTS: f64 = 10.0;
/// Default plan count per side (model vs random sweep) for #170 comparison.
pub const DEFAULT_PLANS_PER_SIDE: usize = 8;
/// Default held-out try range lower bound per side for #170 comparison.
pub const DEFAULT_MIN_TRIALS_PER_SIDE: u32 = 300;
/// Live reply compliance floor for #171 (95 percent within 2 seconds).
pub const MIN_WITHIN_LATENCY_PCT: f64 = 95.0;

/// Explicit permission tiers from #170.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelPermission {
    /// Commentary from app-supplied player-facing facts; presses nothing.
    Say,
    /// Writes a checked plan proposal tested in play before adoption.
    Propose,
    /// Picks one legal skill option live; falls back to script on any failure.
    Choose,
}

/// Supported local loopback JSON server protocols.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalBackend {
    /// Ollama non-streaming `/api/generate` JSON envelope.
    OllamaGenerate,
    /// llama.cpp non-streaming `/completion` JSON envelope.
    LlamaCppCompletion,
}

/// Validated `http://` loopback-only endpoint (`127.0.0.1`, `[::1]`, or `localhost`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct LocalEndpoint {
    raw: String,
    host: String,
    port: u16,
    path: String,
}

impl LocalEndpoint {
    /// Parse and validate an explicit loopback-only `http://` URL.
    ///
    /// Refuses non-HTTP schemes, credentials (`@`), query/fragment strings,
    /// whitespace/control characters, and every non-loopback host (including
    /// `0.0.0.0`, LAN IPs, public hostnames, and numeric IP encodings).
    pub fn parse(url: &str) -> Result<Self> {
        if url.is_empty()
            || url
                .bytes()
                .any(|b| b <= 0x20 || b == 0x7f || b == b'?' || b == b'#')
        {
            return Err(
                "Local model URL must not contain whitespace, control bytes, query, or fragment"
                    .into(),
            );
        }
        let Some(rest) = url.strip_prefix("http://") else {
            return Err("Local model URL must use explicit http:// loopback scheme".into());
        };
        let (authority, path) = match rest.find('/') {
            Some(pos) => (&rest[..pos], &rest[pos..]),
            None => (rest, "/"),
        };
        if authority.is_empty() || authority.contains('@') {
            return Err("Local model URL must not contain userinfo or an empty host".into());
        }
        let (host, port) = if let Some(after_bracket) = authority.strip_prefix('[') {
            let Some(close) = after_bracket.find(']') else {
                return Err("Unclosed IPv6 literal in local model URL".into());
            };
            let ipv6 = &after_bracket[..close];
            if ipv6 != "::1" {
                return Err(format!("Refusing non-loopback IPv6 host [{ipv6}]").into());
            }
            let tail = &after_bracket[close + 1..];
            let port = parse_optional_port(tail)?;
            ("[::1]".to_owned(), port)
        } else {
            let (raw_host, port_tail) = match authority.find(':') {
                Some(pos) => (&authority[..pos], &authority[pos..]),
                None => (authority, ""),
            };
            let lower = raw_host.to_ascii_lowercase();
            if lower != "127.0.0.1" && lower != "localhost" {
                return Err(format!(
                    "Refusing non-loopback host {raw_host}; only 127.0.0.1, [::1], and localhost are allowed"
                )
                .into());
            }
            let port = parse_optional_port(port_tail)?;
            (lower, port)
        };
        let raw = format!("http://{host}:{port}{path}");
        Ok(Self {
            raw,
            host,
            port,
            path: path.to_owned(),
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }

    /// Resolve this endpoint to socket addresses and refuse if ANY returned
    /// address is not loopback.
    pub fn resolve_loopback(&self) -> Result<Vec<SocketAddr>> {
        let addrs: Vec<SocketAddr> = match self.host.as_str() {
            "127.0.0.1" => vec![SocketAddr::new(IpAddr::from([127, 0, 0, 1]), self.port)],
            "[::1]" => vec![SocketAddr::new(
                IpAddr::from([0, 0, 0, 0, 0, 0, 0, 1]),
                self.port,
            )],
            "localhost" => {
                let resolved: Vec<SocketAddr> =
                    ("localhost", self.port).to_socket_addrs()?.collect();
                if resolved.is_empty() {
                    return Err("localhost resolved to no addresses".into());
                }
                for addr in &resolved {
                    if !addr.ip().is_loopback() {
                        return Err(format!(
                            "Refusing localhost resolution to non-loopback address {}",
                            addr.ip()
                        )
                        .into());
                    }
                }
                resolved
            }
            other => return Err(format!("Refusing non-loopback host {other}").into()),
        };
        Ok(addrs)
    }
}

fn parse_optional_port(tail: &str) -> Result<u16> {
    if tail.is_empty() {
        return Ok(80);
    }
    let Some(digits) = tail.strip_prefix(':') else {
        return Err(format!("Invalid authority suffix {tail}").into());
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("Invalid port {digits}").into());
    }
    let port: u16 = digits
        .parse()
        .map_err(|_| format!("Port out of range: {digits}"))?;
    if port == 0 {
        return Err("Port must be in 1..=65535".into());
    }
    Ok(port)
}

impl TryFrom<String> for LocalEndpoint {
    type Error = String;

    fn try_from(value: String) -> std::result::Result<Self, Self::Error> {
        Self::parse(&value).map_err(|err| err.to_string())
    }
}

impl From<LocalEndpoint> for String {
    fn from(value: LocalEndpoint) -> Self {
        value.raw
    }
}

/// Configuration for calling a user-approved local loopback model server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalModelConfig {
    pub endpoint: LocalEndpoint,
    pub backend: LocalBackend,
    pub model: String,
    pub timeout_ms: u64,
    pub max_response_bytes: usize,
    /// Must be explicitly `true` before any loopback connection is opened.
    pub user_approved_local_server: bool,
}

impl LocalModelConfig {
    pub fn validate(&self) -> Result<()> {
        if !self.user_approved_local_server {
            return Err("Local model calls require explicit user opt-in".into());
        }
        if self.model.trim().is_empty()
            || self.model.len() > 128
            || self.model.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            return Err("Local model name must be 1..=128 printable bytes".into());
        }
        if self.timeout_ms == 0 || self.timeout_ms > HARD_MAX_TIMEOUT_MS {
            return Err(format!("timeout_ms must be in 1..={HARD_MAX_TIMEOUT_MS}").into());
        }
        if self.max_response_bytes == 0 || self.max_response_bytes > HARD_MAX_RESPONSE_BYTES {
            return Err(
                format!("max_response_bytes must be in 1..={HARD_MAX_RESPONSE_BYTES}").into(),
            );
        }
        Ok(())
    }

    /// Standard 2-second timeout preset matching #171 live choice budgets.
    pub fn for_live_choice(endpoint: LocalEndpoint, backend: LocalBackend, model: String) -> Self {
        Self {
            endpoint,
            backend,
            model,
            timeout_ms: MAX_REPLY_LATENCY_MS,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            user_approved_local_server: true,
        }
    }
}

/// Perform a bounded HTTP/1.1 JSON POST strictly to a loopback endpoint.
pub fn post_json_loopback(config: &LocalModelConfig, body_json: &[u8]) -> Result<Vec<u8>> {
    config.validate()?;
    let addrs = config.endpoint.resolve_loopback()?;
    let deadline = Instant::now() + Duration::from_millis(config.timeout_ms);
    let mut last_err = None;
    let mut stream = None;
    for addr in addrs {
        let remaining = remaining_budget(deadline)?;
        match TcpStream::connect_timeout(&addr, remaining) {
            Ok(connected) => {
                stream = Some(connected);
                break;
            }
            Err(err) => last_err = Some(err),
        }
    }
    let mut stream = stream.ok_or_else(|| {
        format!(
            "Failed to connect to local model at {}: {}",
            config.endpoint.as_str(),
            last_err
                .map(|err| err.to_string())
                .unwrap_or_else(|| "no loopback address accepted".into())
        )
    })?;
    let host_header = format!("{}:{}", config.endpoint.host(), config.endpoint.port());
    let request_head = format!(
        "POST {} HTTP/1.1\r\nHost: {host_header}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        config.endpoint.path(),
        body_json.len()
    );
    stream.set_write_timeout(Some(remaining_budget(deadline)?))?;
    stream
        .write_all(request_head.as_bytes())
        .and_then(|()| stream.write_all(body_json))
        .and_then(|()| stream.flush())
        .map_err(map_io_timeout)?;

    read_bounded_http_response(&mut stream, deadline, config.max_response_bytes)
}

fn map_io_timeout(err: std::io::Error) -> Box<dyn std::error::Error + Send + Sync> {
    if matches!(
        err.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    ) {
        "Local model request timed out".into()
    } else {
        Box::new(err)
    }
}

fn remaining_budget(deadline: Instant) -> Result<Duration> {
    let now = Instant::now();
    if now >= deadline {
        return Err("Local model request timed out".into());
    }
    Ok(deadline.duration_since(now))
}

fn read_bounded_http_response(
    stream: &mut TcpStream,
    deadline: Instant,
    max_body_bytes: usize,
) -> Result<Vec<u8>> {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = find_header_end(&raw) {
            break pos;
        }
        if raw.len() >= MAX_HEADER_BYTES {
            return Err("Local model HTTP headers exceeded size limit".into());
        }
        stream.set_read_timeout(Some(remaining_budget(deadline)?))?;
        let read = stream.read(&mut chunk).map_err(map_io_timeout)?;
        if read == 0 {
            return Err("Local model closed connection before finishing HTTP headers".into());
        }
        raw.extend_from_slice(&chunk[..read]);
    };

    let header_bytes = &raw[..header_end];
    let initial_body = &raw[header_end + 4..];
    let header_text =
        std::str::from_utf8(header_bytes).map_err(|_| "Invalid UTF-8 in HTTP headers")?;
    let mut lines = header_text.split("\r\n");
    let status_line = lines
        .next()
        .ok_or("Missing HTTP status line from local model")?;
    let status_code = parse_status_code(status_line)?;
    if !(200..=299).contains(&status_code) {
        return Err(format!("Local model returned HTTP {status_code}").into());
    }

    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return Err("Malformed HTTP header line from local model".into());
        };
        let key = name.trim().to_ascii_lowercase();
        let val = value.trim();
        if key == "content-length" {
            let parsed: usize = val
                .parse()
                .map_err(|_| format!("Invalid Content-Length header: {val}"))?;
            if let Some(prev) = content_length
                && prev != parsed
            {
                return Err("Conflicting Content-Length headers from local model".into());
            }
            content_length = Some(parsed);
        } else if key == "transfer-encoding" {
            if val.to_ascii_lowercase().contains("chunked") {
                is_chunked = true;
            } else {
                return Err(format!("Unsupported Transfer-Encoding: {val}").into());
            }
        }
    }
    if is_chunked && content_length.is_some() {
        return Err("Local model sent both Transfer-Encoding and Content-Length".into());
    }

    if let Some(expected) = content_length {
        if expected > max_body_bytes {
            return Err(format!(
                "Local model response ({expected} bytes) exceeded cap ({max_body_bytes} bytes)"
            )
            .into());
        }
        if initial_body.len() > expected {
            return Err("Local model sent more bytes than Content-Length".into());
        }
        let mut body = Vec::with_capacity(expected);
        body.extend_from_slice(initial_body);
        while body.len() < expected {
            let want = (expected - body.len()).min(chunk.len());
            stream.set_read_timeout(Some(remaining_budget(deadline)?))?;
            let read = stream.read(&mut chunk[..want]).map_err(map_io_timeout)?;
            if read == 0 {
                return Err("Local model truncated Content-Length body".into());
            }
            body.extend_from_slice(&chunk[..read]);
        }
        Ok(body)
    } else if is_chunked {
        let mut wire = initial_body.to_vec();
        let max_wire = max_body_bytes
            .saturating_add(max_body_bytes / 16)
            .saturating_add(MAX_HEADER_BYTES);
        loop {
            match try_decode_chunked(&wire, max_body_bytes)? {
                Some(decoded) => return Ok(decoded),
                None => {
                    if wire.len() >= max_wire {
                        return Err("Chunked local model response exceeded size limit".into());
                    }
                    stream.set_read_timeout(Some(remaining_budget(deadline)?))?;
                    let read = stream.read(&mut chunk).map_err(map_io_timeout)?;
                    if read == 0 {
                        return Err("Local model truncated chunked response body".into());
                    }
                    wire.extend_from_slice(&chunk[..read]);
                }
            }
        }
    } else {
        if initial_body.len() > max_body_bytes {
            return Err(
                format!("Local model response exceeded cap ({max_body_bytes} bytes)").into(),
            );
        }
        let mut body = initial_body.to_vec();
        loop {
            stream.set_read_timeout(Some(remaining_budget(deadline)?))?;
            let read = stream.read(&mut chunk).map_err(map_io_timeout)?;
            if read == 0 {
                break;
            }
            if body.len().saturating_add(read) > max_body_bytes {
                return Err(
                    format!("Local model response exceeded cap ({max_body_bytes} bytes)").into(),
                );
            }
            body.extend_from_slice(&chunk[..read]);
        }
        Ok(body)
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn parse_status_code(status_line: &str) -> Result<u16> {
    let mut parts = status_line.split_whitespace();
    let version = parts
        .next()
        .ok_or("Empty HTTP status line from local model")?;
    if !version.starts_with("HTTP/1.") {
        return Err(format!("Unsupported HTTP response version: {version}").into());
    }
    let code_str = parts
        .next()
        .ok_or("Missing HTTP status code from local model")?;
    code_str
        .parse::<u16>()
        .map_err(|_| format!("Invalid HTTP status code: {code_str}").into())
}

fn try_decode_chunked(wire: &[u8], max_body_bytes: usize) -> Result<Option<Vec<u8>>> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    loop {
        let Some(rel_end) = wire[cursor..].windows(2).position(|w| w == b"\r\n") else {
            return Ok(None);
        };
        let line_bytes = &wire[cursor..cursor + rel_end];
        let line = std::str::from_utf8(line_bytes)
            .map_err(|_| "Invalid UTF-8 in chunked transfer length")?;
        let hex = line.split(';').next().unwrap_or("").trim();
        let size =
            usize::from_str_radix(hex, 16).map_err(|_| format!("Invalid chunk length {hex}"))?;
        cursor += rel_end + 2;
        if size == 0 {
            // Require terminating CRLF (or trailers ending in CRLFCRLF).
            if wire[cursor..].starts_with(b"\r\n") {
                return Ok(Some(out));
            }
            if wire[cursor..].windows(4).any(|w| w == b"\r\n\r\n") {
                return Ok(Some(out));
            }
            return Ok(None);
        }
        if out.len().saturating_add(size) > max_body_bytes {
            return Err(format!(
                "Chunked local model response exceeded cap ({max_body_bytes} bytes)"
            )
            .into());
        }
        let needed = cursor
            .checked_add(size)
            .and_then(|n| n.checked_add(2))
            .ok_or("Chunk size overflow")?;
        if wire.len() < needed {
            return Ok(None);
        }
        out.extend_from_slice(&wire[cursor..cursor + size]);
        if &wire[cursor + size..cursor + size + 2] != b"\r\n" {
            return Err("Missing CRLF after chunk payload".into());
        }
        cursor += size + 2;
    }
}

#[derive(Serialize)]
struct OllamaRequest<'a> {
    model: &'a str,
    prompt: &'a str,
    format: &'static str,
    stream: bool,
}

#[derive(Deserialize)]
struct OllamaResponse {
    response: String,
}

#[derive(Serialize)]
struct LlamaCppRequest<'a> {
    prompt: &'a str,
    n_predict: u32,
    temperature: f32,
    stream: bool,
}

#[derive(Deserialize)]
struct LlamaCppResponse {
    content: String,
}

/// Send one bounded JSON prompt to the configured local backend and return its
/// raw text payload (`response` for Ollama, `content` for llama.cpp).
pub fn query_local_text(config: &LocalModelConfig, prompt: &str) -> Result<String> {
    let request_bytes = match config.backend {
        LocalBackend::OllamaGenerate => serde_json::to_vec(&OllamaRequest {
            model: &config.model,
            prompt,
            format: "json",
            stream: false,
        })?,
        LocalBackend::LlamaCppCompletion => serde_json::to_vec(&LlamaCppRequest {
            prompt,
            n_predict: 512,
            temperature: 0.0,
            stream: false,
        })?,
    };
    let response_bytes = post_json_loopback(config, &request_bytes)?;
    match config.backend {
        LocalBackend::OllamaGenerate => {
            let parsed: OllamaResponse = serde_json::from_slice(&response_bytes)?;
            Ok(parsed.response)
        }
        LocalBackend::LlamaCppCompletion => {
            let parsed: LlamaCppResponse = serde_json::from_slice(&response_bytes)?;
            Ok(parsed.content)
        }
    }
}

/// Validate a `Say` commentary string produced from app-supplied facts.
/// Commentary never presses buttons or changes game state.
pub fn validate_say_commentary(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Commentary must not be empty".into());
    }
    if trimmed.chars().count() > MAX_SAY_CHARS {
        return Err(format!("Commentary exceeded {MAX_SAY_CHARS} characters").into());
    }
    if trimmed.chars().any(|c| c.is_control() && c != '\n') {
        return Err("Commentary must not contain control characters".into());
    }
    Ok(trimmed.to_owned())
}

/// Strict JSON payload expected from a local model during `Choose` mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillChoiceProposal {
    pub decision_id: String,
    pub option_index: usize,
    pub rationale: String,
}

/// Validate a model's JSON choice against `record` and convert it into a
/// legal `eval::ChoiceReply`. Never invents skills or accepts empty rationale.
pub fn parse_choice_proposal(
    raw_json: &str,
    record: &DecisionRecord,
    latency_ms: u64,
) -> Result<ChoiceReply> {
    let proposal: SkillChoiceProposal = serde_json::from_str(raw_json)?;
    if proposal.decision_id != record.id {
        return Err(format!(
            "Model reply decision_id {} does not match {}",
            proposal.decision_id, record.id
        )
        .into());
    }
    let rationale = proposal.rationale.trim();
    if rationale.is_empty() || rationale.chars().count() > MAX_RATIONALE_CHARS {
        return Err(format!("Rationale must be 1..={MAX_RATIONALE_CHARS} characters").into());
    }
    if rationale.chars().any(|c| c.is_control()) {
        return Err("Rationale must not contain control characters".into());
    }
    let Some(option) = record.options.get(proposal.option_index) else {
        return Err(format!(
            "Model chose out-of-range option {} (offered {})",
            proposal.option_index,
            record.options.len()
        )
        .into());
    };
    Ok(ChoiceReply {
        decision_id: record.id.clone(),
        option_index: proposal.option_index,
        skill: option.skill.clone(),
        rationale: rationale.to_owned(),
        latency_ms,
    })
}

/// Format a player-facing `Choose` prompt listing only legal offered skills.
pub fn build_choice_prompt(record: &DecisionRecord, menu: Option<&SkillMenu>) -> String {
    let mut prompt = format!(
        "Decision id: {}\nState: {}\nChoose exactly one legal option index and reply as JSON {{\"decision_id\":\"{}\",\"option_index\":N,\"rationale\":\"short reason\"}}.\nOptions:\n",
        record.id, record.state_summary, record.id
    );
    for option in &record.options {
        let label = menu
            .and_then(|m| m.offered.get(option.option_index))
            .map(|o| o.why_now.as_str())
            .unwrap_or("");
        if label.is_empty() {
            prompt.push_str(&format!(
                "- {}: {}\n",
                option.option_index,
                option.skill.name()
            ));
        } else {
            prompt.push_str(&format!(
                "- {}: {} ({label})\n",
                option.option_index,
                option.skill.name()
            ));
        }
    }
    prompt
}

/// Result of attempting a live local-model choice with automatic script fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalChoiceOutcome {
    pub resolved: ResolvedChoice,
    pub reply: Option<ChoiceReply>,
    pub latency_ms: u64,
    pub error: Option<String>,
}

/// Ask a user-approved local loopback model for one legal skill choice.
/// Always falls back to `record.script_option` on permission denial, timeout,
/// transport failure, invalid JSON, or illegal option.
pub fn choose_skill_or_script(
    permission: ModelPermission,
    config: &LocalModelConfig,
    record: &DecisionRecord,
    menu: Option<&SkillMenu>,
) -> LocalChoiceOutcome {
    let fallback = |reason, error: String, latency_ms| LocalChoiceOutcome {
        resolved: ResolvedChoice {
            chosen_option: record.script_option,
            used_fallback: true,
            fallback_reason: Some(reason),
        },
        reply: None,
        latency_ms,
        error: Some(error),
    };
    if permission != ModelPermission::Choose {
        return fallback(
            FallbackReason::IllegalChoice,
            format!("Model permission {permission:?} does not permit live choice"),
            0,
        );
    }
    let started = Instant::now();
    let prompt = build_choice_prompt(record, menu);
    let raw = match query_local_text(config, &prompt) {
        Ok(text) => text,
        Err(err) => {
            let latency_ms = started.elapsed().as_millis() as u64;
            let reason = if latency_ms > config.timeout_ms
                || err.to_string().to_ascii_lowercase().contains("timed out")
            {
                FallbackReason::LateReply
            } else {
                FallbackReason::MissingReply
            };
            return fallback(reason, err.to_string(), latency_ms);
        }
    };
    let latency_ms = started.elapsed().as_millis() as u64;
    match parse_choice_proposal(&raw, record, latency_ms) {
        Ok(reply) => {
            let resolved = resolve_reply(record, Some(&reply), config.timeout_ms);
            let error = resolved
                .fallback_reason
                .map(|r| format!("Reply fell back to script: {r:?}"));
            LocalChoiceOutcome {
                resolved,
                reply: Some(reply),
                latency_ms,
                error,
            }
        }
        Err(err) => fallback(FallbackReason::IllegalChoice, err.to_string(), latency_ms),
    }
}

/// Checked team and pacing settings writable by a player, sweep, or model (#170).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamPlan {
    pub preferred_lead_slot: Option<usize>,
    pub target_level_lead: u8,
    pub train_before_gym_margin: i8,
    pub heal_at_hp_pct: u8,
    pub reserve_money_floor: u32,
    pub allow_switch_on_wall: bool,
    pub conserve_pp_below_pct: u8,
}

impl TeamPlan {
    pub fn validate(&self) -> Result<()> {
        if let Some(slot) = self.preferred_lead_slot
            && slot >= 6
        {
            return Err(format!("preferred_lead_slot {slot} must be in 0..6").into());
        }
        if !(1..=100).contains(&self.target_level_lead) {
            return Err(format!(
                "target_level_lead {} must be in 1..=100",
                self.target_level_lead
            )
            .into());
        }
        if !(-10..=20).contains(&self.train_before_gym_margin) {
            return Err(format!(
                "train_before_gym_margin {} must be in -10..=20",
                self.train_before_gym_margin
            )
            .into());
        }
        if !(10..=95).contains(&self.heal_at_hp_pct) {
            return Err(
                format!("heal_at_hp_pct {} must be in 10..=95", self.heal_at_hp_pct).into(),
            );
        }
        if self.reserve_money_floor > 999_999 {
            return Err("reserve_money_floor must be <= 999999".into());
        }
        if self.conserve_pp_below_pct > 50 {
            return Err("conserve_pp_below_pct must be in 0..=50".into());
        }
        Ok(())
    }
}

/// Validate bounds on a `BattlePlan` proposed by a model, sweep, or player.
pub fn validate_battle_plan(plan: &BattlePlan) -> Result<()> {
    if plan.max_accuracy_drops > 6 {
        return Err(format!(
            "max_accuracy_drops {} exceeds Pokémon accuracy stage cap (6)",
            plan.max_accuracy_drops
        )
        .into());
    }
    if plan.setup_min_turns > 20 {
        return Err(format!("setup_min_turns {} must be in 0..=20", plan.setup_min_turns).into());
    }
    Ok(())
}

/// Checked combined battle + team plan proposal sharing the exact schema
/// written by a human, random sweep, or local model (#170).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanProposal {
    pub name: String,
    pub rationale: String,
    pub battle_plan: BattlePlan,
    pub team_plan: TeamPlan,
}

impl PlanProposal {
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty()
            || self.name.chars().count() > 80
            || self.name.chars().any(|c| c.is_control())
        {
            return Err("PlanProposal name must be 1..=80 printable characters".into());
        }
        if self.rationale.trim().is_empty()
            || self.rationale.chars().count() > 500
            || self.rationale.chars().any(|c| c.is_control())
        {
            return Err("PlanProposal rationale must be 1..=500 printable characters".into());
        }
        validate_battle_plan(&self.battle_plan)?;
        self.team_plan.validate()?;
        Ok(())
    }
}

/// Parse and validate a `PlanProposal` JSON string (refuses unknown fields).
pub fn parse_plan_proposal(raw_json: &str) -> Result<PlanProposal> {
    let proposal: PlanProposal = serde_json::from_str(raw_json)?;
    proposal.validate()?;
    Ok(proposal)
}

/// Read and validate a `PlanProposal` JSON file without following symlinks.
pub fn read_plan_proposal(path: &Path) -> Result<PlanProposal> {
    let proposal: PlanProposal = read_json(path, MAX_PLAN_PROPOSAL_BYTES, "plan proposal")?;
    proposal.validate()?;
    Ok(proposal)
}

/// Validate and write a `PlanProposal` JSON file without following symlinks.
pub fn write_plan_proposal(path: &Path, proposal: &PlanProposal) -> Result<()> {
    proposal.validate()?;
    let bytes = serde_json::to_vec_pretty(proposal)?;
    write_no_follow(path, &bytes)
}

/// Deterministic SplitMix64 generator for reproducible random-sweep baselines.
struct SweepRng(u64);

impl SweepRng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn bool(&mut self) -> bool {
        self.next_u64() & 1 == 1
    }

    fn range_u64(&mut self, low: u64, high_inclusive: u64) -> u64 {
        low + (self.next_u64() % (high_inclusive - low + 1))
    }
}

/// Generate `count` bounded random-sweep `PlanProposal` values sharing the
/// exact schema validated for model proposals (#170).
pub fn random_sweep_plans(count: usize, seed: u64) -> Vec<PlanProposal> {
    let mut rng = SweepRng(seed);
    let mut plans = Vec::with_capacity(count);
    for idx in 0..count {
        let move_policy = if rng.bool() {
            crate::routine::MovePolicy::ExpectedDamage
        } else {
            crate::routine::MovePolicy::LegacyTypeOnly
        };
        let max_accuracy_drops = rng.range_u64(0, 4) as u8;
        let setup_min_turns = if max_accuracy_drops == 0 {
            0
        } else {
            rng.range_u64(1, 8) as u8
        };
        let switch_on_wall = rng.bool();
        let proposal = PlanProposal {
            name: format!("sweep-{seed}-{idx}"),
            rationale: "Deterministic random sweep baseline".into(),
            battle_plan: BattlePlan {
                move_policy,
                max_accuracy_drops,
                setup_min_turns,
                use_cures: rng.bool(),
                use_heals: rng.bool(),
                switch_on_wall,
                learn_better_moves: rng.bool(),
            },
            team_plan: TeamPlan {
                preferred_lead_slot: None,
                target_level_lead: rng.range_u64(12, 30) as u8,
                train_before_gym_margin: rng.range_u64(0, 10) as i8 - 2,
                heal_at_hp_pct: rng.range_u64(25, 70) as u8,
                reserve_money_floor: (rng.range_u64(0, 20) * 100) as u32,
                allow_switch_on_wall: switch_on_wall,
                conserve_pp_below_pct: rng.range_u64(0, 30) as u8,
            },
        };
        plans.push(proposal);
    }
    plans
}

/// Measured held-out playout summary for one checked `PlanProposal`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanPlayResult {
    pub proposal: PlanProposal,
    pub trials: u32,
    pub wins: u32,
}

impl PlanPlayResult {
    pub fn score_bps(&self) -> Result<i64> {
        if self.trials == 0 || self.wins > self.trials {
            return Err("PlanPlayResult has invalid wins/trials".into());
        }
        Ok(
            ((u64::from(self.wins) * 10_000 + u64::from(self.trials) / 2) / u64::from(self.trials))
                .min(10_000) as i64,
        )
    }
}

/// Decision for #170: play decides whether model plans beat the random sweep.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanPromotionVerdict {
    /// Model's best checked plan beat the sweep's best plan by at least the
    /// required margin across held-out trials.
    PromoteModel,
    /// Model did not beat the sweep by the required margin; keep the sweep.
    KeepSweep,
    /// Too few plans or held-out trials were run to judge.
    InsufficientData { reason: String },
    /// One or more model proposals failed schema or bounds validation.
    Rejected { reason: String },
}

/// Comparison result between model-proposed plans and random-sweep plans (#170).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanComparisonReport {
    pub model_plans: usize,
    pub sweep_plans: usize,
    pub best_model_score_points: f64,
    pub best_sweep_score_points: f64,
    pub gain_over_sweep_points: f64,
    pub verdict: PlanPromotionVerdict,
}

/// Judge model-proposed plans against random-sweep plans on held-out
/// checkpoints (#170 defaults: 8 plans/side, >= 300 tries/side, +10 pts).
pub fn judge_plan_series(
    model_results: &[PlanPlayResult],
    sweep_results: &[PlanPlayResult],
    min_plans_per_side: usize,
    min_trials_per_side: u32,
    margin_points: f64,
) -> Result<PlanComparisonReport> {
    if !margin_points.is_finite() || margin_points < 0.0 {
        return Err("margin_points must be finite and non-negative".into());
    }
    if model_results.len() < min_plans_per_side || sweep_results.len() < min_plans_per_side {
        return Ok(PlanComparisonReport {
            model_plans: model_results.len(),
            sweep_plans: sweep_results.len(),
            best_model_score_points: 0.0,
            best_sweep_score_points: 0.0,
            gain_over_sweep_points: 0.0,
            verdict: PlanPromotionVerdict::InsufficientData {
                reason: format!(
                    "Need at least {min_plans_per_side} plans per side (got model={}, sweep={})",
                    model_results.len(),
                    sweep_results.len()
                ),
            },
        });
    }
    let mut best_model_bps = 0i64;
    let mut model_trials = 0u64;
    for res in model_results {
        if let Err(err) = res.proposal.validate() {
            return Ok(PlanComparisonReport {
                model_plans: model_results.len(),
                sweep_plans: sweep_results.len(),
                best_model_score_points: 0.0,
                best_sweep_score_points: 0.0,
                gain_over_sweep_points: 0.0,
                verdict: PlanPromotionVerdict::Rejected {
                    reason: format!("Invalid model proposal {}: {err}", res.proposal.name),
                },
            });
        }
        model_trials += u64::from(res.trials);
        best_model_bps = best_model_bps.max(res.score_bps()?);
    }
    let mut best_sweep_bps = 0i64;
    let mut sweep_trials = 0u64;
    for res in sweep_results {
        res.proposal.validate()?;
        sweep_trials += u64::from(res.trials);
        best_sweep_bps = best_sweep_bps.max(res.score_bps()?);
    }
    if model_trials < u64::from(min_trials_per_side)
        || sweep_trials < u64::from(min_trials_per_side)
    {
        return Ok(PlanComparisonReport {
            model_plans: model_results.len(),
            sweep_plans: sweep_results.len(),
            best_model_score_points: best_model_bps as f64 / 100.0,
            best_sweep_score_points: best_sweep_bps as f64 / 100.0,
            gain_over_sweep_points: (best_model_bps - best_sweep_bps) as f64 / 100.0,
            verdict: PlanPromotionVerdict::InsufficientData {
                reason: format!(
                    "Need at least {min_trials_per_side} trials per side (got model={model_trials}, sweep={sweep_trials})"
                ),
            },
        });
    }
    let gain_bps = best_model_bps - best_sweep_bps;
    let gain_points = gain_bps as f64 / 100.0;
    let margin_bps = (margin_points * 100.0).round() as i64;
    let verdict = if gain_bps >= margin_bps {
        PlanPromotionVerdict::PromoteModel
    } else {
        PlanPromotionVerdict::KeepSweep
    };
    Ok(PlanComparisonReport {
        model_plans: model_results.len(),
        sweep_plans: sweep_results.len(),
        best_model_score_points: best_model_bps as f64 / 100.0,
        best_sweep_score_points: best_sweep_bps as f64 / 100.0,
        gain_over_sweep_points: gain_points,
        verdict,
    })
}

/// One measured timing run comparing 12 workers alone vs beside a local model (#169).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelTimingRun {
    pub worker_count: usize,
    pub workers_alone_fps: f64,
    pub workers_beside_model_fps: f64,
    pub plan_latency_ms: u64,
    pub thermal_minutes_elapsed: u32,
}

impl ModelTimingRun {
    pub fn validate(&self) -> Result<()> {
        if self.worker_count == 0 {
            return Err("ModelTimingRun worker_count must be > 0".into());
        }
        if !self.workers_alone_fps.is_finite() || self.workers_alone_fps <= 0.0 {
            return Err("workers_alone_fps must be finite and > 0".into());
        }
        if !self.workers_beside_model_fps.is_finite() || self.workers_beside_model_fps < 0.0 {
            return Err("workers_beside_model_fps must be finite and >= 0".into());
        }
        Ok(())
    }

    pub fn slowdown_pct(&self) -> f64 {
        ((self.workers_alone_fps - self.workers_beside_model_fps) * 100.0 / self.workers_alone_fps)
            .max(0.0)
    }
}

/// Placement guidance derived from #169 worker-slowdown measurements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRunPlacement {
    /// Workers lost <= 10 percent; model may run beside active workers.
    LiveBesideWorkers,
    /// Workers lost > 10 percent; run the model only between batches.
    BetweenBatchesOnly,
    /// Fewer than `required_runs` paired runs recorded.
    InsufficientSamples,
}

/// Aggregated latency and worker-slowdown report for #169.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelBudgetReport {
    pub model: String,
    pub runs: usize,
    pub mean_slowdown_pct: f64,
    pub max_slowdown_pct: f64,
    pub p50_latency_ms: u64,
    pub p95_latency_ms: u64,
    pub max_latency_ms: u64,
    pub within_2s_pct: f64,
    pub can_choose_live_within_2s: bool,
    pub placement: ModelRunPlacement,
}

/// Aggregate paired worker-alone vs worker-plus-model runs (#169).
pub fn evaluate_model_budget(
    model: &str,
    runs: &[ModelTimingRun],
    required_runs: usize,
) -> Result<ModelBudgetReport> {
    if model.trim().is_empty() {
        return Err("Model label must not be empty".into());
    }
    for run in runs {
        run.validate()?;
    }
    if runs.is_empty() {
        return Ok(ModelBudgetReport {
            model: model.to_owned(),
            runs: 0,
            mean_slowdown_pct: 0.0,
            max_slowdown_pct: 0.0,
            p50_latency_ms: 0,
            p95_latency_ms: 0,
            max_latency_ms: 0,
            within_2s_pct: 0.0,
            can_choose_live_within_2s: false,
            placement: ModelRunPlacement::InsufficientSamples,
        });
    }
    let slowdowns: Vec<f64> = runs.iter().map(ModelTimingRun::slowdown_pct).collect();
    let mean_slowdown_pct = slowdowns.iter().sum::<f64>() / slowdowns.len() as f64;
    let max_slowdown_pct = slowdowns.iter().copied().fold(0.0_f64, f64::max);

    let mut latencies: Vec<u64> = runs.iter().map(|r| r.plan_latency_ms).collect();
    latencies.sort_unstable();
    let p50_latency_ms = percentile_nearest_rank(&latencies, 50);
    let p95_latency_ms = percentile_nearest_rank(&latencies, 95);
    let max_latency_ms = *latencies.last().unwrap_or(&0);
    let within_2s = latencies
        .iter()
        .filter(|&&ms| ms <= MAX_REPLY_LATENCY_MS)
        .count();
    let within_2s_pct = within_2s as f64 * 100.0 / latencies.len() as f64;

    let placement = if runs.len() < required_runs {
        ModelRunPlacement::InsufficientSamples
    } else if mean_slowdown_pct > MAX_WORKER_SLOWDOWN_PCT {
        ModelRunPlacement::BetweenBatchesOnly
    } else {
        ModelRunPlacement::LiveBesideWorkers
    };
    let can_choose_live_within_2s =
        runs.len() >= required_runs && within_2s_pct >= MIN_WITHIN_LATENCY_PCT;
    Ok(ModelBudgetReport {
        model: model.to_owned(),
        runs: runs.len(),
        mean_slowdown_pct,
        max_slowdown_pct,
        p50_latency_ms,
        p95_latency_ms,
        max_latency_ms,
        within_2s_pct,
        can_choose_live_within_2s,
        placement,
    })
}

fn percentile_nearest_rank(sorted: &[u64], pct: usize) -> u64 {
    let rank = (sorted.len() * pct).div_ceil(100);
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        eval::{OptionOutcome, Split},
        routine::MovePolicy,
        skill::Skill,
    };
    use std::{net::TcpListener, thread};

    fn sample_decision() -> DecisionRecord {
        DecisionRecord {
            id: "azalea-0".into(),
            run_id: "run-0".into(),
            starter: "cyndaquil".into(),
            frame: 42_000,
            state_summary: "Azalea Town before rival".into(),
            split: Split::Sealed,
            script_option: 0,
            options: vec![
                OptionOutcome::from_clean_win_rate(0, Skill::Heal, 10, 8, 2, 1000).unwrap(),
                OptionOutcome::from_clean_win_rate(1, Skill::Save, 10, 5, 5, 800).unwrap(),
            ],
        }
    }

    fn spawn_mock_http(
        response_bytes: Vec<u8>,
        delay_ms: u64,
    ) -> (LocalEndpoint, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let endpoint =
            LocalEndpoint::parse(&format!("http://127.0.0.1:{}/api/generate", addr.port()))
                .unwrap();
        let handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut req = Vec::new();
                let mut chunk = [0u8; 2048];
                let header_end = loop {
                    if let Some(pos) = find_header_end(&req) {
                        break Some(pos);
                    }
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break None,
                        Ok(n) => {
                            req.extend_from_slice(&chunk[..n]);
                            if req.len() >= MAX_HEADER_BYTES {
                                break None;
                            }
                        }
                    }
                };
                if let Some(pos) = header_end {
                    let expected = std::str::from_utf8(&req[..pos])
                        .ok()
                        .and_then(|head| {
                            head.split("\r\n").find_map(|line| {
                                let (k, v) = line.split_once(':')?;
                                k.trim()
                                    .eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                        })
                        .unwrap_or(0);
                    let target = pos + 4 + expected.min(MAX_HEADER_BYTES);
                    while req.len() < target {
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => req.extend_from_slice(&chunk[..n]),
                        }
                    }
                }
                if delay_ms > 0 {
                    thread::sleep(Duration::from_millis(delay_ms));
                }
                let _ = stream.write_all(&response_bytes);
                let _ = stream.flush();
                let _ = stream.shutdown(std::net::Shutdown::Write);
                // Drain until client closes so Windows sends FIN rather than RST.
                let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                while matches!(stream.read(&mut chunk), Ok(n) if n > 0) {}
            }
        });
        (endpoint, handle)
    }

    #[test]
    fn rejects_non_loopback_and_malformed_endpoints() {
        assert!(LocalEndpoint::parse("http://127.0.0.1:11434/api/generate").is_ok());
        assert!(LocalEndpoint::parse("http://[::1]:8080/completion").is_ok());
        assert!(LocalEndpoint::parse("http://localhost:11434").is_ok());
        assert!(LocalEndpoint::parse("http://LOCALHOST:11434/api/generate").is_ok());

        for bad in [
            "https://127.0.0.1:11434/api/generate",
            "http://example.com:11434/api/generate",
            "http://192.168.1.5:11434/api/generate",
            "http://0.0.0.0:11434/api/generate",
            "http://127.0.0.2:11434/api/generate",
            "http://2130706433:11434/api/generate",
            "http://[::]:11434/api/generate",
            "http://user:pass@127.0.0.1:11434/api/generate",
            "http://127.0.0.1:11434/api/generate?x=1",
            "http://127.0.0.1:0/api/generate",
            "http://127.0.0.1:/api/generate",
            "http://127.0.0.1:11434/bad\r\nHeader: x",
        ] {
            assert!(
                LocalEndpoint::parse(bad).is_err(),
                "expected endpoint rejection for {bad}"
            );
        }

        let endpoint = LocalEndpoint::parse("http://127.0.0.1:11434/api/generate").unwrap();
        let unapproved = LocalModelConfig {
            endpoint,
            backend: LocalBackend::OllamaGenerate,
            model: "gemma4:26b".into(),
            timeout_ms: 1_000,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            user_approved_local_server: false,
        };
        assert!(unapproved.validate().is_err());
    }

    #[test]
    fn loopback_mock_handles_valid_json_chunked_timeout_and_oversize() {
        let decision = sample_decision();

        // 1. Valid Content-Length JSON response -> legal ChoiceReply.
        let inner = r#"{"decision_id":"azalea-0","option_index":1,"rationale":"save before risk"}"#;
        let envelope = serde_json::json!({ "response": inner }).to_string();
        let http = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{envelope}",
            envelope.len()
        );
        let (endpoint, handle) = spawn_mock_http(http.into_bytes(), 0);
        let cfg = LocalModelConfig::for_live_choice(
            endpoint,
            LocalBackend::OllamaGenerate,
            "small-local".into(),
        );
        let outcome = choose_skill_or_script(ModelPermission::Choose, &cfg, &decision, None);
        handle.join().unwrap();
        assert!(!outcome.resolved.used_fallback);
        assert_eq!(outcome.resolved.chosen_option, 1);
        assert_eq!(outcome.reply.as_ref().unwrap().skill, Skill::Save);

        // Permission gate refuses live choice in Say/Propose modes.
        let denied = choose_skill_or_script(ModelPermission::Say, &cfg, &decision, None);
        assert!(denied.resolved.used_fallback);
        assert_eq!(denied.resolved.chosen_option, decision.script_option);

        // 2. Valid chunked llama.cpp response.
        let llama_body = serde_json::json!({ "content": inner }).to_string();
        let chunked = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{llama_body}\r\n0\r\n\r\n",
            llama_body.len()
        );
        let (endpoint, handle) = spawn_mock_http(chunked.into_bytes(), 0);
        let llama_cfg = LocalModelConfig::for_live_choice(
            endpoint,
            LocalBackend::LlamaCppCompletion,
            "local-gguf".into(),
        );
        let outcome = choose_skill_or_script(ModelPermission::Choose, &llama_cfg, &decision, None);
        handle.join().unwrap();
        assert!(!outcome.resolved.used_fallback);
        assert_eq!(outcome.resolved.chosen_option, 1);

        // 3. Timeout falls back cleanly to scripted choice.
        let (endpoint, handle) = spawn_mock_http(
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}".to_vec(),
            250,
        );
        let mut short_cfg = LocalModelConfig::for_live_choice(
            endpoint,
            LocalBackend::OllamaGenerate,
            "slow-local".into(),
        );
        short_cfg.timeout_ms = 50;
        let timed_out =
            choose_skill_or_script(ModelPermission::Choose, &short_cfg, &decision, None);
        handle.join().unwrap();
        assert!(timed_out.resolved.used_fallback);
        assert_eq!(timed_out.resolved.chosen_option, decision.script_option);
        assert_eq!(
            timed_out.resolved.fallback_reason,
            Some(FallbackReason::LateReply)
        );

        // 4. Oversized response is rejected before allocation and falls back.
        let big_http = b"HTTP/1.1 200 OK\r\nContent-Length: 999999\r\n\r\n".to_vec();
        let (endpoint, handle) = spawn_mock_http(big_http, 0);
        let mut capped_cfg = LocalModelConfig::for_live_choice(
            endpoint,
            LocalBackend::OllamaGenerate,
            "big-local".into(),
        );
        capped_cfg.max_response_bytes = 512;
        let oversized =
            choose_skill_or_script(ModelPermission::Choose, &capped_cfg, &decision, None);
        handle.join().unwrap();
        assert!(oversized.resolved.used_fallback);
        assert_eq!(oversized.resolved.chosen_option, decision.script_option);
        let err = oversized.error.unwrap();
        assert!(
            err.contains("exceeded cap"),
            "unexpected oversized error: {err}"
        );
    }

    #[test]
    fn illegal_skill_proposal_and_plan_validation_fail_closed() {
        let decision = sample_decision();
        assert!(
            parse_choice_proposal(
                r#"{"decision_id":"azalea-0","option_index":5,"rationale":"nope"}"#,
                &decision,
                100
            )
            .is_err()
        );
        assert!(
            parse_choice_proposal(
                r#"{"decision_id":"wrong","option_index":0,"rationale":"stale"}"#,
                &decision,
                100
            )
            .is_err()
        );
        assert!(
            parse_choice_proposal(
                r#"{"decision_id":"azalea-0","option_index":0,"rationale":"  "}"#,
                &decision,
                100
            )
            .is_err()
        );
        assert!(
            parse_choice_proposal(
                r#"{"decision_id":"azalea-0","option_index":0,"rationale":"x","buttons":["A"]}"#,
                &decision,
                100
            )
            .is_err()
        );
        assert!(validate_say_commentary("Lead is at full HP before Azalea rival.").is_ok());
        assert!(validate_say_commentary("   ").is_err());

        // Valid BattlePlan + TeamPlan round-trips through symlink-safe JSON file.
        let valid = PlanProposal {
            name: "safe-smokescreen".into(),
            rationale: "Two accuracy drops help Quilava against Croconaw".into(),
            battle_plan: BattlePlan {
                move_policy: MovePolicy::ExpectedDamage,
                max_accuracy_drops: 2,
                setup_min_turns: 4,
                use_cures: true,
                use_heals: false,
                switch_on_wall: true,
                learn_better_moves: false,
            },
            team_plan: TeamPlan {
                preferred_lead_slot: Some(0),
                target_level_lead: 22,
                train_before_gym_margin: 2,
                heal_at_hp_pct: 40,
                reserve_money_floor: 500,
                allow_switch_on_wall: true,
                conserve_pp_below_pct: 20,
            },
        };
        let scratch = crate::testkit::Scratch::new("local-plan");
        let path = scratch.0.join("plan.json");
        write_plan_proposal(&path, &valid).unwrap();
        assert_eq!(read_plan_proposal(&path).unwrap(), valid);

        // Out-of-bounds BattlePlan / TeamPlan and unknown fields are rejected.
        let mut bad_battle = valid.clone();
        bad_battle.battle_plan.max_accuracy_drops = 7;
        assert!(bad_battle.validate().is_err());
        let mut bad_team = valid.clone();
        bad_team.team_plan.preferred_lead_slot = Some(6);
        assert!(bad_team.validate().is_err());
        assert!(parse_plan_proposal(r#"{"name":"x","rationale":"y","extra":1}"#).is_err());
    }

    #[test]
    fn plan_promotion_gate_and_worker_budget_follow_issue_thresholds() {
        let sweep_proposals = random_sweep_plans(DEFAULT_PLANS_PER_SIDE, 99);
        for p in &sweep_proposals {
            p.validate().unwrap();
        }
        let sweep: Vec<PlanPlayResult> = sweep_proposals
            .iter()
            .map(|p| PlanPlayResult {
                proposal: p.clone(),
                trials: 40,
                wins: 20,
            })
            .collect();
        let make_model = |wins: u32| -> Vec<PlanPlayResult> {
            sweep_proposals
                .iter()
                .enumerate()
                .map(|(i, p)| PlanPlayResult {
                    proposal: PlanProposal {
                        name: format!("model-{i}"),
                        ..p.clone()
                    },
                    trials: 40,
                    wins: if i == 0 { wins } else { 20 },
                })
                .collect()
        };

        // 24/40 = 60% vs 20/40 = 50% (+10.0 pts exact) -> PromoteModel.
        let promoted = judge_plan_series(
            &make_model(24),
            &sweep,
            DEFAULT_PLANS_PER_SIDE,
            DEFAULT_MIN_TRIALS_PER_SIDE,
            PLAN_PROMOTION_MARGIN_POINTS,
        )
        .unwrap();
        assert_eq!(promoted.verdict, PlanPromotionVerdict::PromoteModel);

        // 23/40 = 57.5% vs 20/40 = 50% (+7.5 pts) -> KeepSweep.
        let keep = judge_plan_series(
            &make_model(23),
            &sweep,
            DEFAULT_PLANS_PER_SIDE,
            DEFAULT_MIN_TRIALS_PER_SIDE,
            PLAN_PROMOTION_MARGIN_POINTS,
        )
        .unwrap();
        assert_eq!(keep.verdict, PlanPromotionVerdict::KeepSweep);

        // Worker slowdown > 10% forces BetweenBatchesOnly (#169).
        let slow_runs: Vec<ModelTimingRun> = (0..DEFAULT_REQUIRED_RUNS)
            .map(|i| ModelTimingRun {
                worker_count: 12,
                workers_alone_fps: 1000.0,
                workers_beside_model_fps: 850.0,
                plan_latency_ms: 75_000,
                thermal_minutes_elapsed: (i as u32) * 6,
            })
            .collect();
        let slow = evaluate_model_budget("gemma4-26b", &slow_runs, DEFAULT_REQUIRED_RUNS).unwrap();
        assert_eq!(slow.placement, ModelRunPlacement::BetweenBatchesOnly);
        assert!(!slow.can_choose_live_within_2s);
        assert!((slow.mean_slowdown_pct - 15.0).abs() < 1e-6);

        // Worker slowdown <= 10% with fast replies allows live placement.
        let fast_runs: Vec<ModelTimingRun> = (0..DEFAULT_REQUIRED_RUNS)
            .map(|i| ModelTimingRun {
                worker_count: 12,
                workers_alone_fps: 1000.0,
                workers_beside_model_fps: 940.0,
                plan_latency_ms: 900,
                thermal_minutes_elapsed: (i as u32) * 6,
            })
            .collect();
        let fast = evaluate_model_budget("small-local", &fast_runs, DEFAULT_REQUIRED_RUNS).unwrap();
        assert_eq!(fast.placement, ModelRunPlacement::LiveBesideWorkers);
        assert!(fast.can_choose_live_within_2s);

        // Fewer than 5 runs -> InsufficientSamples.
        let short =
            evaluate_model_budget("small-local", &fast_runs[..3], DEFAULT_REQUIRED_RUNS).unwrap();
        assert_eq!(short.placement, ModelRunPlacement::InsufficientSamples);
    }

    #[test]
    #[ignore = "Optional pilot against a user-started local loopback model server"]
    fn local_endpoint_pilot_reports_honestly() {
        let Ok(url) = std::env::var("POKEBRUTE_LOCAL_MODEL_URL") else {
            println!("pilot skip: POKEBRUTE_LOCAL_MODEL_URL is not set (no local server started)");
            return;
        };
        let model = std::env::var("POKEBRUTE_LOCAL_MODEL_NAME")
            .unwrap_or_else(|_| "local-model".to_owned());
        let endpoint = LocalEndpoint::parse(&url).unwrap();
        let cfg = LocalModelConfig::for_live_choice(endpoint, LocalBackend::OllamaGenerate, model);
        let decision = sample_decision();
        let outcome = choose_skill_or_script(ModelPermission::Choose, &cfg, &decision, None);
        println!(
            "pilot endpoint={} used_fallback={} latency_ms={} error={:?}",
            cfg.endpoint.as_str(),
            outcome.resolved.used_fallback,
            outcome.latency_ms,
            outcome.error
        );
    }
}

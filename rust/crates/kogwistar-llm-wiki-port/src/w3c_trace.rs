//! W3C trace context with explicit span identity.
//!
//! The existing `x-trace-id` compatibility path keeps carrying a single
//! identifier. This module adds the full context so a trace id, the parent
//! span id, the trace flags and the tracestate survive the trip instead of
//! being collapsed into one string.
//!
//! This is the transport level context. It is deliberately separate from the
//! runtime trace context, which is the server installed identity of a run,
//! token and step and is never taken from caller state.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Maximum length the W3C specification allows for a tracestate header.
const TRACESTATE_MAX_LENGTH: usize = 512;

/// Errors raised while parsing a W3C trace context.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum W3cTraceContextError {
    /// The traceparent header does not have the four required fields.
    InvalidTraceparent,
    /// The traceparent version is not supported.
    UnsupportedVersion,
    /// The trace id is not 32 lowercase hexadecimal characters.
    InvalidTraceId,
    /// The span id is not 16 lowercase hexadecimal characters.
    InvalidSpanId,
    /// The trace flags byte is not two hexadecimal characters.
    InvalidTraceFlags,
    /// The tracestate header is malformed or too long.
    InvalidTracestate,
}

impl std::fmt::Display for W3cTraceContextError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::InvalidTraceparent => "traceparent must have four dash separated fields",
            Self::UnsupportedVersion => "traceparent version is not supported",
            Self::InvalidTraceId => "traceparent trace id must be 32 hexadecimal characters",
            Self::InvalidSpanId => "traceparent span id must be 16 hexadecimal characters",
            Self::InvalidTraceFlags => "traceparent trace flags must be two hexadecimal characters",
            Self::InvalidTracestate => "tracestate is malformed",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for W3cTraceContextError {}

/// An explicit W3C trace context.
///
/// `span_id` identifies the span this context belongs to. `parent_span_id` is
/// only set when the local code created a child span of a remote span.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct W3cTraceContext {
    /// 32 hexadecimal characters identifying the whole trace.
    pub trace_id: String,
    /// 16 hexadecimal characters identifying the current span.
    pub span_id: String,
    /// The parent of the current span, when the context describes a child.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_span_id: Option<String>,
    /// The W3C trace flags byte.
    pub trace_flags: u8,
    /// The opaque tracestate value, preserved verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracestate: Option<String>,
}

impl W3cTraceContext {
    /// Parse a `traceparent` header.
    ///
    /// The header identifies the remote span, so the parsed context carries
    /// that span as `span_id` and leaves `parent_span_id` empty until a child
    /// span is created.
    pub fn parse_traceparent(header: &str) -> Result<Self, W3cTraceContextError> {
        let parts: Vec<&str> = header.trim().split('-').collect();
        if parts.len() != 4 {
            return Err(W3cTraceContextError::InvalidTraceparent);
        }
        if parts[0] != "00" {
            return Err(W3cTraceContextError::UnsupportedVersion);
        }
        if !is_lower_hex(parts[1], 32) || is_all_zero(parts[1]) {
            return Err(W3cTraceContextError::InvalidTraceId);
        }
        if !is_lower_hex(parts[2], 16) || is_all_zero(parts[2]) {
            return Err(W3cTraceContextError::InvalidSpanId);
        }
        if parts[3].len() != 2 || !is_lower_hex(parts[3], 2) {
            return Err(W3cTraceContextError::InvalidTraceFlags);
        }
        let trace_flags = u8::from_str_radix(parts[3], 16)
            .map_err(|_| W3cTraceContextError::InvalidTraceFlags)?;
        Ok(Self {
            trace_id: parts[1].to_owned(),
            span_id: parts[2].to_owned(),
            parent_span_id: None,
            trace_flags,
            tracestate: None,
        })
    }

    /// Build a context from a traceparent and a tracestate header.
    pub fn parse_headers(
        traceparent: &str,
        tracestate: Option<&str>,
    ) -> Result<Self, W3cTraceContextError> {
        let mut context = Self::parse_traceparent(traceparent)?;
        if let Some(state) = tracestate {
            context = context.with_tracestate(state.to_owned())?;
        }
        Ok(context)
    }

    /// Attach a tracestate value, preserved verbatim.
    pub fn with_tracestate(mut self, tracestate: String) -> Result<Self, W3cTraceContextError> {
        if tracestate.len() > TRACESTATE_MAX_LENGTH
            || tracestate.chars().any(|character| character.is_control())
        {
            return Err(W3cTraceContextError::InvalidTracestate);
        }
        self.tracestate = Some(tracestate);
        Ok(self)
    }

    /// Render the context as a `traceparent` header.
    pub fn to_traceparent(&self) -> String {
        format!(
            "00-{}-{}-{:02x}",
            self.trace_id, self.span_id, self.trace_flags
        )
    }

    /// Render the context for a trace payload.
    pub fn to_value(&self) -> Value {
        let mut payload = Map::new();
        payload.insert("trace_id".to_owned(), Value::String(self.trace_id.clone()));
        payload.insert("span_id".to_owned(), Value::String(self.span_id.clone()));
        payload.insert(
            "trace_flags".to_owned(),
            Value::Number(self.trace_flags.into()),
        );
        if let Some(parent) = &self.parent_span_id {
            payload.insert("parent_span_id".to_owned(), Value::String(parent.clone()));
        }
        if let Some(state) = &self.tracestate {
            payload.insert("tracestate".to_owned(), Value::String(state.clone()));
        }
        Value::Object(payload)
    }
}

/// Parse the W3C headers of a request, when they are present and valid.
///
/// A malformed header is ignored rather than rejected: the compatibility
/// `x-trace-id` path stays authoritative for the trace identifier.
pub fn parse_trace_context_headers(headers: &[(String, String)]) -> Option<W3cTraceContext> {
    let lookup = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    };
    let traceparent = lookup("traceparent")?;
    W3cTraceContext::parse_headers(traceparent, lookup("tracestate")).ok()
}

/// Report whether the value is lowercase hexadecimal of the expected length.
fn is_lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .chars()
            .all(|character| character.is_ascii_digit() || ('a'..='f').contains(&character))
}

/// Report whether every character of the hexadecimal value is zero.
fn is_all_zero(value: &str) -> bool {
    value.bytes().all(|byte| byte == b'0')
}

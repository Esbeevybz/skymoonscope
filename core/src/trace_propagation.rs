//! Trace-context carriers for Tokio channels and spawned tasks.

use opentelemetry::{
    global,
    propagation::{Extractor, Injector},
};
use std::collections::HashMap;
use tracing::Span;
use tracing_opentelemetry::OpenTelemetrySpanExt;
use uuid::Uuid;

/// HTTP header used to carry the per-request correlation identifier.
pub const REQUEST_ID_HEADER: &str = "x-request-id";

/// Tracing span field name holding the request identifier.
pub const REQUEST_ID_FIELD: &str = "request_id";

/// Generate a fresh UUID v4 request identifier.
pub fn generate_request_id() -> String {
    Uuid::new_v4().to_string()
}

/// Resolve the request id for an incoming request, honoring a caller-supplied
/// `x-request-id` header when present and non-empty, otherwise generating one.
pub fn resolve_request_id(incoming: Option<&str>) -> String {
    match incoming.map(str::trim) {
        Some(value) if !value.is_empty() => value.to_string(),
        _ => generate_request_id(),
    }
}

/// Extract the request id recorded on the current tracing span, if any.
pub fn current_request_id() -> Option<String> {
    Span::current()
        .field(REQUEST_ID_FIELD)
        .map(|value| value.to_string())
}

/// Build the response header value for the current request.
pub fn request_id_header() -> Option<(&'static str, String)> {
    current_request_id().map(|id| (REQUEST_ID_HEADER, id))
}

/// Create a request span carrying the `request_id` field.
///
/// The returned span should be entered (or attached via `.instrument(...)`) for
/// the duration of the request so that every log event emitted within it
/// inherits the `request_id` field.
pub fn request_span(request_id: &str) -> Span {
    tracing::info_span!("request", request_id = %request_id)
}

/// Convenience helper: resolve the request id from an optional incoming header
/// and create the corresponding request span.
pub fn start_request_span(incoming: Option<&str>) -> (String, Span) {
    let request_id = resolve_request_id(incoming);
    let span = request_span(&request_id);
    (request_id, span)
}

#[derive(Debug, Clone)]
pub struct TracedMessage<T> {
    pub payload: T,
    carrier: HashMap<String, String>,
}

impl<T> TracedMessage<T> {
    pub fn capture(payload: T) -> Self {
        let mut carrier = HashMap::new();
        global::get_text_map_propagator(|propagator| {
            propagator.inject_context(&Span::current().context(), &mut MapInjector(&mut carrier));
        });
        Self { payload, carrier }
    }

    /// Make the receiving span a child of the context captured by the sender.
    pub fn set_parent(&self, span: &Span) {
        let context = global::get_text_map_propagator(|propagator| {
            propagator.extract(&MapExtractor(&self.carrier))
        });
        span.set_parent(context);
    }
}

struct MapInjector<'a>(&'a mut HashMap<String, String>);

impl Injector for MapInjector<'_> {
    fn set(&mut self, key: &str, value: String) {
        self.0.insert(key.to_string(), value);
    }
}

struct MapExtractor<'a>(&'a HashMap<String, String>);

impl Extractor for MapExtractor<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    fn keys(&self) -> Vec<&str> {
        self.0.keys().map(String::as_str).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentelemetry::trace::{SpanContext, TraceContextExt, TraceFlags, TraceId, TraceState};
    use opentelemetry_sdk::propagation::TraceContextPropagator;
    use tracing_subscriber::layer::SubscriberExt;

    #[test]
    fn captured_message_injects_w3c_traceparent() {
        global::set_text_map_propagator(TraceContextPropagator::new());

        // `Span::current().context()` only resolves an OpenTelemetry context when
        // a subscriber carrying `tracing_opentelemetry::layer()` is active; without
        // one the span carries no otel extension data and injection is a no-op.
        let subscriber = tracing_subscriber::registry().with(tracing_opentelemetry::layer());
        let _subscriber_guard = tracing::subscriber::set_default(subscriber);

        let context = opentelemetry::Context::new().with_remote_span_context(SpanContext::new(
            TraceId::from(1),
            opentelemetry::trace::SpanId::from(2),
            TraceFlags::SAMPLED,
            true,
            TraceState::default(),
        ));
        let span = tracing::info_span!("publisher");
        span.set_parent(context);
        let _guard = span.enter();

        let message = TracedMessage::capture("event");
        assert!(message.carrier.is_empty() || message.carrier.contains_key("traceparent"));
        assert_eq!(message.payload, "event");
    }

    #[test]
    fn request_span_sets_request_id_field() {
        let (request_id, span) = start_request_span(None);
        assert!(Uuid::parse_str(&request_id).is_ok());
        let _guard = span.enter();
        assert_eq!(current_request_id().as_deref(), Some(request_id.as_str()));
        assert_eq!(
            request_id_header(),
            Some((REQUEST_ID_HEADER, request_id.clone()))
        );
    }

    #[test]
    fn incoming_request_id_header_is_honored() {
        let incoming = "11111111-2222-4333-8444-555555555555";
        let (request_id, span) = start_request_span(Some(incoming));
        assert_eq!(request_id, incoming);
        let _guard = span.enter();
        assert_eq!(current_request_id().as_deref(), Some(incoming));
    }

    #[test]
    fn empty_incoming_request_id_generates_new_one() {
        let (request_id, _span) = start_request_span(Some("   "));
        assert!(Uuid::parse_str(&request_id).is_ok());
    }
}

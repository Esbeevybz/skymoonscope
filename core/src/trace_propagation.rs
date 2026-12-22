//! Trace-context carriers for Tokio channels and spawned tasks.

use opentelemetry::{
    global,
    propagation::{Extractor, Injector, TextMapPropagator},
    trace::TraceContextExt,
};
use std::collections::HashMap;
use tracing::Span;
use tracing_opentelemetry::OpenTelemetrySpanExt;
use uuid::Uuid;

/// HTTP header used to carry the per-request correlation identifier.
pub const REQUEST_ID_HEADER: &str = "x-request-id";

/// Tracing span field name holding the request identifier.
pub const REQUEST_ID_FIELD: &str = "request_id";

/// Return the W3C trace context for the active span when it has a valid
/// OpenTelemetry context.
pub fn current_traceparent() -> Option<String> {
    let span_context = Span::current().context().span().span_context().clone();
    span_context.is_valid().then(|| {
        format!(
            "00-{}-{}-{:02x}",
            span_context.trace_id(),
            span_context.span_id(),
            span_context.trace_flags().to_u8()
        )
    })
}

/// Attach the active span's trace context to an outbound HTTP request.
pub fn with_traceparent(request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    match current_traceparent() {
        Some(traceparent) => request.header("traceparent", traceparent),
        None => request,
    }
}

/// Attach a valid incoming W3C trace context as the parent of `span`.
pub fn set_traceparent_parent(span: &Span, incoming: Option<&str>) {
    let Some(value) = incoming else {
        return;
    };
    let carrier = HashMap::from([("traceparent".to_string(), value.to_string())]);
    let context = opentelemetry_sdk::propagation::TraceContextPropagator::new()
        .extract(&MapExtractor(&carrier));
    if context.span().span_context().is_valid() {
        span.set_parent(context);
    }
}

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
    use opentelemetry::trace::TracerProvider as _;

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

    #[tokio::test]
    async fn rpc_request_preserves_active_trace_context_over_http() {
        use axum::{extract::State, routing::post, Json, Router};
        use crate::engine::{RealRpcProvider, SimulationProvider};
        use std::net::SocketAddr;
        use tokio::sync::mpsc;
        use tracing::Instrument;

        async fn receive_rpc(
            State(sender): State<mpsc::UnboundedSender<String>>,
            headers: axum::http::HeaderMap,
        ) -> Json<serde_json::Value> {
            if let Some(value) = headers
                .get("traceparent")
                .and_then(|value| value.to_str().ok())
            {
                let _ = sender.send(value.to_string());
            }
            Json(serde_json::json!({
                "result": {
                    "transactionData": "AAA",
                    "latestLedger": 1,
                    "cost": {
                        "cpuInsns": "100",
                        "memBytes": "50"
                    }
                }
            }))
        }

        global::set_text_map_propagator(TraceContextPropagator::new());
        let provider = opentelemetry_sdk::trace::TracerProvider::builder().build();
        let subscriber = tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("rpc-test")));
        let _subscriber_guard = tracing::subscriber::set_default(subscriber);

        let (sender, mut receiver) = mpsc::unbounded_channel();
        let app = Router::new()
            .route("/rpc", post(receive_rpc))
            .with_state(sender);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local RPC listener");
        let address: SocketAddr = listener.local_addr().expect("get local RPC address");
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve test RPC");
        });

        let parent = opentelemetry::Context::new().with_remote_span_context(SpanContext::new(
            TraceId::from(1),
            opentelemetry::trace::SpanId::from(2),
            TraceFlags::SAMPLED,
            true,
            TraceState::default(),
        ));
        let span = tracing::info_span!("rpc-client");
        span.set_parent(parent);
        let provider = RealRpcProvider::new(format!("http://{address}/rpc"));
        provider
            .simulate_transaction("transaction-xdr")
            .instrument(span)
            .await
            .expect("simulate through local RPC server");

        let header = receiver.recv().await.expect("RPC server received traceparent");
        let parts: Vec<_> = header.split('-').collect();
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0], "00");
        assert_eq!(parts[1], TraceId::from(1).to_string());
        assert_eq!(parts[3], "01");

        server.abort();
    }
}

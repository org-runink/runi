// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The one HTTP call the indexer makes, behind a trait so tests (and callers
//! with their own client, proxy or request signing) can supply it.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

/// A POST to send.
#[derive(Debug, Clone)]
pub struct HttpRequest {
    /// The full URL.
    pub url: String,
    /// Header name and value pairs, `Content-Type` and `Authorization`
    /// included.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

/// An answer, whatever its status: a 4xx or 5xx is a response, not an error.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    /// The HTTP status code.
    pub status: u16,
    /// The body.
    pub body: Vec<u8>,
    /// The `Retry-After` header, when given in seconds.
    pub retry_after: Option<Duration>,
}

/// No answer at all: connection refused, reset, timeout, TLS failure.
#[derive(Debug, Clone)]
pub struct TransportError(pub String);

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "transport: {}", self.0)
    }
}

impl std::error::Error for TransportError {}

/// Sends a POST and returns the answer. Must be safe for concurrent use.
///
/// Implement it to use your own client, to sign requests (SigV4 for Amazon
/// OpenSearch Service), or to go through a proxy. A client must return 4xx
/// and 5xx answers as `Ok(HttpResponse)` and keep `Err` for failures with no
/// answer.
pub trait HttpClient: Send + Sync {
    /// Sends `req`.
    fn post(&self, req: &HttpRequest) -> Result<HttpResponse, TransportError>;
}

impl<C: HttpClient + ?Sized> HttpClient for Arc<C> {
    fn post(&self, req: &HttpRequest) -> Result<HttpResponse, TransportError> {
        (**self).post(req)
    }
}

/// The bundled blocking client: `ureq` with TLS through rustls.
#[cfg(feature = "ureq-client")]
pub struct UreqClient {
    agent: ureq::Agent,
}

#[cfg(feature = "ureq-client")]
impl UreqClient {
    /// A client with a 60 second limit on each request.
    pub fn new() -> Self {
        Self::with_timeout(Duration::from_secs(60))
    }

    /// A client with `timeout` as the limit on each whole request.
    pub fn with_timeout(timeout: Duration) -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(timeout))
            .build();
        UreqClient {
            agent: ureq::Agent::new_with_config(config),
        }
    }
}

#[cfg(feature = "ureq-client")]
impl Default for UreqClient {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "ureq-client")]
impl HttpClient for UreqClient {
    fn post(&self, req: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let mut r = self.agent.post(&req.url);
        for (k, v) in &req.headers {
            r = r.header(k.as_str(), v.as_str());
        }
        let mut resp = r
            .send(&req.body[..])
            .map_err(|e| TransportError(e.to_string()))?;
        let status = resp.status().as_u16();
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let body = resp
            .body_mut()
            .read_to_vec()
            .map_err(|e| TransportError(e.to_string()))?;
        Ok(HttpResponse {
            status,
            body,
            retry_after,
        })
    }
}

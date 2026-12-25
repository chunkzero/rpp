//! HTTP configuration and the blocking registry client. The base URL is
//! injectable so tests can point at a local mock server.

use std::io::Read as _;
use std::time::Duration;

use crate::error::Error;

/// The default registry index base URL.
pub const DEFAULT_REGISTRY_BASE: &str =
    "https://raw.githubusercontent.com/chunkzero/rpp-registry/main";

/// The `User-Agent` header sent with every request.
pub const USER_AGENT: &str = "rpp";

/// Size cap for registry archives.
pub(crate) const MAX_ARCHIVE_BYTES: u64 = 128 * 1024 * 1024;

/// Size cap for registry index files.
pub(crate) const MAX_INDEX_BYTES: u64 = 8 * 1024 * 1024;

/// Where registry requests go.
///
/// The base URL is configurable so integration tests can serve canned responses from a
/// local listener without touching the network.
#[derive(Debug, Clone)]
pub struct HttpConfig {
    /// Base URL of the registry index (no trailing slash); `RPP_REGISTRY`
    /// overrides the default.
    pub registry_base: String,
}

impl Default for HttpConfig {
    fn default() -> Self {
        let base = std::env::var("RPP_REGISTRY")
            .ok()
            .filter(|base| !base.is_empty())
            .unwrap_or_else(|| DEFAULT_REGISTRY_BASE.to_string());
        Self::with_base(base)
    }
}

impl HttpConfig {
    /// A config pointing the registry at `base`. Useful for tests backed by a mock
    /// server.
    pub fn with_base(base: impl Into<String>) -> Self {
        HttpConfig {
            registry_base: base.into().trim_end_matches('/').to_string(),
        }
    }
}

/// A failed registry request: the HTTP status when the server answered.
#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) status: Option<u16>,
    reason: String,
}

impl Failure {
    pub(crate) fn into_error(self, url: &str) -> Error {
        Error::Registry {
            url: url.to_string(),
            reason: self.reason,
        }
    }
}

/// Blocking client for registry files and archives.
pub(crate) struct RegistryClient {
    agent: ureq::Agent,
    pub(crate) config: HttpConfig,
}

impl RegistryClient {
    pub(crate) fn new(config: HttpConfig) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .http_status_as_error(false)
            .user_agent(USER_AGENT)
            .build()
            .new_agent();
        RegistryClient { agent, config }
    }

    /// GET `url`, reading at most `max_bytes` of body.
    pub(crate) fn get_bytes(
        &self,
        url: &str,
        max_bytes: u64,
    ) -> std::result::Result<Vec<u8>, Failure> {
        let resp = self.agent.get(url).call().map_err(|e| Failure {
            status: None,
            reason: format!("transport error: {e}"),
        })?;
        let status = resp.status();
        if !status.is_success() {
            return Err(Failure {
                status: Some(status.as_u16()),
                reason: format!(
                    "HTTP {} {}",
                    status.as_u16(),
                    status.canonical_reason().unwrap_or_default()
                )
                .trim_end()
                .to_string(),
            });
        }
        let mut buf = Vec::new();
        resp.into_body()
            .into_reader()
            .take(max_bytes + 1)
            .read_to_end(&mut buf)
            .map_err(|e| Failure {
                status: None,
                reason: format!("failed reading response body: {e}"),
            })?;
        if buf.len() as u64 > max_bytes {
            return Err(Failure {
                status: None,
                reason: format!("response exceeds {max_bytes} bytes"),
            });
        }
        Ok(buf)
    }

    /// GET `url` and deserialize an index-sized JSON body.
    pub(crate) fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
    ) -> std::result::Result<T, Failure> {
        let bytes = self.get_bytes(url, MAX_INDEX_BYTES)?;
        serde_json::from_slice(&bytes).map_err(|e| Failure {
            status: None,
            reason: format!("invalid JSON response: {e}"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_base_trims_slash() {
        let cfg = HttpConfig::with_base("http://localhost:1234/");
        assert_eq!(cfg.registry_base, "http://localhost:1234");
    }

    /// Serves one canned response per connection on a loopback port.
    fn serve(responses: Vec<Vec<u8>>) -> String {
        use std::io::{BufRead as _, BufReader, Write as _};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for response in responses {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                let _ = reader.get_mut().write_all(&response);
            }
        });
        format!("http://{addr}")
    }

    fn response(status: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn get_bytes_reports_status_and_enforces_its_own_cap() {
        let large = vec![7u8; 20 * 1024 * 1024];
        let base = serve(vec![
            response("500 Internal Server Error", b""),
            response("200 OK", &large),
            response("200 OK", &large),
        ]);
        let client = RegistryClient::new(HttpConfig::with_base(&base));

        let failure = client.get_bytes(&base, MAX_ARCHIVE_BYTES).unwrap_err();
        assert_eq!(failure.status, Some(500));
        assert_eq!(failure.reason, "HTTP 500 Internal Server Error");

        assert_eq!(client.get_bytes(&base, MAX_ARCHIVE_BYTES).unwrap(), large);

        let failure = client.get_bytes(&base, MAX_INDEX_BYTES).unwrap_err();
        assert_eq!(failure.status, None);
        assert_eq!(
            failure.reason,
            format!("response exceeds {MAX_INDEX_BYTES} bytes")
        );
    }
}

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use ureq::tls::{Certificate, PemItem, RootCerts, TlsConfig, TlsProvider};

const BUNDLES: &[&str] = &[
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
    "/etc/ssl/cert.pem",
];
const BODY_TIMEOUT: Duration = Duration::from_secs(3600);
pub const SMALL: u64 = 1024 * 1024;

pub(crate) struct Client {
    agent: ureq::Agent,
}

pub(crate) struct Response {
    pub body: ureq::BodyReader<'static>,
    pub length: Option<u64>,
}

pub(crate) struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub url: String,
}

pub const ANSWER_LIMIT: u64 = 8 * 1024 * 1024;

pub(crate) fn https(url: &str) -> bool {
    url.starts_with("https://")
}

impl Client {
    pub(crate) fn new(
        timeout: u64,
        ca_path: Option<&str>,
        https_only: bool,
    ) -> Result<Self, String> {
        Self::build(timeout, ca_path, https_only, true)
    }

    pub(crate) fn answering(
        timeout: u64,
        ca_path: Option<&str>,
        https_only: bool,
    ) -> Result<Self, String> {
        Self::build(timeout, ca_path, https_only, false)
    }

    fn build(
        timeout: u64,
        ca_path: Option<&str>,
        https_only: bool,
        status_errors: bool,
    ) -> Result<Self, String> {
        let certs = roots(ca_path)?;
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::Specific(Arc::new(certs)))
            .unversioned_rustls_crypto_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .build();
        let timeout = Some(Duration::from_secs(timeout));
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .https_only(https_only)
            .http_status_as_error(status_errors)
            .user_agent(concat!("ember/", env!("CARGO_PKG_VERSION")))
            .timeout_resolve(timeout)
            .timeout_connect(timeout)
            .timeout_send_request(timeout)
            .timeout_recv_response(timeout)
            .timeout_recv_body(Some(BODY_TIMEOUT))
            .build()
            .new_agent();
        Ok(Self { agent })
    }

    pub(crate) fn get(&self, url: &str, shown: &str) -> Result<Response, String> {
        let response = self.agent.get(url).call().map_err(|error| match error {
            ureq::Error::StatusCode(code) => format!("{shown} answered with HTTP status {code}"),
            ureq::Error::RequireHttpsOnly(_) => {
                format!("{shown} redirected to a plain http address, which is refused")
            }
            other => format!("cannot download {shown}: {other}"),
        })?;
        let length = response
            .headers()
            .get("content-length")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse().ok());
        Ok(Response {
            body: response.into_body().into_reader(),
            length,
        })
    }

    pub(crate) fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&[u8]>,
        shown: &str,
    ) -> Result<Answer, String> {
        let mut builder = ureq::http::Request::builder().method(method).uri(url);
        for (name, value) in headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        let failed = |error: ureq::Error| match error {
            ureq::Error::RequireHttpsOnly(_) => {
                format!("{shown} redirected to a plain http address, which is refused")
            }
            other => format!("cannot reach {shown}: {other}"),
        };
        let response = match body {
            Some(bytes) => {
                let request = builder
                    .body(bytes.to_vec())
                    .map_err(|error| format!("cannot build the request to {shown}: {error}"))?;
                self.agent.run(request).map_err(failed)?
            }
            None => {
                let request = builder
                    .body(())
                    .map_err(|error| format!("cannot build the request to {shown}: {error}"))?;
                self.agent.run(request).map_err(failed)?
            }
        };
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_owned(),
                    String::from_utf8_lossy(value.as_bytes()).into_owned(),
                )
            })
            .collect();
        let final_url = ureq::ResponseExt::get_uri(&response).to_string();
        let mut body = response.into_body();
        let bytes = body
            .with_config()
            .limit(ANSWER_LIMIT)
            .read_to_vec()
            .map_err(|error| format!("cannot read the answer of {shown}: {error}"))?;
        Ok(Answer {
            status,
            headers,
            body: bytes,
            url: final_url,
        })
    }

    pub(crate) fn text(&self, url: &str, shown: &str) -> Result<String, String> {
        let response = self.get(url, shown)?;
        let mut bytes = Vec::new();
        response
            .body
            .take(SMALL + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("cannot download {shown}: {error}"))?;
        if bytes.len() as u64 > SMALL {
            return Err(format!("{shown} is larger than 1 MiB"));
        }
        String::from_utf8(bytes).map_err(|_| format!("{shown} is not text"))
    }
}

fn roots(ca_path: Option<&str>) -> Result<Vec<Certificate<'static>>, String> {
    let candidates: Vec<&str> = match ca_path {
        Some(path) => vec![path],
        None => BUNDLES.to_vec(),
    };
    for path in &candidates {
        let Ok(pem) = std::fs::read(path) else {
            continue;
        };
        let certs: Vec<Certificate<'static>> = ureq::tls::parse_pem(&pem)
            .filter_map(|item| match item {
                Ok(PemItem::Certificate(cert)) => Some(cert.to_owned()),
                _ => None,
            })
            .collect();
        if certs.is_empty() {
            return Err(format!("`{path}` holds no certificates"));
        }
        return Ok(certs);
    }
    Ok(Vec::new())
}

pub(crate) fn no_roots_hint(message: &str, ca_path: Option<&str>) -> String {
    if ca_path.is_none()
        && BUNDLES
            .iter()
            .all(|path| !std::path::Path::new(path).exists())
    {
        format!(
            "{message} (the host has no CA certificates: install the ca-certificates package or set `ca_path`)"
        )
    } else {
        message.to_owned()
    }
}

pub fn download(url: &str, ca_path: Option<&str>, limit: u64) -> Result<Vec<u8>, String> {
    let shown = format!("`{url}`");
    let response = Client::new(30, ca_path, true)?.get(url, &shown)?;
    let mut body = Vec::new();
    response
        .body
        .take(limit.saturating_add(1))
        .read_to_end(&mut body)
        .map_err(|error| format!("cannot download {shown}: {error}"))?;
    if body.len() as u64 > limit {
        return Err(format!(
            "{shown} is larger than {} MB, which is more than Ember accepts",
            limit / 1024 / 1024
        ));
    }
    Ok(body)
}

//! An SSAP connection: TLS on port 3001 (webOS's self-signed certificate, pinned on first use),
//! falling back to plain port 3000 for older firmware; registration with the stored client
//! key, or the pairing prompt; then requests one at a time.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use log::{debug, info};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

use crate::ssap::{self, Reply};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot reach the TV: {0}")]
    Unreachable(String),
    #[error("the TV's certificate changed (pinned {pinned}, got {got}); delete the pin to accept it")]
    CertificateChanged { pinned: String, got: String },
    #[error("pairing failed: {0}")]
    Pairing(String),
    #[error("{uri}: {error}")]
    Request { uri: String, error: String },
    #[error("timed out waiting for {0}")]
    Timeout(String),
    #[error("websocket: {0}")]
    Ws(#[from] tokio_tungstenite::tungstenite::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// What pairing left behind, kept between runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pairing {
    pub client_key: Option<String>,
    /// SHA-256 of the TV's TLS certificate, hex.
    pub cert_sha256: Option<String>,
}

pub struct Options {
    pub host: String,
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
    /// How long someone has to accept the pairing prompt on the TV.
    pub pairing_timeout: Duration,
}

impl Options {
    pub fn new(host: impl Into<String>) -> Options {
        Options {
            host: host.into(),
            connect_timeout: Duration::from_secs(3),
            request_timeout: Duration::from_secs(5),
            pairing_timeout: Duration::from_secs(60),
        }
    }
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

pub struct Session {
    ws: WebSocketStream<Box<dyn Io>>,
    next_id: u64,
    request_timeout: Duration,
    /// The pairing in force now (a new key or pin after first contact).
    pub pairing: Pairing,
}

/// Accepts the TV's self-signed certificate, remembering its fingerprint for the caller to
/// check against the pin; handshake signatures are still verified against it.
#[derive(Debug)]
struct Capture {
    seen: Arc<Mutex<Option<String>>>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for Capture {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        *self.seen.lock().unwrap() = Some(hex(ring::digest::digest(&ring::digest::SHA256, end_entity).as_ref()));
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

async fn tls(opts: &Options, pin: Option<&str>) -> Result<(WebSocketStream<Box<dyn Io>>, Option<String>)> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let seen = Arc::new(Mutex::new(None));
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Unreachable(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Capture { seen: seen.clone(), provider }))
        .with_no_client_auth();
    let tcp = timeout(opts.connect_timeout, TcpStream::connect((opts.host.as_str(), 3001)))
        .await
        .map_err(|_| Error::Unreachable(format!("{}:3001 timed out", opts.host)))?
        .map_err(|e| Error::Unreachable(format!("{}:3001: {e}", opts.host)))?;
    let name = ServerName::try_from(opts.host.clone()).map_err(|e| Error::Unreachable(e.to_string()))?;
    let stream = timeout(opts.connect_timeout, tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, tcp))
        .await
        .map_err(|_| Error::Unreachable("TLS handshake timed out".into()))?
        .map_err(|e| Error::Unreachable(format!("TLS: {e}")))?;
    let got = seen.lock().unwrap().clone();
    if let (Some(pinned), Some(g)) = (pin, got.as_deref()) {
        if pinned != g {
            return Err(Error::CertificateChanged { pinned: pinned.into(), got: g.into() });
        }
    }
    let io: Box<dyn Io> = Box::new(stream);
    let url = format!("wss://{}:3001/", opts.host);
    let (ws, _) = timeout(opts.connect_timeout, tokio_tungstenite::client_async(url, io))
        .await
        .map_err(|_| Error::Unreachable("websocket handshake timed out".into()))??;
    Ok((ws, got))
}

async fn plain(opts: &Options) -> Result<WebSocketStream<Box<dyn Io>>> {
    let tcp = timeout(opts.connect_timeout, TcpStream::connect((opts.host.as_str(), 3000)))
        .await
        .map_err(|_| Error::Unreachable(format!("{}:3000 timed out", opts.host)))?
        .map_err(|e| Error::Unreachable(format!("{}:3000: {e}", opts.host)))?;
    let io: Box<dyn Io> = Box::new(tcp);
    let (ws, _) = timeout(opts.connect_timeout, tokio_tungstenite::client_async(format!("ws://{}:3000/", opts.host), io))
        .await
        .map_err(|_| Error::Unreachable("websocket handshake timed out".into()))??;
    Ok(ws)
}

/// Connect and register. `pairing` is what the last run kept; the session's
/// [`Session::pairing`] says what to keep now. Without a key the TV shows a prompt and this
/// waits up to [`Options::pairing_timeout`] for someone to accept it.
pub async fn connect(opts: &Options, pairing: &Pairing) -> Result<Session> {
    let (ws, cert) = match tls(opts, pairing.cert_sha256.as_deref()).await {
        Ok(v) => v,
        Err(e @ Error::CertificateChanged { .. }) => return Err(e),
        Err(e) => {
            debug!("SSAP over TLS: {e}; trying port 3000");
            (plain(opts).await.map_err(|e2| Error::Unreachable(format!("{e}; {e2}")))?, None)
        }
    };
    let mut s = Session {
        ws,
        next_id: 1,
        request_timeout: opts.request_timeout,
        pairing: Pairing { client_key: pairing.client_key.clone(), cert_sha256: cert.or(pairing.cert_sha256.clone()) },
    };
    s.register(opts.pairing_timeout).await?;
    Ok(s)
}

impl Session {
    async fn send(&mut self, v: Value) -> Result<()> {
        self.ws.send(Message::Text(v.to_string().into())).await?;
        Ok(())
    }

    async fn recv(&mut self, within: Duration, what: &str) -> Result<Reply> {
        loop {
            let msg = timeout(within, self.ws.next()).await.map_err(|_| Error::Timeout(what.into()))?;
            match msg {
                None => return Err(Error::Unreachable("the TV closed the connection".into())),
                Some(Err(e)) => return Err(e.into()),
                Some(Ok(Message::Text(t))) => return Ok(ssap::parse(&t)),
                Some(Ok(Message::Close(_))) => return Err(Error::Unreachable("the TV closed the connection".into())),
                Some(Ok(_)) => continue,
            }
        }
    }

    async fn register(&mut self, pairing_timeout: Duration) -> Result<()> {
        let key = self.pairing.client_key.clone();
        let mut signed = true;
        loop {
            self.send(ssap::register(key.as_deref(), signed)).await?;
            let mut reply = self.recv(self.request_timeout, "registration").await?;
            if matches!(reply, Reply::PairingPrompt) {
                info!("LG TV: accept the pairing prompt on the TV");
                reply = self.recv(pairing_timeout, "the pairing prompt").await?;
            }
            match reply {
                Reply::Registered { client_key } => {
                    if client_key.is_some() {
                        self.pairing.client_key = client_key;
                    }
                    return if self.pairing.client_key.is_some() {
                        Ok(())
                    } else {
                        Err(Error::Pairing("the TV sent no client key".into()))
                    };
                }
                // newer firmware rejects LG's signed manifest: once more, unsigned
                Reply::Error { error, .. } if signed => {
                    debug!("SSAP register (signed): {error}; retrying unsigned");
                    signed = false;
                }
                Reply::Error { error, .. } => return Err(Error::Pairing(error)),
                other => return Err(Error::Pairing(format!("unexpected reply {other:?}"))),
            }
        }
    }

    /// One request; waits for its response and drops anything else that arrives meanwhile.
    pub async fn request(&mut self, uri: &str, payload: Option<Value>) -> Result<Value> {
        let id = format!("nm_{}", self.next_id);
        self.next_id += 1;
        self.send(ssap::request(&id, uri, payload)).await?;
        let deadline = tokio::time::Instant::now() + self.request_timeout;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            match self.recv(left, uri).await? {
                Reply::Response { id: rid, payload } if rid == id => return Ok(payload),
                Reply::Error { id: rid, error } if rid == id => return Err(Error::Request { uri: uri.into(), error }),
                other => debug!("SSAP: ignoring {other:?} while waiting for {uri}"),
            }
        }
    }

    pub async fn power_state(&mut self) -> Result<Option<String>> {
        Ok(ssap::power_state(&self.request(ssap::uri::POWER_STATE, None).await?).map(str::to_owned))
    }

    pub async fn foreground_app(&mut self) -> Result<Option<String>> {
        Ok(ssap::foreground_app(&self.request(ssap::uri::FOREGROUND_APP, None).await?).map(str::to_owned))
    }

    /// Launch (or bring forward, with new parameters) an app.
    pub async fn launch(&mut self, app_id: &str, params: Option<Value>) -> Result<()> {
        let mut p = serde_json::json!({ "id": app_id });
        if let Some(params) = params {
            p["params"] = params;
        }
        self.request(ssap::uri::LAUNCH, Some(p)).await.map(|_| ())
    }

    pub async fn close(&mut self, app_id: &str) -> Result<()> {
        self.request(ssap::uri::CLOSE, Some(serde_json::json!({ "id": app_id }))).await.map(|_| ())
    }

    /// To standby. The TV drops the connection as it goes.
    pub async fn turn_off(&mut self) -> Result<()> {
        match self.request(ssap::uri::TURN_OFF, None).await {
            Ok(_) | Err(Error::Unreachable(_)) | Err(Error::Timeout(_)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub async fn turn_on_screen(&mut self) -> Result<()> {
        self.request(ssap::uri::TURN_ON_SCREEN, Some(serde_json::json!({ "standbyMode": "active" }))).await.map(|_| ())
    }
}

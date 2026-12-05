//! Executor PKI: Core CA, server certificate and device certificate issuance.
//!
//! Core owns one CA per deployment. The CA key never leaves the Core data
//! directory; executors enroll with a one-time ticket and a CSR, then reconnect
//! with the issued client certificate. Device identity is additionally pinned
//! to the certificate fingerprint stored on the device row, so a certificate
//! signed by the same CA but for another device cannot impersonate it.

use std::io::Cursor;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use rcgen::string::Ia5String;
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, CertificateRevocationListParams,
    CertificateSigningRequestParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, RevokedCertParams, SanType, SerialNumber, date_time_ymd,
};
use rustls::pki_types::{CertificateDer, CertificateRevocationListDer, PrivateKeyDer, ServerName};
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Lifetime of issued device certificates.
pub const DEVICE_CERT_DAYS: i64 = 365;

const CA_CERT_FILE: &str = "executor-ca.pem";
const CA_KEY_FILE: &str = "executor-ca-key.pem";
const SERVER_CERT_FILE: &str = "executor-server.pem";
const SERVER_KEY_FILE: &str = "executor-server-key.pem";
/// Last generated CRL; served to operators for out-of-band distribution.
pub const CRL_FILE: &str = "executor-crl.pem";

#[derive(Debug, Error)]
pub enum ExecutorTlsError {
    #[error("executor pki io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("executor certificate error: {0}")]
    Certificate(String),
    #[error("invalid PEM in {path}")]
    Pem { path: PathBuf },
    #[error("rustls configuration error: {0}")]
    Rustls(#[from] rustls::Error),
}

impl ExecutorTlsError {
    fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}

/// Result of signing one device CSR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedDeviceCertificate {
    pub certificate_pem: String,
    /// Lowercase hex of the X.509 serial number (used by the CRL).
    pub serial: String,
    /// Lowercase hex SHA-256 of the DER certificate.
    pub fingerprint: String,
    pub expires_at: DateTime<Utc>,
}

/// Core-side certificate authority for the executor listener.
pub struct ExecutorAuthority {
    ca_pem: String,
    issuer: Issuer<'static, KeyPair>,
    server_cert_pem: String,
    server_key_pem: String,
    pki_dir: PathBuf,
}

impl std::fmt::Debug for ExecutorAuthority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExecutorAuthority")
            .field("ca_pem_len", &self.ca_pem.len())
            .finish_non_exhaustive()
    }
}

impl ExecutorAuthority {
    /// Load the authority from `dir`, generating the CA and server certificate
    /// on first use.
    pub fn load_or_create(dir: &Path) -> Result<Self, ExecutorTlsError> {
        std::fs::create_dir_all(dir).map_err(|source| ExecutorTlsError::io(dir, source))?;
        let ca_path = dir.join(CA_CERT_FILE);
        let ca_key_path = dir.join(CA_KEY_FILE);
        let server_path = dir.join(SERVER_CERT_FILE);
        let server_key_path = dir.join(SERVER_KEY_FILE);

        let (ca_pem, ca_key_pem) = if ca_path.exists() && ca_key_path.exists() {
            (read_text(&ca_path)?, read_text(&ca_key_path)?)
        } else {
            let generated = generate_ca()?;
            write_secret(&ca_key_path, &generated.1)?;
            write_text(&ca_path, &generated.0)?;
            generated
        };
        let ca_key = KeyPair::from_pem(&ca_key_pem)
            .map_err(|err| ExecutorTlsError::Certificate(format!("CA key: {err}")))?;
        let issuer = Issuer::from_ca_cert_pem(&ca_pem, ca_key)
            .map_err(|err| ExecutorTlsError::Certificate(format!("CA certificate: {err}")))?;

        let (server_cert_pem, server_key_pem) = if server_path.exists() && server_key_path.exists()
        {
            (read_text(&server_path)?, read_text(&server_key_path)?)
        } else {
            let key = KeyPair::generate()
                .map_err(|err| ExecutorTlsError::Certificate(err.to_string()))?;
            let mut params = CertificateParams::new(vec!["localhost".to_owned()])
                .map_err(|err| ExecutorTlsError::Certificate(err.to_string()))?;
            params
                .distinguished_name
                .push(DnType::CommonName, "SBOT Executor");
            params
                .subject_alt_names
                .push(SanType::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST)));
            params
                .subject_alt_names
                .push(SanType::IpAddress(IpAddr::V6(Ipv6Addr::LOCALHOST)));
            params
                .extended_key_usages
                .push(ExtendedKeyUsagePurpose::ServerAuth);
            params.key_usages = vec![
                KeyUsagePurpose::DigitalSignature,
                KeyUsagePurpose::KeyEncipherment,
            ];
            params.not_before = date_time_ymd(2020, 1, 1);
            params.not_after = date_time_ymd(9999, 12, 31);
            let cert = params
                .signed_by(&key, &issuer)
                .map_err(|err| ExecutorTlsError::Certificate(err.to_string()))?;
            let cert_pem = cert.pem();
            let key_pem = key.serialize_pem();
            write_secret(&server_key_path, &key_pem)?;
            write_text(&server_path, &cert_pem)?;
            (cert_pem, key_pem)
        };

        Ok(Self {
            ca_pem,
            issuer,
            server_cert_pem,
            server_key_pem,
            pki_dir: dir.to_path_buf(),
        })
    }

    /// CA certificate PEM; handed to executors during enrollment.
    pub fn ca_pem(&self) -> &str {
        &self.ca_pem
    }

    /// CA certificate SHA-256 fingerprint for out-of-band pinning.
    pub fn ca_fingerprint(&self) -> String {
        fingerprint_pem(&self.ca_pem).unwrap_or_default()
    }

    /// Sign a device CSR and bind it to `device_id` / `workspace_id`.
    pub fn sign_device_csr(
        &self,
        csr_pem: &str,
        device_id: impl ToString,
        workspace_id: impl ToString,
        days: i64,
    ) -> Result<SignedDeviceCertificate, ExecutorTlsError> {
        let device_id = device_id.to_string();
        let workspace_id = workspace_id.to_string();
        let mut request = CertificateSigningRequestParams::from_pem(csr_pem)
            .map_err(|err| ExecutorTlsError::Certificate(format!("CSR: {err}")))?;
        let expires_at = Utc::now() + Duration::days(days);
        let date = expires_at.date_naive();
        request.params.not_before = date_time_ymd(2020, 1, 1);
        request.params.not_after = date_time_ymd(
            chrono::Datelike::year(&date),
            chrono::Datelike::month(&date) as u8,
            chrono::Datelike::day(&date) as u8,
        );
        // An explicit serial lets Core publish this certificate in a CRL
        // without parsing it again later. Keep the DER INTEGER positive.
        let mut serial = [0u8; 20];
        rand::RngCore::fill_bytes(&mut rand::rng(), &mut serial);
        serial[0] &= 0x7f;
        if serial.iter().all(|byte| *byte == 0) {
            serial[19] = 1;
        }
        request.params.serial_number = Some(SerialNumber::from_slice(&serial));
        request.params.is_ca = IsCa::NoCa;
        request.params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        request.params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        request.params.distinguished_name = {
            let mut name = rcgen::DistinguishedName::new();
            name.push(DnType::CommonName, format!("sbot-executor-{device_id}"));
            name.push(DnType::OrganizationName, "SBOT Executor");
            name
        };
        // SANs are a defense-in-depth binding; the fingerprint check against
        // `devices.public_key` remains the authoritative identity check.
        request.params.subject_alt_names = vec![
            SanType::DnsName(
                Ia5String::try_from(device_id.clone())
                    .map_err(|err| ExecutorTlsError::Certificate(err.to_string()))?,
            ),
            SanType::DnsName(
                Ia5String::try_from(workspace_id.clone())
                    .map_err(|err| ExecutorTlsError::Certificate(err.to_string()))?,
            ),
        ];
        let cert = request
            .signed_by(&self.issuer)
            .map_err(|err| ExecutorTlsError::Certificate(err.to_string()))?;
        let certificate_pem = cert.pem();
        let fingerprint = fingerprint_der(cert.der());
        Ok(SignedDeviceCertificate {
            certificate_pem,
            serial: hex::encode(serial),
            fingerprint,
            expires_at,
        })
    }

    /// Build a CRL covering the revoked serials and persist its PEM next to
    /// the CA material for operators and external TLS terminators.
    pub fn sign_crl(
        &self,
        revoked: &[(String, DateTime<Utc>)],
    ) -> Result<Vec<u8>, ExecutorTlsError> {
        let now = Utc::now();
        let this_update = date_time_ymd(
            chrono::Datelike::year(&now),
            chrono::Datelike::month(&now) as u8,
            chrono::Datelike::day(&now) as u8,
        );
        let next = now + Duration::days(30);
        let next_update = date_time_ymd(
            chrono::Datelike::year(&next),
            chrono::Datelike::month(&next) as u8,
            chrono::Datelike::day(&next) as u8,
        );
        let mut entries = Vec::with_capacity(revoked.len());
        for (serial, revoked_at) in revoked {
            let bytes = hex::decode(serial).map_err(|err| {
                ExecutorTlsError::Certificate(format!("invalid serial `{serial}`: {err}"))
            })?;
            let day = revoked_at.date_naive();
            entries.push(RevokedCertParams {
                serial_number: SerialNumber::from_slice(&bytes),
                revocation_time: date_time_ymd(
                    chrono::Datelike::year(&day),
                    chrono::Datelike::month(&day) as u8,
                    chrono::Datelike::day(&day) as u8,
                ),
                // Rotation and explicit revocation share this list; omit the
                // reason rather than claiming a compromise that was not seen.
                reason_code: None,
                invalidity_date: None,
            });
        }
        let params = CertificateRevocationListParams {
            this_update,
            next_update,
            crl_number: SerialNumber::from(now.timestamp().max(1) as u64),
            issuing_distribution_point: None,
            revoked_certs: entries,
            key_identifier_method: rcgen::KeyIdMethod::Sha256,
        };
        let crl = params
            .signed_by(&self.issuer)
            .map_err(|err| ExecutorTlsError::Certificate(format!("CRL: {err}")))?;
        let pem = crl
            .pem()
            .map_err(|err| ExecutorTlsError::Certificate(format!("CRL PEM: {err}")))?;
        write_text(&self.pki_dir.join(CRL_FILE), &pem)?;
        Ok(crl.der().to_vec())
    }

    /// TLS server configuration. Client certificates are verified when
    /// present; unauthenticated connections may only enroll with a ticket.
    pub fn server_config(&self) -> Result<Arc<ServerConfig>, ExecutorTlsError> {
        self.server_config_with_crls(&[])
    }

    /// Server configuration that rejects certificates listed in `crls`.
    pub fn server_config_with_crls(
        &self,
        crls: &[CertificateRevocationListDer<'static>],
    ) -> Result<Arc<ServerConfig>, ExecutorTlsError> {
        ensure_crypto_provider();
        let certs = parse_certs(&self.server_cert_pem)?;
        let key = parse_private_key(&self.server_key_pem)?;
        let mut roots = RootCertStore::empty();
        for cert in parse_certs(&self.ca_pem)? {
            roots.add(cert)?;
        }
        let mut builder = WebPkiClientVerifier::builder(Arc::new(roots)).allow_unauthenticated();
        if !crls.is_empty() {
            builder = builder.with_crls(crls.to_vec());
        }
        let verifier = builder
            .build()
            .map_err(|err| ExecutorTlsError::Certificate(err.to_string()))?;
        let config = ServerConfig::builder()
            .with_client_cert_verifier(verifier)
            .with_single_cert(certs, key)?;
        Ok(Arc::new(config))
    }

    /// Client configuration for an enrolled executor (presents a certificate).
    pub fn client_config(
        ca_pem: &str,
        client_cert_pem: &str,
        client_key_pem: &str,
    ) -> Result<Arc<ClientConfig>, ExecutorTlsError> {
        ensure_crypto_provider();
        let mut roots = RootCertStore::empty();
        for cert in parse_certs(ca_pem)? {
            roots.add(cert)?;
        }
        let certs = parse_certs(client_cert_pem)?;
        let key = parse_private_key(client_key_pem)?;
        let config = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_client_auth_cert(certs, key)?;
        Ok(Arc::new(config))
    }

    /// Server-authenticated client configuration used only for enrollment.
    pub fn enrollment_client_config(ca_pem: &str) -> Result<Arc<ClientConfig>, ExecutorTlsError> {
        ensure_crypto_provider();
        let mut roots = RootCertStore::empty();
        for cert in parse_certs(ca_pem)? {
            roots.add(cert)?;
        }
        let config = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Arc::new(config))
    }
}

/// Parse a certificate PEM into DER.
pub fn parse_certs(pem: &str) -> Result<Vec<CertificateDer<'static>>, ExecutorTlsError> {
    rustls_pemfile::certs(&mut Cursor::new(pem.as_bytes()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| ExecutorTlsError::Pem {
            path: PathBuf::from("<memory>"),
        })
}

/// Server name used for TLS verification; defaults to `localhost` because the
/// generated server certificate covers loopback only.
pub fn server_name(name: &str) -> Result<ServerName<'static>, ExecutorTlsError> {
    ServerName::try_from(name.to_owned())
        .map_err(|err| ExecutorTlsError::Certificate(format!("server name: {err}")))
}

/// SHA-256 fingerprint of a DER certificate, lowercase hex.
pub fn fingerprint_der(der: &[u8]) -> String {
    hex::encode(Sha256::digest(der))
}

/// SHA-256 fingerprint of the first certificate in a PEM bundle.
pub fn fingerprint_pem(pem: &str) -> Result<String, ExecutorTlsError> {
    let certs = parse_certs(pem)?;
    certs
        .first()
        .map(|cert| fingerprint_der(cert.as_ref()))
        .ok_or_else(|| ExecutorTlsError::Certificate("empty certificate bundle".to_owned()))
}

fn generate_ca() -> Result<(String, String), ExecutorTlsError> {
    let mut params = CertificateParams::new(Vec::new())
        .map_err(|err| ExecutorTlsError::Certificate(err.to_string()))?;
    params
        .distinguished_name
        .push(DnType::CommonName, "SBOT Executor CA");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    params.not_before = date_time_ymd(2020, 1, 1);
    params.not_after = date_time_ymd(9999, 12, 31);
    let key = KeyPair::generate().map_err(|err| ExecutorTlsError::Certificate(err.to_string()))?;
    let cert: Certificate = params
        .self_signed(&key)
        .map_err(|err| ExecutorTlsError::Certificate(err.to_string()))?;
    Ok((cert.pem(), key.serialize_pem()))
}

fn parse_private_key(pem: &str) -> Result<PrivateKeyDer<'static>, ExecutorTlsError> {
    rustls_pemfile::private_key(&mut Cursor::new(pem.as_bytes()))
        .map_err(|_| ExecutorTlsError::Pem {
            path: PathBuf::from("<memory>"),
        })?
        .ok_or_else(|| ExecutorTlsError::Certificate("missing private key".to_owned()))
}

fn read_text(path: &Path) -> Result<String, ExecutorTlsError> {
    std::fs::read_to_string(path).map_err(|source| ExecutorTlsError::io(path, source))
}

fn write_text(path: &Path, value: &str) -> Result<(), ExecutorTlsError> {
    std::fs::write(path, value).map_err(|source| ExecutorTlsError::io(path, source))
}

fn write_secret(path: &Path, value: &str) -> Result<(), ExecutorTlsError> {
    write_text(path, value)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let permissions = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(path, permissions)
            .map_err(|source| ExecutorTlsError::io(path, source))?;
    }
    Ok(())
}

fn ensure_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

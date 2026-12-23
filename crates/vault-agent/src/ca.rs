//! Ephemeral / persisted ECDSA P-256 local Root CA and per-host X.509 v3 leaf certificate
//! generator for the selective Forward HTTPS Proxy (`CONNECT host:port`).
//!
//! Built purely on `p256`, `pkcs8`, `pem-rfc7468`, and `rustls` (all already present in `Cargo.lock`).

use std::collections::HashMap;
use std::io;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{DerSignature, SigningKey};
use p256::pkcs8::{DecodePrivateKey, EncodePrivateKey, LineEnding};
use rand::RngCore;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::ServerConfig;

// OIDs encoded as DER content bytes.
const OID_EC_PUBLIC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01]; // 1.2.840.10045.2.1
const OID_PRIME256V1: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07]; // 1.2.840.10045.3.1.7
const OID_ECDSA_WITH_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02]; // 1.2.840.10045.4.3.2
const OID_COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03]; // 2.5.4.3
const OID_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x0f]; // 2.5.29.15
const OID_SUBJECT_ALT_NAME: &[u8] = &[0x55, 0x1d, 0x11]; // 2.5.29.17
const OID_BASIC_CONSTRAINTS: &[u8] = &[0x55, 0x1d, 0x13]; // 2.5.29.19
const OID_EXT_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x25]; // 2.5.29.37
const OID_SERVER_AUTH: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01]; // 1.3.6.1.5.5.7.3.1

#[derive(Debug, Clone)]
pub struct CaBundlePaths {
    pub ca_cert_path: PathBuf,
    pub ca_bundle_path: PathBuf,
}

pub struct LocalCa {
    ca_key: SigningKey,
    ca_cert_der: Vec<u8>,
    ca_cert_pem: String,
    leaf_key: SigningKey,
    leaf_key_pkcs8: Vec<u8>,
    hosts: Mutex<HashMap<String, Arc<ServerConfig>>>,
}

impl LocalCa {
    /// Generate a fresh in-memory Root CA (used in tests and fallback).
    pub fn generate() -> io::Result<Self> {
        let mut seed = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut seed);
        let ca_key = SigningKey::from_slice(&seed).map_err(|e| io::Error::other(e.to_string()))?;
        let ca_cert_der = build_ca_cert(&ca_key)?;
        let ca_cert_pem = pem_rfc7468::encode_string("CERTIFICATE", pem_rfc7468::LineEnding::LF, &ca_cert_der)
            .map_err(|e| io::Error::other(e.to_string()))?;
        Self::from_parts(ca_key, ca_cert_der, ca_cert_pem)
    }

    /// Load an existing Root CA from `dir` or generate and persist a new one (`0600` key on Unix).
    pub fn load_or_create(dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let key_path = dir.join("agent-ca-key.pem");
        let cert_path = dir.join("agent-ca.pem");

        if key_path.exists() && cert_path.exists() {
            if let (Ok(key_pem), Ok(cert_pem)) = (
                std::fs::read_to_string(&key_path),
                std::fs::read_to_string(&cert_path),
            ) {
                if let (Ok(ca_key), Ok((label, ca_cert_der))) = (
                    SigningKey::from_pkcs8_pem(&key_pem),
                    pem_rfc7468::decode_vec(cert_pem.as_bytes()),
                ) {
                    if label == "CERTIFICATE" {
                        if let Ok(ca) = Self::from_parts(ca_key, ca_cert_der, cert_pem) {
                            let _ = ca.write_ca_files(dir);
                            return Ok(ca);
                        }
                    }
                }
            }
        }

        let ca = Self::generate()?;
        let key_pem = ca
            .ca_key
            .to_pkcs8_pem(LineEnding::LF)
            .map_err(io::Error::other)?;
        vault_core::sync::atomic_write(&key_path, key_pem.as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600));
        }
        ca.write_ca_files(dir)?;
        Ok(ca)
    }

    fn from_parts(ca_key: SigningKey, ca_cert_der: Vec<u8>, ca_cert_pem: String) -> io::Result<Self> {
        let mut leaf_seed = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut leaf_seed);
        let leaf_key = SigningKey::from_slice(&leaf_seed).map_err(io::Error::other)?;
        let leaf_key_pkcs8 = leaf_key
            .to_pkcs8_der()
            .map_err(io::Error::other)?
            .as_bytes()
            .to_vec();

        Ok(Self {
            ca_key,
            ca_cert_der,
            ca_cert_pem,
            leaf_key,
            leaf_key_pkcs8,
            hosts: Mutex::new(HashMap::new()),
        })
    }

    pub fn ca_cert_pem(&self) -> &str {
        &self.ca_cert_pem
    }

    /// Write `agent-ca.pem` (standalone root) and `agent-ca-bundle.pem` (system roots + Keepveil CA).
    pub fn write_ca_files(&self, dir: &Path) -> io::Result<CaBundlePaths> {
        std::fs::create_dir_all(dir)?;
        let ca_cert_path = dir.join("agent-ca.pem");
        let ca_bundle_path = dir.join("agent-ca-bundle.pem");

        vault_core::sync::atomic_write(&ca_cert_path, self.ca_cert_pem.as_bytes())?;

        let mut bundle = String::new();
        for sys in [
            "/etc/ssl/cert.pem",
            "/etc/ssl/certs/ca-certificates.crt",
            "/etc/pki/tls/certs/ca-bundle.crt",
        ] {
            if let Ok(content) = std::fs::read_to_string(sys) {
                bundle.push_str(&content);
                if !bundle.ends_with('\n') {
                    bundle.push('\n');
                }
                break;
            }
        }
        if bundle.is_empty() {
            bundle = build_fallback_root_bundle();
        }
        bundle.push_str(&self.ca_cert_pem);
        if !bundle.ends_with('\n') {
            bundle.push('\n');
        }
        vault_core::sync::atomic_write(&ca_bundle_path, bundle.as_bytes())?;

        Ok(CaBundlePaths {
            ca_cert_path,
            ca_bundle_path,
        })
    }

    /// Return a cached `rustls::ServerConfig` signed by this CA for `host`.
    pub fn server_config_for_host(&self, host: &str) -> std::result::Result<Arc<ServerConfig>, String> {
        let key = host.trim().to_ascii_lowercase();
        if let Some(cfg) = self.hosts.lock().unwrap().get(&key).cloned() {
            return Ok(cfg);
        }

        let leaf_der = build_leaf_cert(&self.ca_key, &self.leaf_key, &key)
            .map_err(|e| format!("failed to mint leaf cert for {key}: {e}"))?;

        let chain = vec![
            CertificateDer::from(leaf_der),
            CertificateDer::from(self.ca_cert_der.clone()),
        ];
        let priv_key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.leaf_key_pkcs8.clone()));

        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut cfg = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("rustls protocol versions failed: {e}"))?
            .with_no_client_auth()
            .with_single_cert(chain, priv_key)
            .map_err(|e| format!("rustls ServerConfig failed: {e}"))?;
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];

        let arc = Arc::new(cfg);
        self.hosts.lock().unwrap().insert(key, arc.clone());
        Ok(arc)
    }
}

fn build_ca_cert(ca_key: &SigningKey) -> io::Result<Vec<u8>> {
    let now = Utc::now();
    let not_before = now - Duration::days(1);
    let not_after = now + Duration::days(3650);

    let name = der_name_cn("Keepveil Local Agent CA");
    let pub_sec1 = ca_key.verifying_key().to_encoded_point(false).as_bytes().to_vec();
    let spki = der_ec_spki(&pub_sec1);

    let bc_ext = der_extension(OID_BASIC_CONSTRAINTS, true, &der_seq(&[0x01, 0x01, 0xff]));
    // keyUsage: critical, keyCertSign (bit 5 = 0x04) + cRLSign (bit 6 = 0x02) -> 0x06, 1 unused bit.
    let ku_ext = der_extension(OID_KEY_USAGE, true, &[0x03, 0x02, 0x01, 0x06]);
    let exts = der_explicit(3, &der_seq(&[bc_ext, ku_ext].concat()));

    sign_tbs(ca_key, &name, &name, not_before, not_after, &spki, &exts)
}

fn build_leaf_cert(ca_key: &SigningKey, leaf_key: &SigningKey, host: &str) -> io::Result<Vec<u8>> {
    let now = Utc::now();
    let not_before = now - Duration::days(1);
    let not_after = now + Duration::days(365);

    let issuer = der_name_cn("Keepveil Local Agent CA");
    let subject = der_name_cn(host);
    let pub_sec1 = leaf_key.verifying_key().to_encoded_point(false).as_bytes().to_vec();
    let spki = der_ec_spki(&pub_sec1);

    let bc_ext = der_extension(OID_BASIC_CONSTRAINTS, true, &der_seq(&[]));
    // keyUsage: critical, digitalSignature (bit 0 = 0x80) + keyEncipherment (bit 2 = 0x20) -> 0xa0, 5 unused bits.
    let ku_ext = der_extension(OID_KEY_USAGE, true, &[0x03, 0x02, 0x05, 0xa0]);
    let eku_ext = der_extension(OID_EXT_KEY_USAGE, false, &der_seq(&der_oid(OID_SERVER_AUTH)));

    let san_entry = match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => der_tlv(0x87, &v4.octets()),
        Ok(IpAddr::V6(v6)) => der_tlv(0x87, &v6.octets()),
        Err(_) => der_tlv(0x82, host.as_bytes()),
    };
    let san_ext = der_extension(OID_SUBJECT_ALT_NAME, false, &der_seq(&san_entry));
    let exts = der_explicit(3, &der_seq(&[bc_ext, ku_ext, eku_ext, san_ext].concat()));

    sign_tbs(ca_key, &issuer, &subject, not_before, not_after, &spki, &exts)
}

fn sign_tbs(
    signer: &SigningKey,
    issuer: &[u8],
    subject: &[u8],
    not_before: DateTime<Utc>,
    not_after: DateTime<Utc>,
    spki: &[u8],
    exts: &[u8],
) -> io::Result<Vec<u8>> {
    let version = der_explicit(0, &der_tlv(0x02, &[0x02])); // v3 = 2
    let mut serial = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut serial);
    serial[0] = (serial[0] & 0x7f) | 0x01; // positive non-zero DER INTEGER
    let serial_tlv = der_tlv(0x02, &serial);
    let alg = der_seq(&der_oid(OID_ECDSA_WITH_SHA256));
    let validity = der_seq(&[der_utc_time(not_before), der_utc_time(not_after)].concat());

    let tbs = der_seq(&[version, serial_tlv, alg.clone(), issuer.to_vec(), validity, subject.to_vec(), spki.to_vec(), exts.to_vec()].concat());
    let sig: DerSignature = signer.sign(&tbs);
    let mut sig_bits = Vec::with_capacity(1 + sig.as_bytes().len());
    sig_bits.push(0x00);
    sig_bits.extend_from_slice(sig.as_bytes());
    let sig_tlv = der_tlv(0x03, &sig_bits);

    Ok(der_seq(&[tbs, alg, sig_tlv].concat()))
}

fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + content.len());
    out.push(tag);
    let len = content.len();
    if len < 128 {
        out.push(len as u8);
    } else if len <= 0xff {
        out.push(0x81);
        out.push(len as u8);
    } else if len <= 0xffff {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push(len as u8);
    } else {
        out.push(0x83);
        out.push((len >> 16) as u8);
        out.push((len >> 8) as u8);
        out.push(len as u8);
    }
    out.extend_from_slice(content);
    out
}

fn der_seq(content: &[u8]) -> Vec<u8> {
    der_tlv(0x30, content)
}

fn der_set(content: &[u8]) -> Vec<u8> {
    der_tlv(0x31, content)
}

fn der_explicit(tag_num: u8, content: &[u8]) -> Vec<u8> {
    der_tlv(0xa0 | tag_num, content)
}

fn der_oid(oid_bytes: &[u8]) -> Vec<u8> {
    der_tlv(0x06, oid_bytes)
}

fn der_name_cn(cn: &str) -> Vec<u8> {
    let atv = der_seq(&[der_oid(OID_COMMON_NAME), der_tlv(0x0c, cn.as_bytes())].concat());
    der_seq(&der_set(&atv))
}

fn der_ec_spki(sec1_uncompressed: &[u8]) -> Vec<u8> {
    let alg = der_seq(&[der_oid(OID_EC_PUBLIC_KEY), der_oid(OID_PRIME256V1)].concat());
    let mut bits = Vec::with_capacity(1 + sec1_uncompressed.len());
    bits.push(0x00);
    bits.extend_from_slice(sec1_uncompressed);
    der_seq(&[alg, der_tlv(0x03, &bits)].concat())
}

fn der_utc_time(dt: DateTime<Utc>) -> Vec<u8> {
    let s = dt.format("%y%m%d%H%M%SZ").to_string();
    der_tlv(0x17, s.as_bytes())
}

fn der_extension(oid: &[u8], critical: bool, value: &[u8]) -> Vec<u8> {
    let mut parts = der_oid(oid);
    if critical {
        parts.extend_from_slice(&[0x01, 0x01, 0xff]);
    }
    parts.extend_from_slice(&der_tlv(0x04, value));
    der_seq(&parts)
}

fn build_fallback_root_bundle() -> String {
    let mut bundle = String::new();
    for cert in webpki_root_certs::TLS_SERVER_ROOT_CERTS {
        if let Ok(pem) = pem_rfc7468::encode_string(
            "CERTIFICATE",
            pem_rfc7468::LineEnding::LF,
            cert.as_ref(),
        ) {
            bundle.push_str(&pem);
            if !bundle.ends_with('\n') {
                bundle.push('\n');
            }
        }
    }
    bundle
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_ca_and_mints_leaf_server_configs() {
        let ca = LocalCa::generate().unwrap();
        assert!(ca.ca_cert_pem().contains("BEGIN CERTIFICATE"));
        let cfg1 = ca.server_config_for_host("api.github.com").unwrap();
        let cfg2 = ca.server_config_for_host("127.0.0.1").unwrap();
        assert!(Arc::ptr_eq(&cfg1, &ca.server_config_for_host("api.github.com").unwrap()));
        assert!(!Arc::ptr_eq(&cfg1, &cfg2));
    }

    #[test]
    fn fallback_root_bundle_and_ca_files_include_roots_and_local_ca() {
        let fallback = build_fallback_root_bundle();
        let cert_count = fallback.matches("BEGIN CERTIFICATE").count();
        assert!(cert_count > 50, "expected Mozilla root CAs, got {cert_count}");

        let ca = LocalCa::generate().unwrap();
        let dir = std::env::temp_dir().join(format!("keepveil-ca-test-{}", uuid::Uuid::new_v4()));
        let paths = ca.write_ca_files(&dir).unwrap();
        let bundle = std::fs::read_to_string(&paths.ca_bundle_path).unwrap();
        assert!(bundle.contains(ca.ca_cert_pem()));
        assert!(bundle.matches("BEGIN CERTIFICATE").count() > 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

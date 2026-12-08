//! TLS for `ssl` (`modules/ssl.py`) and `urequests`' https: client sockets
//! with `rustls` (TLS 1.2 and 1.3; the cryptography from `ring`) on the OS's
//! TCP connections (`net`).
//!
//! As MicroPython's `ssl` (and the RP2040 port's), a server's certificate
//! isn't checked unless the script asks (`CERT_REQUIRED`): the connection
//! is encrypted, but a machine in the middle could pose as the server. With
//! `CERT_REQUIRED` the certificate must chain to Mozilla's root
//! certificates (`webpki-roots`, built in: the same on every OS), or to the
//! certificates the script gives (`cadata`: DER or PEM), and name the host.

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};

/// `CERT_NONE`: any certificate is taken, but the handshake's signatures
/// are still checked (the key exchange is the certificate's key's).
#[derive(Debug)]
struct AnyCertificate(Arc<CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// The certificates in `data`: PEM (`-----BEGIN CERTIFICATE-----` blocks)
/// or DER (one, or several one after the other, as MicroPython's `cadata`).
fn certificates(data: &[u8]) -> Result<Vec<CertificateDer<'static>>, String> {
    if data.windows(10).any(|w| w == b"-----BEGIN") {
        let found: Result<Vec<_>, _> = CertificateDer::pem_slice_iter(data).collect();
        return match found {
            Ok(certs) if !certs.is_empty() => Ok(certs),
            Ok(_) => Err("cadata: no certificate in the PEM text".into()),
            Err(e) => Err(format!("cadata: {e:?}")),
        };
    }
    let mut certs = Vec::new();
    let mut rest = data;
    while !rest.is_empty() {
        let len = der_len(rest).ok_or("cadata: not a DER certificate")?;
        certs.push(CertificateDer::from(rest[..len].to_vec()));
        rest = &rest[len..];
    }
    Ok(certs)
}

/// The length of the DER SEQUENCE at the start of `data`, its header too.
fn der_len(data: &[u8]) -> Option<usize> {
    if data.len() < 2 || data[0] != 0x30 {
        return None;
    }
    let (header, body) = match data[1] {
        n if n < 0x80 => (2, n as usize),
        n => {
            let count = (n & 0x7F) as usize;
            if count == 0 || count > 4 || data.len() < 2 + count {
                return None;
            }
            let body = data[2..2 + count]
                .iter()
                .fold(0usize, |len, &b| len << 8 | b as usize);
            (2 + count, body)
        }
    };
    let len = header + body;
    (len <= data.len()).then_some(len)
}

/// A client's settings: `verify` the server's certificate against Mozilla's
/// roots, or against `cadata`'s certificates when it has some.
pub fn client_config(verify: bool, cadata: &[u8]) -> Result<Arc<ClientConfig>, String> {
    // (deprecated in rustls 0.23.48 for having no post-quantum key exchange;
    // its other provider, aws-lc-rs, needs CMake and more C tooling on
    // every desktop CI target, where ring needs only a C compiler)
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?;
    let config = if verify {
        let mut roots = RootCertStore::empty();
        if cadata.is_empty() {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        } else {
            for cert in certificates(cadata)? {
                roots
                    .add(cert)
                    .map_err(|e| format!("cadata: a certificate it can't use ({e})"))?;
            }
        }
        builder.with_root_certificates(roots).with_no_client_auth()
    } else {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
            .with_no_client_auth()
    };
    Ok(Arc::new(config))
}

/// The server's name for the handshake: `host` (a name goes out as SNI, and
/// a checked certificate must have it), or its IP when no name is given.
pub fn server_name(host: &str, ip: std::net::IpAddr) -> Result<ServerName<'static>, String> {
    if host.is_empty() {
        return Ok(ServerName::IpAddress(ip.into()));
    }
    ServerName::try_from(host.to_string()).map_err(|_| format!("server_hostname '{host}'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn der_lengths_and_cadata() {
        assert_eq!(der_len(&[0x30, 0x03, 1, 2, 3, 9]), Some(5));
        assert_eq!(der_len(&[0x30, 0x82, 0x00, 0x01, 7]), Some(5));
        assert_eq!(der_len(&[0x30, 0x05, 1]), None);
        assert_eq!(der_len(&[0x04, 0x00]), None);
        let two = [0x30, 0x01, 0xAA, 0x30, 0x00];
        assert_eq!(certificates(&two).unwrap().len(), 2);
        assert!(certificates(b"junk").is_err());
        assert!(certificates(b"-----BEGIN NOTHING-----\n-----END NOTHING-----\n").is_err());
        assert!(client_config(true, b"").is_ok());
        assert!(client_config(false, b"").is_ok());
        assert!(server_name("", [127, 0, 0, 1].into()).is_ok());
        assert!(server_name("example.com", [127, 0, 0, 1].into()).is_ok());
        assert!(server_name("bad name!", [127, 0, 0, 1].into()).is_err());
    }

    /// The test CA (`tests/tls`) as PEM and as DER: the same certificate,
    /// and roots `client_config` takes.
    #[test]
    fn pem_and_der_cadata() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tls");
        let der = std::fs::read(dir.join("ca.der")).unwrap();
        let pem = std::fs::read(dir.join("ca.pem")).unwrap();
        assert_eq!(certificates(&pem).unwrap(), certificates(&der).unwrap());
        assert_eq!(
            certificates(&[der.clone(), der.clone()].concat())
                .unwrap()
                .len(),
            2
        );
        assert!(client_config(true, &pem).is_ok());
        assert!(client_config(true, &der[..der.len() - 1]).is_err());
    }
}

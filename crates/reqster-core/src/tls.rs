//! Configuración TLS (rustls con ring) compartida por WebSocket y gRPC.

use std::sync::Arc;

use base64::Engine as _;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WantsClientCert;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, ConfigBuilder, DigitallySignedStruct, SignatureScheme};

use crate::model::ClientCert;

/// Certificado de cliente ya leído: la cadena y la clave privada.
#[derive(Debug)]
pub struct ClientIdentity {
    pub chain: Vec<CertificateDer<'static>>,
    pub key: PrivateKeyDer<'static>,
}

impl Clone for ClientIdentity {
    fn clone(&self) -> Self {
        Self {
            chain: self.chain.clone(),
            key: self.key.clone_key(),
        }
    }
}

/// `~/algo` pasa a la carpeta personal.
pub fn expand_path(p: &str) -> std::path::PathBuf {
    let p = p.trim();
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = directories::BaseDirs::new() {
            return home.home_dir().join(rest);
        }
    }
    std::path::PathBuf::from(p)
}

fn read(path: &str, what: &str) -> Result<Vec<u8>, String> {
    std::fs::read(expand_path(path)).map_err(|e| format!("No se pudo leer {what} {}", crate::errores::io_message(path, &e)))
}

/// Lee el certificado de cliente: un archivo PFX/P12 con su contraseña, o
/// un certificado PEM (o DER) con su clave PEM. Si no hay archivo de clave,
/// se busca la clave dentro del archivo del certificado.
pub fn load_identity(c: &ClientCert) -> Result<ClientIdentity, String> {
    if !c.pfx_path.trim().is_empty() {
        let data = read(&c.pfx_path, "el archivo PFX")?;
        let ks = p12_keystore::KeyStore::from_pkcs12(&data, &c.passphrase, p12_keystore::Pkcs12ImportPolicy::Relaxed)
            .map_err(|e| format!("No se pudo abrir el PFX (¿la contraseña es correcta?): {e}"))?;
        let (_, kc) = ks.private_key_chain().ok_or("El PFX no trae una clave privada.")?;
        let chain: Vec<CertificateDer<'static>> =
            kc.certs().iter().map(|c| CertificateDer::from(c.as_der().to_vec())).collect();
        if chain.is_empty() {
            return Err("El PFX no trae el certificado.".into());
        }
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(kc.key().as_der().to_vec()));
        return Ok(ClientIdentity { chain, key });
    }
    if c.cert_path.trim().is_empty() {
        return Err("Falta el archivo del certificado.".into());
    }
    let cert_data = read(&c.cert_path, "el certificado")?;
    let mut chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&cert_data)
        .collect::<Result<_, _>>()
        .map_err(|e| format!("El certificado no se pudo leer: {e}"))?;
    if chain.is_empty() {
        if cert_data.first() == Some(&0x30) {
            chain.push(CertificateDer::from(cert_data.clone()));
        } else {
            return Err("El archivo del certificado no tiene ningún certificado PEM.".into());
        }
    }
    if chain.first().is_some_and(|c| is_v1(c.as_ref())) {
        return Err("El certificado es X.509 versión 1 y no se acepta en TLS. Hace falta uno versión 3 (con extensiones).".into());
    }
    let key_data = if c.key_path.trim().is_empty() { cert_data } else { read(&c.key_path, "la clave")? };
    if String::from_utf8_lossy(&key_data).contains("ENCRYPTED PRIVATE KEY") {
        return Err("La clave está cifrada con contraseña. Usá un archivo PFX o una clave sin cifrar.".into());
    }
    let key = match PrivateKeyDer::from_pem_slice(&key_data) {
        Ok(k) => k,
        Err(_) if key_data.first() == Some(&0x30) => PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_data)),
        Err(_) => return Err("No se encontró la clave privada (PEM).".into()),
    };
    Ok(ClientIdentity { chain, key })
}

/// Salta el encabezado DER (etiqueta y largo) y devuelve el contenido.
fn der_inner(d: &[u8]) -> Option<&[u8]> {
    let len_byte = *d.get(1)?;
    let (len, start) = if len_byte < 0x80 {
        (len_byte as usize, 2)
    } else {
        let n = (len_byte & 0x7f) as usize;
        if n == 0 || n > 4 {
            return None;
        }
        let mut l = 0usize;
        for i in 0..n {
            l = (l << 8) | *d.get(2 + i)? as usize;
        }
        (l, 2 + n)
    };
    d.get(start..start.checked_add(len)?)
}

/// Un certificado X.509 v1 no trae la versión explícita ([0]) al principio
/// de los datos firmados; rustls no los acepta.
fn is_v1(der: &[u8]) -> bool {
    match der_inner(der).and_then(der_inner) {
        Some(tbs) => tbs.first() != Some(&0xA0),
        None => false,
    }
}

fn pem_block(label: &str, der: &[u8], out: &mut String) {
    out.push_str(&format!("-----BEGIN {label}-----\n"));
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
}

/// La identidad en PEM (certificados y clave), como la pide el cliente HTTP.
pub fn identity_pem(id: &ClientIdentity) -> Vec<u8> {
    let mut out = String::new();
    for c in &id.chain {
        pem_block("CERTIFICATE", c.as_ref(), &mut out);
    }
    let (label, der) = match &id.key {
        PrivateKeyDer::Pkcs1(k) => ("RSA PRIVATE KEY", k.secret_pkcs1_der()),
        PrivateKeyDer::Sec1(k) => ("EC PRIVATE KEY", k.secret_sec1_der()),
        PrivateKeyDer::Pkcs8(k) => ("PRIVATE KEY", k.secret_pkcs8_der()),
        _ => ("PRIVATE KEY", &[][..]),
    };
    pem_block(label, der, &mut out);
    out.into_bytes()
}

fn finish(b: ConfigBuilder<ClientConfig, WantsClientCert>, id: Option<&ClientIdentity>) -> Result<ClientConfig, String> {
    match id {
        Some(id) => b
            .with_client_auth_cert(id.chain.clone(), id.key.clone_key())
            .map_err(|e| format!("El certificado de cliente no sirve: {e}")),
        None => Ok(b.with_no_client_auth()),
    }
}

/// Arma un `ClientConfig` que verifica con los certificados del sistema. Si `verify` es `false`
/// acepta cualquier certificado (útil para servidores de desarrollo). Con
/// `identity` se presenta ese certificado de cliente (TLS mutuo).
#[allow(deprecated)]
pub fn client_config(verify: bool, alpn: &[&[u8]], identity: Option<&ClientIdentity>) -> Result<Arc<ClientConfig>, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .expect("versiones TLS");
    let mut cfg = if verify {
        // como el cliente HTTP: certificados del sistema, y si no se pueden
        // leer, las raíces de webpki
        match rustls_platform_verifier::Verifier::new(provider.clone()) {
            Ok(v) => finish(builder.dangerous().with_custom_certificate_verifier(Arc::new(v)), identity)?,
            Err(_) => {
                let roots = rustls::RootCertStore {
                    roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
                };
                finish(builder.with_root_certificates(roots), identity)?
            }
        }
    } else {
        finish(builder.dangerous().with_custom_certificate_verifier(Arc::new(NoVerify(provider))), identity)?
    };
    cfg.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    Ok(Arc::new(cfg))
}

/// Config TLS para un destino, con el certificado de cliente que le toque.
pub fn config_for(verify: bool, alpn: &[&[u8]], cert: Option<&ClientCert>) -> Result<Arc<ClientConfig>, String> {
    let id = cert.map(load_identity).transpose()?;
    client_config(verify, alpn, id.as_ref())
}

#[derive(Debug)]
struct NoVerify(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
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
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detecta_certificados_v1() {
        // SEQUENCE { SEQUENCE { [0] { INTEGER 2 } ... } }: versión 3.
        let v3 = [0x30, 0x07, 0x30, 0x05, 0xA0, 0x03, 0x02, 0x01, 0x02];
        // SEQUENCE { SEQUENCE { INTEGER (número de serie) } }: versión 1.
        let v1 = [0x30, 0x05, 0x30, 0x03, 0x02, 0x01, 0x07];
        assert!(!is_v1(&v3));
        assert!(is_v1(&v1));
        assert!(!is_v1(&[0x30]));
        // Largo en forma extendida.
        let mut long = vec![0x30, 0x81, 0x83, 0x30, 0x81, 0x80, 0xA0];
        long.resize(6 + 0x80, 0);
        assert!(!is_v1(&long));
    }
}

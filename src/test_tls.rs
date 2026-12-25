//! Loopback TLS servers shared by the search and proxy tests.

/// Serve a generated certificate with the protocols requested by this fixture.
pub(crate) fn acceptor(
    cert: &rcgen::CertifiedKey<rcgen::KeyPair>,
    protocols: &[&[u8]],
) -> tokio_rustls::TlsAcceptor {
    // Use the provider already linked by the test clients. These loopback
    // fixtures test certificate trust and ALPN, not post-quantum key exchange.
    #[allow(
        deprecated,
        reason = "ring is the only enabled rustls provider in these tests"
    )]
    let provider = rustls::crypto::ring::default_provider();
    let key = rustls_pki_types::PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into());
    let mut config = rustls::ServerConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .expect("test TLS versions")
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.der().clone()], key)
        .expect("test certificate");
    config.alpn_protocols = protocols.iter().map(|p| p.to_vec()).collect();
    tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config))
}

//! Post-quantum TLS for every connection that leaves the machine (SPEC §18).
//!
//! The key exchange is hybrid: X25519MLKEM768, classical X25519 and the
//! ML-KEM-768 key encapsulation (FIPS 203) together, so a recording of the
//! traffic stays sealed against a future quantum computer while X25519 still
//! holds if ML-KEM falls. It is offered first; a server that does not speak
//! it gets X25519 instead, as before. The provider is aws-lc-rs: rustls's
//! default `ring` provider has no ML-KEM.
//!
//! One `ClientConfig` per process, shared by every client Cork builds: the
//! hooks' and the server's HTTPS (ureq, reqwest) and the protocol's own
//! WebSocket (`ws_client`).

use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rustls::crypto::aws_lc_rs::{self, kx_group};
use rustls::crypto::CryptoProvider;

/// The hybrid group's IANA name: what `probe` reports when it was agreed.
pub const PQ_GROUP: &str = "X25519MLKEM768";

/// aws-lc-rs with the hybrid group first, then the classical ones a server
/// without it can still agree to.
pub fn provider() -> CryptoProvider {
    let mut provider = aws_lc_rs::default_provider();
    provider.kx_groups = vec![kx_group::X25519MLKEM768, kx_group::X25519, kx_group::SECP256R1, kx_group::SECP384R1];
    provider
}

/// The client config every Cork connection uses: the provider above, TLS
/// 1.3 and 1.2, the Mozilla roots (webpki-roots, as ureq had them), no
/// client certificate.
pub fn client_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider()))
                .with_safe_default_protocol_versions()
                .expect("aws-lc-rs supports TLS 1.3 and 1.2")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

/// Connect to `host:port`, finish a TLS handshake with `client_config`, and
/// say which key exchange group the server agreed to (`PQ_GROUP` when the
/// connection is post-quantum). `cork status` shows it.
pub fn probe(host: &str, port: u16, timeout: Duration) -> Result<String, String> {
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("{host}: {e}"))?
        .next()
        .ok_or_else(|| format!("{host}: no address"))?;
    let mut sock = TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("{host}: {e}"))?;
    let _ = sock.set_read_timeout(Some(timeout));
    let _ = sock.set_write_timeout(Some(timeout));
    let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|e| format!("{host}: {e}"))?;
    let mut conn = rustls::ClientConnection::new(client_config(), name).map_err(|e| e.to_string())?;
    while conn.is_handshaking() {
        conn.complete_io(&mut sock).map_err(|e| format!("{host}: {e}"))?;
    }
    let group = conn
        .negotiated_key_exchange_group()
        .map(|g| format!("{:?}", g.name()))
        .unwrap_or_else(|| "none".to_string());
    // a clean close, so the server logs no reset
    conn.send_close_notify();
    let _ = conn.complete_io(&mut sock);
    Ok(group)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hybrid_group_is_offered_first() {
        let groups: Vec<String> = provider().kx_groups.iter().map(|g| format!("{:?}", g.name())).collect();
        assert_eq!(groups.first().map(String::as_str), Some(PQ_GROUP), "{groups:?}");
        assert!(groups.iter().any(|g| g == "X25519"), "a classical fallback stays: {groups:?}");
        let config = client_config();
        assert!(Arc::ptr_eq(&config, &client_config()), "one config per process");
        assert_eq!(format!("{:?}", config.crypto_provider().kx_groups[0].name()), PQ_GROUP);
    }

    /// Against a real server that speaks it (Cork's own). Off by default:
    /// the network. `cargo test -p cork-protocol --features pq-tls -- --ignored`
    #[test]
    #[ignore]
    fn corks_servers_agree_to_the_hybrid_group() {
        for host in ["mcp.corkcli.com", "corkcli.com"] {
            assert_eq!(probe(host, 443, Duration::from_secs(10)).unwrap(), PQ_GROUP, "{host}");
        }
    }
}

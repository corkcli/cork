//! Every HTTPS client the server builds, from Cork's post-quantum TLS
//! (cork_protocol::tls: rustls on aws-lc-rs, the hybrid X25519MLKEM768 key
//! exchange first, X25519 for a peer without it). The cloud's modules
//! (Stripe, GitHub, S3, email, ...) build theirs here too.

/// A ureq agent builder on Cork's TLS config.
pub fn ureq_builder() -> ureq::AgentBuilder {
    ureq::AgentBuilder::new().tls_config(cork_protocol::tls::client_config())
}

/// A reqwest client builder on the same config. reqwest takes the config by
/// value, and sets no ALPN of its own on it: HTTP/1.1.
#[cfg(feature = "cloud")]
pub fn reqwest_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder().use_preconfigured_tls((*cork_protocol::tls::client_config()).clone())
}

/// The agent ureq's module-level calls (`ureq::get`, `ureq::post`) would
/// use, on Cork's TLS config: one per process, no timeout of its own, as
/// theirs.
#[allow(dead_code)] // the cloud modules use it
pub fn agent() -> ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| ureq_builder().build()).clone()
}

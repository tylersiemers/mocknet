//! Host keys derived from the fleet seed, so that none need to be stored.

use russh::keys::PrivateKey;
use russh::keys::ssh_key::private::Ed25519Keypair;
use sha2::{Digest, Sha256};

/// The same seed and device ID always give the same key.
pub fn derive(seed: u64, device_id: u32) -> PrivateKey {
    let mut hash = Sha256::new();
    hash.update(b"mocknet host key v1\0");
    hash.update(seed.to_be_bytes());
    hash.update(device_id.to_be_bytes());
    Ed25519Keypair::from_seed(&hash.finalize().into()).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::HashAlg;

    #[test]
    fn keys_are_stable_and_distinct() {
        let fingerprint = |seed, id| derive(seed, id).fingerprint(HashAlg::Sha256).to_string();
        assert_eq!(fingerprint(1, 1), fingerprint(1, 1));
        assert_ne!(fingerprint(1, 1), fingerprint(1, 2));
        assert_ne!(fingerprint(1, 1), fingerprint(2, 1));
    }
}

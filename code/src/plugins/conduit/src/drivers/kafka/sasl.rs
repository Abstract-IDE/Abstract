//! SASL client messages: PLAIN (RFC 4616) and SCRAM-SHA-256/512 (RFC 5802,
//! RFC 7677). The exchange itself (SaslHandshake, SaslAuthenticate) is in
//! [`crate::drivers::kafka::conn`].

use std::num::NonZeroU32;

use crate::core::{Error, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use ring::{digest, hmac, pbkdf2, rand::SecureRandom};

use crate::drivers::kafka::config::Mechanism;

/// PLAIN's single message: `\0user\0password`.
pub(crate) fn plain(user: &str, password: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(user.len() + password.len() + 2);
    out.push(0);
    out.extend_from_slice(user.as_bytes());
    out.push(0);
    out.extend_from_slice(password.as_bytes());
    out
}

/// A SCRAM exchange, client side: [`Scram::first`], then
/// [`Scram::respond`] to the server's first message, then
/// [`Scram::verify`] the server's final message.
pub(crate) struct Scram {
    sha512: bool,
    password: String,
    first_bare: String,
    nonce: String,
    /// The server signature expected in its final message.
    server_signature: Option<Vec<u8>>,
}

impl Scram {
    /// Start an exchange for `user` with a fresh random nonce.
    pub(crate) fn new(mechanism: Mechanism, user: &str, password: &str) -> Result<Self> {
        let mut raw = [0u8; 24];
        ring::rand::SystemRandom::new().fill(&mut raw).map_err(|_| Error::other("SCRAM: no randomness"))?;
        Ok(Self::with_nonce(mechanism, user, password, &B64.encode(raw)))
    }

    fn with_nonce(mechanism: Mechanism, user: &str, password: &str, nonce: &str) -> Self {
        let name = user.replace('=', "=3D").replace(',', "=2C");
        Self {
            sha512: mechanism == Mechanism::ScramSha512,
            password: password.to_owned(),
            first_bare: format!("n={name},r={nonce}"),
            nonce: nonce.to_owned(),
            server_signature: None,
        }
    }

    /// The client's first message.
    pub(crate) fn first(&self) -> String {
        format!("n,,{}", self.first_bare)
    }

    /// The client's final message (with its proof), answering the server's
    /// first message.
    pub(crate) fn respond(&mut self, server_first: &str) -> Result<String> {
        let bad = |why: &str| Error::connection(format!("SCRAM: {why} in server message {server_first:?}"));
        let mut nonce = None;
        let mut salt = None;
        let mut iterations = None;
        for attr in server_first.split(',') {
            match attr.split_once('=') {
                Some(("r", v)) => nonce = Some(v),
                Some(("s", v)) => salt = Some(B64.decode(v).map_err(|_| bad("bad salt"))?),
                Some(("i", v)) => iterations = v.parse::<u32>().ok().and_then(NonZeroU32::new),
                Some(("e", v)) => return Err(Error::connection(format!("SCRAM: server refused: {v}"))),
                _ => {},
            }
        }
        let nonce = nonce.ok_or_else(|| bad("no nonce"))?;
        if !nonce.starts_with(&self.nonce) || nonce.len() == self.nonce.len() {
            return Err(bad("wrong nonce"));
        }
        let salt = salt.ok_or_else(|| bad("no salt"))?;
        let iterations = iterations.ok_or_else(|| bad("no iteration count"))?;

        let (algo, hash, len) = if self.sha512 {
            (pbkdf2::PBKDF2_HMAC_SHA512, &digest::SHA512, 64)
        } else {
            (pbkdf2::PBKDF2_HMAC_SHA256, &digest::SHA256, 32)
        };
        let mac = if self.sha512 { hmac::HMAC_SHA512 } else { hmac::HMAC_SHA256 };
        let mut salted = vec![0u8; len];
        pbkdf2::derive(algo, iterations, &salt, self.password.as_bytes(), &mut salted);
        let salted = hmac::Key::new(mac, &salted);
        let client_key = hmac::sign(&salted, b"Client Key");
        let stored_key = digest::digest(hash, client_key.as_ref());

        let without_proof = format!("c=biws,r={nonce}");
        let auth_message = format!("{},{server_first},{without_proof}", self.first_bare);
        let signature = hmac::sign(&hmac::Key::new(mac, stored_key.as_ref()), auth_message.as_bytes());
        let proof: Vec<u8> = client_key.as_ref().iter().zip(signature.as_ref()).map(|(a, b)| a ^ b).collect();

        let server_key = hmac::sign(&salted, b"Server Key");
        let server_signature = hmac::sign(&hmac::Key::new(mac, server_key.as_ref()), auth_message.as_bytes());
        self.server_signature = Some(server_signature.as_ref().to_vec());
        Ok(format!("{without_proof},p={}", B64.encode(proof)))
    }

    /// Check the server's final message proves it knows the password too.
    pub(crate) fn verify(&self, server_final: &str) -> Result<()> {
        if let Some(e) = server_final.strip_prefix("e=") {
            return Err(Error::connection(format!("SCRAM: authentication failed: {e}")));
        }
        let given = server_final.split(',').find_map(|a| a.strip_prefix("v=")).and_then(|v| B64.decode(v).ok());
        match (&self.server_signature, given) {
            (Some(expected), Some(given)) if *expected == given => Ok(()),
            _ => Err(Error::connection("SCRAM: the server's signature doesn't match (wrong server?)")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_message() {
        assert_eq!(plain("u", "p"), b"\0u\0p");
    }

    /// RFC 7677, section 3.
    #[test]
    fn scram_sha256_rfc7677() {
        let mut s = Scram::with_nonce(Mechanism::ScramSha256, "user", "pencil", "rOprNGfwEbeRWgbNEkqO");
        assert_eq!(s.first(), "n,,n=user,r=rOprNGfwEbeRWgbNEkqO");
        let fin = s
            .respond("r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096")
            .unwrap();
        assert_eq!(
            fin,
            "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ="
        );
        assert!(s.verify("v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=").is_ok());
        assert!(s.verify("v=AAAA").is_err());
        assert!(s.verify("e=invalid-proof").is_err());
    }

    #[test]
    fn scram_rejects_bad_server_messages() {
        let mut s = Scram::with_nonce(Mechanism::ScramSha512, "a=b,c", "p", "abc");
        assert_eq!(s.first(), "n,,n=a=3Db=2Cc,r=abc");
        assert!(s.respond("r=xyz123,s=AAAA,i=4096").is_err(), "foreign nonce");
        assert!(s.respond("r=abc,s=AAAA,i=4096").is_err(), "nonce not extended");
        assert!(s.respond("r=abcdef,i=4096").is_err(), "no salt");
        assert!(s.respond("r=abcdef,s=AAAA,i=0").is_err(), "zero iterations");
        assert!(s.respond("e=unknown-user").is_err());
        assert!(s.respond("r=abcdef,s=AAAA,i=16").unwrap().starts_with("c=biws,r=abcdef,p="));
        assert!(Scram::new(Mechanism::ScramSha256, "u", "p").unwrap().first().starts_with("n,,n=u,r="));
    }
}

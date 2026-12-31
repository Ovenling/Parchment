//! A transport grant can move an opaque snapshot but cannot open or mint one.
//! The keyed revision is stable across processes. A fresh random nonce keeps
//! independent encryptions of the same revision independent on the wire.
use super::*;
use ring::{
    aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey},
    digest, hmac,
    signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey},
};

const SIGNATURE_LEN: usize = 64;

pub(super) const OVERHEAD: usize = 16 + 12 + SIGNATURE_LEN;

#[derive(Clone)]
pub(crate) struct Packet {
    pub stamp: Id,
    /// Ciphertext, authentication tag, nonce and signature.
    pub bytes: Vec<u8>,
}

impl Packet {
    pub(super) fn check_size(&self) -> Result<()> {
        ensure!(
            (OVERHEAD + 1..=MAX_PACKET).contains(&self.bytes.len()),
            "Invalid sealed snapshot size"
        );
        Ok(())
    }

    // Sign a domain-separated digest so the signed input has a small
    // fixed size even for a workspace with very large attachments.
    fn signed_digest(&self, id: Id, payload_len: usize) -> digest::Digest {
        let mut digest = digest::Context::new(&digest::SHA256);
        digest.update(b"Parchment/sync/v3/sealed");
        digest.update(id.as_bytes());
        digest.update(self.stamp.as_bytes());
        digest.update(&self.bytes[..payload_len]);
        digest.finish()
    }

    pub(super) fn verify(&self, id: Id, verifier: &[u8; 32]) -> Result<()> {
        self.check_size()?;
        let end = self.bytes.len() - SIGNATURE_LEN;
        UnparsedPublicKey::new(&ED25519, verifier)
            .verify(self.signed_digest(id, end).as_ref(), &self.bytes[end..])
            .map_err(|_| anyhow::anyhow!("Invalid sync snapshot signature"))
    }
}

pub(super) struct Cipher {
    id: Id,
    revision_key: hmac::Key,
    encryption_key: LessSafeKey,
    signer: Ed25519KeyPair,
}

impl Cipher {
    pub fn new(id: Id, secret: Option<&Token>) -> Result<Self> {
        let master = hmac::Key::new(hmac::HMAC_SHA256, &secret.context(REPAIR)?.0);
        // Independent, domain-separated keys derived from a 256-bit random secret.
        let derive = |purpose: &[u8]| {
            let mut ctx = hmac::Context::with_key(&master);
            ctx.update(b"Parchment/sync/v3/");
            ctx.update(purpose);
            ctx.update(id.as_bytes());
            ctx.sign()
        };
        Ok(Self {
            id,
            signer: Ed25519KeyPair::from_seed_unchecked(derive(b"sign").as_ref())
                .map_err(|_| anyhow::anyhow!("Invalid signing key"))?,
            revision_key: hmac::Key::new(hmac::HMAC_SHA256, derive(b"revision").as_ref()),
            encryption_key: LessSafeKey::new(
                UnboundKey::new(&CHACHA20_POLY1305, derive(b"snapshot").as_ref())
                    .map_err(|_| anyhow::anyhow!("Invalid sync key"))?,
            ),
        })
    }

    pub fn verifier(&self) -> [u8; 32] {
        let mut public = [0; 32];
        public.copy_from_slice(self.signer.public_key().as_ref());
        public
    }

    pub fn stamp(&self, compressed: &[u8]) -> Id {
        let hash = hmac::sign(&self.revision_key, compressed);
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&hash.as_ref()[..16]);
        Id::from_bytes(bytes)
    }

    fn aad(&self, stamp: Id) -> Aad<[u8; 33]> {
        let mut bytes = [0; 33];
        bytes[0] = 3; // Sealed record version, independent of the wire handshake.
        bytes[1..17].copy_from_slice(self.id.as_bytes());
        bytes[17..].copy_from_slice(stamp.as_bytes());
        Aad::from(bytes)
    }

    pub(crate) fn seal(&self, mut bytes: Vec<u8>) -> Result<Packet> {
        ensure!(
            (1..=MAX_WIRE).contains(&bytes.len()),
            "Invalid sync snapshot size"
        );
        let stamp = self.stamp(&bytes);
        let mut nonce = [0u8; 12];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| anyhow::anyhow!("Cannot generate a sync nonce"))?;
        self.encryption_key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                self.aad(stamp),
                &mut bytes,
            )
            .map_err(|_| anyhow::anyhow!("Could not seal sync snapshot"))?;
        // Append metadata to avoid shifting the whole ciphertext.
        bytes.extend_from_slice(&nonce);
        let mut packet = Packet { stamp, bytes };
        let signature = self
            .signer
            .sign(packet.signed_digest(self.id, packet.bytes.len()).as_ref());
        packet.bytes.extend_from_slice(signature.as_ref());
        Ok(packet)
    }

    pub fn open(&self, packet: Packet) -> Result<Vec<u8>> {
        packet.verify(self.id, &self.verifier())?;
        let Packet { stamp, mut bytes } = packet;
        bytes.truncate(bytes.len() - SIGNATURE_LEN);
        let end = bytes.len() - 12;
        let nonce = Nonce::try_assume_unique_for_key(&bytes[end..])
            .map_err(|_| anyhow::anyhow!("Invalid sync nonce"))?;
        bytes.truncate(end);
        let plain = self
            .encryption_key
            .open_in_place(nonce, self.aad(stamp), &mut bytes)
            .map_err(|_| anyhow::anyhow!("Could not authenticate sync snapshot"))?;
        ensure!(self.stamp(plain) == stamp, "Mismatched sync revision");
        let len = plain.len();
        bytes.truncate(len);
        Ok(bytes)
    }
}

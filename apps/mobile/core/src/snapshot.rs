//! The files of a backup, as the Android core writes and reads them
//! (`wallet/autobackup.rs`): a snapshot of the wallet, a gzipped tar of its
//! database and the files kept beside it with its manifest, sealed with
//! XChaCha20-Poly1305 under a key of the seed and the network, its header
//! authenticated with it. The format and its rules, over bytes in memory
//! and no I/O, for the native wallet and the browser's to share: what is
//! read from and written to a folder, and the wallet's database, are the
//! app's.

use std::{
    collections::BTreeMap,
    io::Read,
    path::{Component, Path},
};

use anyhow::{anyhow, ensure, Context as _, Result};
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    XChaCha20Poly1305, XNonce,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The most files a bundle or snapshot holds.
pub const MAX_FILES: usize = 100_000;

/// A file of a bundle or snapshot as listed: its length and digest.
#[derive(Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub bytes: u64,
    pub sha256: String,
}

/// Whether `path` is a file a wallet's state may hold.
pub fn allowed(path: &Path) -> bool {
    if !path
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return false;
    }
    let parts = path.iter().filter_map(|p| p.to_str()).collect::<Vec<_>>();
    match parts.as_slice() {
        ["wallet.sqlite" | "app.json" | "contacts.json" | "contracts-change"] => true,
        ["contracts", id, file] => {
            id.len() == 64
                && id.bytes().all(|b| b.is_ascii_hexdigit())
                && file.len() <= 128
                && !file.ends_with(".new")
        }
        _ => false,
    }
}

pub const MAGIC: &[u8; 4] = b"LCAB";
pub const VERSION: u8 = 1;
pub const SNAPSHOT: u8 = 1;
pub const BLOB: u8 = 2;
pub const HEADER: usize = 4 + 1 + 1 + 8 + 8 + 4;
pub const NONCE: usize = 24;
pub const TAG: usize = 16;
/// The most bytes one file holds, sealed in one piece.
pub const MOST: usize = 64 * 1024 * 1024;
/// The most bytes a file of the folder takes, sealed: one larger is none
/// of a backup's.
pub const SEALED_MOST: usize = MOST + HEADER + NONCE + TAG;
pub const KIND: &str = "licash-auto-backup";
pub const FORMAT: u32 = 1;

pub fn tagged(tag: &str, parts: &[&[u8]]) -> [u8; 32] {
    let t = Sha256::digest(tag.as_bytes());
    let mut h = Sha256::new();
    h.update(t);
    h.update(t);
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

/// The keys of a wallet's backups, of its seed and network.
pub struct Keys {
    id: [u8; 8],
    key: [u8; 32],
}

/// A file opened: its header's kind and generation, and its contents.
pub struct Opened {
    pub kind: u8,
    pub generation: u64,
    pub plain: Vec<u8>,
}

impl Keys {
    pub fn of(seed: &[u8; 32], network: &str) -> Self {
        let id = tagged("licash/backup/folder", &[seed, network.as_bytes()]);
        Self {
            id: id[..8].try_into().expect("8 bytes"),
            key: tagged("licash/backup/key", &[seed, network.as_bytes()]),
        }
    }

    pub fn folder(&self) -> String {
        format!("Licash-{}", hex::encode(self.id))
    }

    pub fn blob_name(&self, sha256: &[u8; 32]) -> String {
        let name = tagged("licash/backup/blob", &[&self.key, sha256]);
        format!("b-{}.lcb", hex::encode(&name[..16]))
    }

    pub fn header(&self, kind: u8, generation: u64, writer: [u8; 4]) -> Vec<u8> {
        let mut h = Vec::with_capacity(HEADER + NONCE);
        h.extend_from_slice(MAGIC);
        h.push(VERSION);
        h.push(kind);
        h.extend_from_slice(&self.id);
        h.extend_from_slice(&generation.to_be_bytes());
        h.extend_from_slice(&writer);
        h
    }

    /// `plain` sealed under `nonce`, which is never used twice.
    pub fn seal_with(
        &self,
        kind: u8,
        generation: u64,
        writer: [u8; 4],
        nonce: [u8; NONCE],
        plain: &[u8],
    ) -> Result<Vec<u8>> {
        ensure!(plain.len() <= MOST, "too large to back up");
        let mut out = self.header(kind, generation, writer);
        let sealed = XChaCha20Poly1305::new((&self.key).into())
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: plain,
                    aad: &out,
                },
            )
            .map_err(|_| anyhow!("sealing a backup"))?;
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    /// The header of `bytes` if a file of these keys', unchecked else.
    pub fn peek(&self, bytes: &[u8]) -> Option<(u8, u64, [u8; 4])> {
        if bytes.len() < HEADER + NONCE + TAG || &bytes[..4] != MAGIC || bytes[6..14] != self.id {
            return None;
        }
        let generation = u64::from_be_bytes(bytes[14..22].try_into().ok()?);
        Some((bytes[5], generation, bytes[22..26].try_into().ok()?))
    }

    pub fn open(&self, bytes: &[u8]) -> Result<Opened> {
        let (kind, generation, _) = self.peek(bytes).context("not a backup of this wallet")?;
        ensure!(
            bytes[4] == VERSION,
            "a backup of a newer version of the app"
        );
        let (header, rest) = bytes.split_at(HEADER);
        let (nonce, sealed) = rest.split_at(NONCE);
        let nonce: [u8; NONCE] = nonce.try_into()?;
        let plain = XChaCha20Poly1305::new((&self.key).into())
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: sealed,
                    aad: header,
                },
            )
            .map_err(|_| anyhow!("a backup file cut short or altered"))?;
        Ok(Opened {
            kind,
            generation,
            plain,
        })
    }
}

pub fn sealed_len(plain: u64) -> u64 {
    (HEADER + NONCE + TAG) as u64 + plain
}

pub fn snapshot_name(generation: u64, writer: &[u8; 4]) -> String {
    format!("s-{generation:020}-{}.lcb", hex::encode(writer))
}

/// The most a snapshot's name says its generation is, for it to be read
/// as one: generations are a clock's milliseconds, far below it. Names are
/// anyone's who writes to the folder; one past it is no snapshot's.
pub const MOST_GENERATION: u64 = 1 << 53;

pub fn parse_snapshot(name: &str) -> Option<(u64, &str)> {
    let rest = name.strip_prefix("s-")?.strip_suffix(".lcb")?;
    let (generation, writer) = rest.split_once('-')?;
    (writer.len() == 8).then_some(())?;
    let generation = generation.parse().ok()?;
    (generation <= MOST_GENERATION).then_some((generation, writer))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub kind: String,
    pub format: u32,
    pub network: String,
    pub generation: u64,
    /// When made, in seconds since the epoch.
    pub made_at: u64,
    pub files: BTreeMap<String, Entry>,
    pub detached: Vec<Detached>,
}

/// A contract state kept as a blob: emptied in the snapshot's database.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Detached {
    pub table: String,
    /// The row's `id`, in hex.
    pub id: String,
    pub sha256: String,
    pub bytes: u64,
}

impl Detached {
    pub fn key(&self) -> (String, String) {
        (self.table.clone(), self.id.clone())
    }
}

/// A tar entry written as the wallet's files are: owner-only.
pub fn append<W: std::io::Write>(
    tar: &mut tar::Builder<W>,
    name: &str,
    bytes: &[u8],
) -> Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o600);
    header.set_cksum();
    tar.append_data(&mut header, name, bytes)?;
    Ok(())
}

/// The snapshot of `files`, `detached` the contract states set apart from
/// them, as a gzipped tar with its manifest in it.
pub fn pack(
    files: &[(String, Vec<u8>)],
    network: &str,
    generation: u64,
    made_at: u64,
    detached: Vec<Detached>,
) -> Result<Vec<u8>> {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut listed = BTreeMap::new();
    {
        let mut tar = tar::Builder::new(&mut gz);
        for (name, bytes) in files {
            listed.insert(
                name.clone(),
                Entry {
                    bytes: bytes.len() as u64,
                    sha256: hex::encode(Sha256::digest(bytes)),
                },
            );
            append(&mut tar, name, bytes)?;
        }
        let manifest = serde_json::to_vec(&Manifest {
            kind: KIND.into(),
            format: FORMAT,
            network: network.into(),
            generation,
            made_at,
            files: listed,
            detached,
        })?;
        append(&mut tar, "manifest.json", &manifest)?;
        tar.finish()?;
    }
    Ok(gz.finish()?)
}

/// A snapshot read whole, in memory.
pub struct Unpacked {
    pub manifest: Manifest,
    /// Each file, by its name in the archive.
    pub files: BTreeMap<String, Vec<u8>>,
}

/// The snapshot `bytes` of the wallet of `keys` on `network`: an error
/// unless all of it holds. Its files are as it lists them (their lengths and
/// digests), none unsafe or twice, the header's generation its manifest's,
/// and all of them no more than `most` bytes unpacked.
/// The contract states it sets apart (`detached`) are not put back.
pub fn unpack(keys: &Keys, bytes: &[u8], network: &str, most: u64) -> Result<Unpacked> {
    ensure!(bytes.len() <= SEALED_MOST, "too large");
    let opened = keys.open(bytes)?;
    ensure!(opened.kind == SNAPSHOT, "not a snapshot");
    let gz = flate2::read::GzDecoder::new(opened.plain.as_slice());
    let mut archive = tar::Archive::new(gz.take(most));
    let (mut files, mut manifest) = (BTreeMap::new(), None);
    let mut total = 0u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        ensure!(
            entry.header().entry_type().is_file(),
            "a snapshot contains a link or non-file entry"
        );
        let path = entry.path()?.into_owned();
        let size = entry.size();
        total = total.checked_add(size).context("snapshot size overflow")?;
        ensure!(
            total <= most && files.len() < MAX_FILES,
            "a snapshot too large"
        );
        let mut bytes = Vec::new();
        if path == Path::new("manifest.json") {
            ensure!(
                manifest.is_none() && size <= 4 * 1024 * 1024,
                "invalid snapshot manifest"
            );
            entry.read_to_end(&mut bytes)?;
            manifest = Some(bytes);
            continue;
        }
        ensure!(allowed(&path), "unsafe or unsupported state path");
        let name = path.to_str().context("non-UTF8 state path")?.to_owned();
        ensure!(!files.contains_key(&name), "duplicate state file");
        entry.read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == size, "truncated state file");
        files.insert(name, bytes);
    }
    let manifest: Manifest =
        serde_json::from_slice(&manifest.context("a snapshot without its manifest")?)?;
    ensure!(
        manifest.kind == KIND && manifest.format == FORMAT,
        "a backup of a newer version of the app"
    );
    ensure!(
        manifest.network == network && manifest.generation == opened.generation,
        "a snapshot whose header and contents disagree"
    );
    let actual: BTreeMap<String, Entry> = files
        .iter()
        .map(|(name, bytes)| {
            let entry = Entry {
                bytes: bytes.len() as u64,
                sha256: hex::encode(Sha256::digest(bytes)),
            };
            (name.clone(), entry)
        })
        .collect();
    ensure!(
        actual.contains_key("wallet.sqlite") && manifest.files == actual,
        "a snapshot's files are not as it lists them"
    );
    for name in ["app.json", "contacts.json"] {
        if let Some(bytes) = files.get(name) {
            serde_json::from_slice::<serde_json::Value>(bytes)?;
        }
    }
    Ok(Unpacked { manifest, files })
}

/// What a state bundle is of, in its manifest's `kind`: the desktop's
/// "Backup file", Android's full backup. A plain tar of the wallet's files,
/// not encrypted, holding the seed in its database.
pub const BUNDLE_KIND: &str = "licash-state-bundle";
/// The bundle's format: 2 keeps the contracts in `wallet.sqlite`, where format
/// 1 kept them in a `contracts.sqlite` of their own, which is restored no
/// more.
pub const BUNDLE_FORMAT: u32 = 2;

/// What a state bundle lists of itself.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleManifest {
    pub kind: String,
    pub format: u32,
    pub network: String,
    pub files: BTreeMap<String, Entry>,
}

/// The state bundle of `files`, a plain tar with its manifest in it, of the
/// wallet's `network`.
pub fn pack_bundle(files: &[(String, Vec<u8>)], network: &str) -> Result<Vec<u8>> {
    let mut tar = tar::Builder::new(Vec::new());
    let mut listed = BTreeMap::new();
    for (name, bytes) in files {
        listed.insert(
            name.clone(),
            Entry {
                bytes: bytes.len() as u64,
                sha256: hex::encode(Sha256::digest(bytes)),
            },
        );
        append(&mut tar, name, bytes)?;
    }
    let manifest = serde_json::to_vec(&BundleManifest {
        kind: BUNDLE_KIND.into(),
        format: BUNDLE_FORMAT,
        network: network.into(),
        files: listed,
    })?;
    ensure!(
        manifest.len() <= 4 * 1024 * 1024,
        "state bundle manifest is too large"
    );
    append(&mut tar, "manifest.json", &manifest)?;
    Ok(tar.into_inner()?)
}

/// The state bundle `bytes` read whole, in memory: an error unless all of it
/// holds. Its files are as it lists them (their lengths and digests), none
/// unsafe or twice, the JSON ones readable, and all of them no more than
/// `most` bytes. The network it says is its manifest's: the database it holds
/// is for the caller to check against.
pub fn unpack_bundle(
    bytes: &[u8],
    most: u64,
) -> Result<(BundleManifest, BTreeMap<String, Vec<u8>>)> {
    ensure!(bytes.len() as u64 <= most, "state bundle is too large");
    let mut archive = tar::Archive::new(bytes);
    let (mut files, mut manifest) = (BTreeMap::new(), None);
    let mut total = 0u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        ensure!(
            entry.header().entry_type().is_file(),
            "bundle contains a link or non-file entry"
        );
        let path = entry.path()?.into_owned();
        let size = entry.size();
        total = total.checked_add(size).context("bundle size overflow")?;
        ensure!(
            total <= most && files.len() < MAX_FILES,
            "state bundle is too large"
        );
        let mut bytes = Vec::new();
        if path == Path::new("manifest.json") {
            ensure!(
                manifest.is_none() && size <= 4 * 1024 * 1024,
                "invalid bundle manifest"
            );
            entry.read_to_end(&mut bytes)?;
            manifest = Some(bytes);
            continue;
        }
        ensure!(allowed(&path), "unsafe or unsupported state path");
        ensure!(
            !path.starts_with("contracts") || size <= 128 * 1024 * 1024,
            "contract state file is too large"
        );
        let name = path.to_str().context("non-UTF8 state path")?.to_owned();
        ensure!(!files.contains_key(&name), "duplicate state file");
        entry.read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == size, "truncated state file");
        files.insert(name, bytes);
    }
    let manifest: BundleManifest =
        serde_json::from_slice(&manifest.context("not a Licash state bundle")?)?;
    ensure!(
        manifest.kind == BUNDLE_KIND && manifest.format == BUNDLE_FORMAT,
        "unknown state bundle format"
    );
    let actual: BTreeMap<String, Entry> = files
        .iter()
        .map(|(name, bytes)| {
            let entry = Entry {
                bytes: bytes.len() as u64,
                sha256: hex::encode(Sha256::digest(bytes)),
            };
            (name.clone(), entry)
        })
        .collect();
    ensure!(
        actual.contains_key("wallet.sqlite") && manifest.files == actual,
        "state bundle checksum or file list mismatch"
    );
    for name in ["app.json", "contacts.json"] {
        if let Some(bytes) = files.get(name) {
            serde_json::from_slice::<serde_json::Value>(bytes)?;
        }
    }
    Ok((manifest, files))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> Keys {
        Keys::of(&[7; 32], "regtest")
    }

    fn sealed(files: &[(String, Vec<u8>)], generation: u64) -> Vec<u8> {
        let plain = pack(files, "regtest", generation, 1_000, Vec::new()).unwrap();
        keys()
            .seal_with(SNAPSHOT, generation, [1, 2, 3, 4], [9; NONCE], &plain)
            .unwrap()
    }

    #[test]
    fn a_snapshot_packed_and_sealed_unpacks_whole_in_memory() {
        let files = vec![
            ("wallet.sqlite".to_owned(), b"database".to_vec()),
            ("contacts.json".to_owned(), b"[]".to_vec()),
        ];
        let bytes = sealed(&files, 42);
        let unpacked = unpack(&keys(), &bytes, "regtest", 1 << 20).unwrap();
        assert_eq!(unpacked.manifest.generation, 42);
        assert_eq!(unpacked.manifest.made_at, 1_000);
        assert_eq!(unpacked.files["wallet.sqlite"], b"database");
        assert_eq!(unpacked.files["contacts.json"], b"[]");
        assert!(parse_snapshot(&snapshot_name(42, &[1, 2, 3, 4])).is_some());
    }

    #[test]
    fn a_snapshot_of_another_wallet_network_or_cut_short_is_refused_whole() {
        let files = vec![("wallet.sqlite".to_owned(), b"database".to_vec())];
        let bytes = sealed(&files, 7);
        assert!(unpack(&Keys::of(&[8; 32], "regtest"), &bytes, "regtest", 1 << 20).is_err());
        assert!(unpack(&keys(), &bytes, "signet", 1 << 20).is_err());
        assert!(unpack(&keys(), &bytes[..bytes.len() - 1], "regtest", 1 << 20).is_err());
        // Nothing past what may be unpacked.
        assert!(unpack(&keys(), &bytes, "regtest", 4).is_err());
        // A file no wallet keeps is no snapshot's.
        let strange = vec![
            ("wallet.sqlite".to_owned(), b"x".to_vec()),
            ("notes.txt".to_owned(), vec![]),
        ];
        assert!(unpack(&keys(), &sealed(&strange, 7), "regtest", 1 << 20).is_err());
        // The database is not optional.
        let none = vec![("contacts.json".to_owned(), b"[]".to_vec())];
        assert!(unpack(&keys(), &sealed(&none, 7), "regtest", 1 << 20).is_err());
    }

    #[test]
    fn a_state_bundle_packed_unpacks_whole_and_nothing_unlisted_or_unsafe_does() {
        let files = vec![
            ("wallet.sqlite".to_owned(), b"database".to_vec()),
            ("contacts.json".to_owned(), b"[]".to_vec()),
        ];
        let bundle = pack_bundle(&files, "regtest").unwrap();
        let (manifest, read) = unpack_bundle(&bundle, 1 << 20).unwrap();
        assert_eq!(
            (manifest.kind.as_str(), manifest.format),
            (BUNDLE_KIND, BUNDLE_FORMAT)
        );
        assert_eq!(manifest.network, "regtest");
        assert_eq!(read["wallet.sqlite"], b"database");
        // No more than may be unpacked, and the database is not optional.
        assert!(unpack_bundle(&bundle, 4).is_err());
        let none = pack_bundle(&[("contacts.json".to_owned(), b"[]".to_vec())], "regtest").unwrap();
        assert!(unpack_bundle(&none, 1 << 20).is_err());
        // A file no wallet keeps, or a JSON file that does not read.
        let strange = pack_bundle(
            &[
                ("wallet.sqlite".to_owned(), b"x".to_vec()),
                ("notes.txt".to_owned(), vec![]),
            ],
            "regtest",
        )
        .unwrap();
        assert!(unpack_bundle(&strange, 1 << 20).is_err());
        let torn = pack_bundle(
            &[
                ("wallet.sqlite".to_owned(), b"x".to_vec()),
                ("app.json".to_owned(), b"{".to_vec()),
            ],
            "regtest",
        )
        .unwrap();
        assert!(unpack_bundle(&torn, 1 << 20).is_err());
        // Cut short: not a bundle.
        assert!(unpack_bundle(&bundle[..bundle.len() - 700], 1 << 20).is_err());
    }
}

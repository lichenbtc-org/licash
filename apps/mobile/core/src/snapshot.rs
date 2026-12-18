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
    let mut files = BTreeMap::new();
    let (manifest, actual) = walk(gz.take(most), most, Policy::Snapshot, collect(&mut files))?;
    let manifest: Manifest = serde_json::from_slice(&manifest)?;
    ensure!(
        manifest.kind == KIND && manifest.format == FORMAT,
        "a backup of a newer version of the app"
    );
    ensure!(
        manifest.network == network && manifest.generation == opened.generation,
        "a snapshot whose header and contents disagree"
    );
    ensure!(
        actual.contains_key("wallet.sqlite") && manifest.files == actual,
        "a snapshot's files are not as it lists them"
    );
    readable(&files)?;
    Ok(Unpacked { manifest, files })
}

/// Whose words a reader of a state archive refuses in, and what it
/// allows: the snapshot's, read in memory, or the bundle's, read in memory
/// or written to disk by the phone.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Policy {
    Snapshot,
    Bundle,
}

struct Refusals {
    link: &'static str,
    overflow: &'static str,
    too_large: &'static str,
    manifest: &'static str,
    missing: &'static str,
}

impl Policy {
    fn refusals(self) -> Refusals {
        match self {
            Policy::Snapshot => Refusals {
                link: "a snapshot contains a link or non-file entry",
                overflow: "snapshot size overflow",
                too_large: "a snapshot too large",
                manifest: "invalid snapshot manifest",
                missing: "a snapshot without its manifest",
            },
            Policy::Bundle => Refusals {
                link: "bundle contains a link or non-file entry",
                overflow: "bundle size overflow",
                too_large: "state bundle is too large",
                manifest: "invalid bundle manifest",
                missing: "not a Licash state bundle",
            },
        }
    }
}

/// The files of the tar `reader` of a wallet's state, each handed to `take`
/// by its name to be kept as it sees fit, and the `Entry` it says of it: the
/// raw `manifest.json` and the files so found, once their paths are ones a
/// wallet keeps, none twice, none of a length its header does not give, and
/// the sizes the headers give no more than `most` in all. What the manifest
/// says of them is for the caller to check.
pub(crate) fn walk(
    reader: impl Read,
    most: u64,
    policy: Policy,
    mut take: impl FnMut(&str, &mut dyn Read) -> Result<Entry>,
) -> Result<(Vec<u8>, BTreeMap<String, Entry>)> {
    let words = policy.refusals();
    let mut archive = tar::Archive::new(reader);
    let (mut actual, mut manifest) = (BTreeMap::new(), None);
    let mut total = 0u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        ensure!(entry.header().entry_type().is_file(), "{}", words.link);
        let path = entry.path()?.into_owned();
        let size = entry.size();
        total = total.checked_add(size).context(words.overflow)?;
        ensure!(
            total <= most && actual.len() < MAX_FILES,
            "{}",
            words.too_large
        );
        if path == Path::new("manifest.json") {
            ensure!(
                manifest.is_none() && size <= 4 * 1024 * 1024,
                "{}",
                words.manifest
            );
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes)?;
            manifest = Some(bytes);
            continue;
        }
        ensure!(allowed(&path), "unsafe or unsupported state path");
        ensure!(
            policy == Policy::Snapshot
                || !path.starts_with("contracts")
                || size <= 128 * 1024 * 1024,
            "contract state file is too large"
        );
        let name = path.to_str().context("non-UTF8 state path")?.to_owned();
        ensure!(!actual.contains_key(&name), "duplicate state file");
        let found = take(&name, &mut entry)?;
        ensure!(found.bytes == size, "truncated state file");
        actual.insert(name, found);
    }
    Ok((manifest.context(words.missing)?, actual))
}

/// A `walk` closure keeping each file's bytes in `files`.
fn collect(
    files: &mut BTreeMap<String, Vec<u8>>,
) -> impl FnMut(&str, &mut dyn Read) -> Result<Entry> + '_ {
    |name, input| {
        let mut bytes = Vec::new();
        input.read_to_end(&mut bytes)?;
        let entry = Entry {
            bytes: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(&bytes)),
        };
        files.insert(name.to_owned(), bytes);
        Ok(entry)
    }
}

/// An error unless the JSON files among `files` read.
fn readable(files: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    for name in ["app.json", "contacts.json"] {
        if let Some(bytes) = files.get(name) {
            serde_json::from_slice::<serde_json::Value>(bytes)?;
        }
    }
    Ok(())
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
    let mut files = BTreeMap::new();
    let (manifest, actual) = walk(bytes, most, Policy::Bundle, collect(&mut files))?;
    let manifest: BundleManifest = serde_json::from_slice(&manifest)?;
    ensure!(
        manifest.kind == BUNDLE_KIND && manifest.format == BUNDLE_FORMAT,
        "unknown state bundle format"
    );
    ensure!(
        actual.contains_key("wallet.sqlite") && manifest.files == actual,
        "state bundle checksum or file list mismatch"
    );
    readable(&files)?;
    Ok((manifest, files))
}

/// Handcrafted tar archives, and the table of them every reader of a wallet's
/// state archive is pinned on: each reader's result for each, as it is.
#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;
    use serde_json::{json, Value};
    use std::io::Write as _;

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Flavor {
        Snapshot,
        Bundle,
    }

    pub(crate) const GENERATION: u64 = 42;
    pub(crate) const MOST_UNPACKED: u64 = 1 << 30;
    pub(crate) const CONTRACT_MOST: u64 = 128 * 1024 * 1024;

    pub(crate) fn keys() -> Keys {
        Keys::of(&[7; 32], "regtest")
    }

    #[derive(Clone)]
    pub(crate) struct Member {
        name: String,
        kind: tar::EntryType,
        declared: Option<u64>,
        body: Vec<u8>,
    }

    pub(crate) fn file(name: &str, body: &[u8]) -> Member {
        Member {
            name: name.into(),
            kind: tar::EntryType::Regular,
            declared: None,
            body: body.to_vec(),
        }
    }

    fn entry_of(name: &str, kind: tar::EntryType) -> Member {
        Member {
            kind,
            ..file(name, b"")
        }
    }

    /// A file whose header says `declared` bytes and whose archive ends after
    /// `body`: it must be the last member.
    pub(crate) fn short(name: &str, declared: u64, body: &[u8]) -> Member {
        Member {
            declared: Some(declared),
            ..file(name, body)
        }
    }

    pub(crate) fn tar_of(members: &[Member]) -> Vec<u8> {
        let mut out = Vec::new();
        for member in members {
            let size = member.declared.unwrap_or(member.body.len() as u64);
            let mut header = tar::Header::new_gnu();
            header.as_old_mut().name[..member.name.len()].copy_from_slice(member.name.as_bytes());
            header.set_entry_type(member.kind);
            header.set_size(size);
            header.set_mode(0o600);
            header.set_cksum();
            out.extend_from_slice(header.as_bytes());
            out.extend_from_slice(&member.body);
            if size > member.body.len() as u64 {
                return out;
            }
            out.resize(out.len().next_multiple_of(512), 0);
        }
        out.extend_from_slice(&[0; 1024]);
        out
    }

    /// `tar` gzipped and sealed as the snapshot of `GENERATION`.
    pub(crate) fn sealed_tar(tar: &[u8]) -> Vec<u8> {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(tar).unwrap();
        keys()
            .seal_with(
                SNAPSHOT,
                GENERATION,
                [1, 2, 3, 4],
                [9; NONCE],
                &gz.finish().unwrap(),
            )
            .unwrap()
    }

    fn listing(files: &[Member]) -> BTreeMap<String, Entry> {
        files
            .iter()
            .map(|m| {
                let entry = Entry {
                    bytes: m.body.len() as u64,
                    sha256: hex::encode(Sha256::digest(&m.body)),
                };
                (m.name.clone(), entry)
            })
            .collect()
    }

    /// The manifest listing `files`, as `flavor` writes it, after `tweak`.
    pub(crate) fn manifest_with(
        flavor: Flavor,
        files: &[Member],
        tweak: impl FnOnce(&mut Value),
    ) -> Member {
        let files = serde_json::to_value(listing(files)).unwrap();
        let mut value = match flavor {
            Flavor::Snapshot => json!({
                "kind": KIND, "format": FORMAT, "network": "regtest",
                "generation": GENERATION, "made_at": 1_000, "files": files,
                "detached": [],
            }),
            Flavor::Bundle => json!({
                "kind": BUNDLE_KIND, "format": BUNDLE_FORMAT, "network": "regtest",
                "files": files,
            }),
        };
        tweak(&mut value);
        file("manifest.json", value.to_string().as_bytes())
    }

    /// An archive of `count` files, the database and legacy contract files of
    /// no bytes, with a manifest of `flavor` listing the database alone.
    pub(crate) fn counted(flavor: Flavor, count: usize, manifest_first: bool) -> Vec<u8> {
        let db = file("wallet.sqlite", b"database");
        let manifest = manifest_with(flavor, std::slice::from_ref(&db), |_| {});
        let id = "ab".repeat(32);
        let mut members = vec![db];
        members.extend((1..count).map(|n| file(&format!("contracts/{id}/{n}"), b"")));
        if manifest_first {
            members.insert(0, manifest);
        } else {
            members.push(manifest);
        }
        tar_of(&members)
    }

    pub(crate) struct Case {
        pub(crate) label: &'static str,
        pub(crate) tar: Vec<u8>,
    }

    fn case(label: &'static str, members: Vec<Member>) -> Case {
        Case {
            label,
            tar: tar_of(&members),
        }
    }

    /// The archives of `flavor` to read: valid ones and each way to be not.
    pub(crate) fn cases(flavor: Flavor) -> Vec<Case> {
        let id = "ab".repeat(32);
        let legacy = format!("contracts/{id}/1-2");
        let big = format!("contracts/{id}/state");
        let db = || file("wallet.sqlite", b"database");
        let m = |files: &[Member]| manifest_with(flavor, files, |_| {});
        let sized = |size: usize| {
            let mut text = m(&[db()]).body;
            text.resize(size, b' ');
            file("manifest.json", &text)
        };
        let json_files = || vec![db(), file("app.json", b"{}"), file("contacts.json", b"[]")];
        let all = || {
            let mut all = json_files();
            all.push(file("contracts-change", b"change"));
            all.push(file(&legacy, b"state"));
            all
        };
        let with = |first: Vec<Member>, rest: Vec<Member>| {
            let mut all = first;
            all.extend(rest);
            all
        };
        let broken_app = || file("app.json", b"{");
        let broken_contacts = || file("contacts.json", b"[1,");
        let wrong_digest: fn(&mut Value) =
            |v| v["files"]["wallet.sqlite"]["sha256"] = "00".repeat(32).into();
        let mut cases = vec![
            case("database only, manifest last", vec![db(), m(&[db()])]),
            case("database only, manifest first", vec![m(&[db()]), db()]),
            case("every optional file", with(all(), vec![m(&all())])),
            case(
                "legacy contract file",
                vec![db(), file(&legacy, b"x"), m(&[db(), file(&legacy, b"x")])],
            ),
            case("manifest missing", vec![db()]),
            case("manifest twice", vec![db(), m(&[db()]), m(&[db()])]),
            case(
                "manifest malformed",
                vec![db(), file("manifest.json", b"{")],
            ),
            case(
                "manifest with an unknown field",
                vec![
                    db(),
                    manifest_with(flavor, &[db()], |v| v["extra"] = 1.into()),
                ],
            ),
            case("manifest of exactly 4 MiB", vec![db(), sized(4 << 20)]),
            case(
                "manifest one byte over 4 MiB",
                vec![db(), sized((4 << 20) + 1)],
            ),
            case(
                "symlink",
                vec![
                    db(),
                    entry_of("app.json", tar::EntryType::Symlink),
                    m(&[db()]),
                ],
            ),
            case(
                "directory",
                vec![
                    db(),
                    entry_of("contracts/", tar::EntryType::Directory),
                    m(&[db()]),
                ],
            ),
            case(
                "path with ..",
                vec![db(), file("../wallet.sqlite", b"x"), m(&[db()])],
            ),
            case(
                "absolute path",
                vec![db(), file("/wallet.sqlite", b"x"), m(&[db()])],
            ),
            case(
                "path of no wallet file",
                vec![db(), file("notes.txt", b"x"), m(&[db()])],
            ),
            case("duplicate name", vec![db(), db(), m(&[db()])]),
            case(
                "truncated payload",
                vec![m(&[db()]), short("wallet.sqlite", 100, b"short")],
            ),
            case(
                "no database",
                vec![
                    file("contacts.json", b"[]"),
                    m(&[file("contacts.json", b"[]")]),
                ],
            ),
            case(
                "file unlisted",
                vec![db(), file("contacts.json", b"[]"), m(&[db()])],
            ),
            case(
                "listed file missing",
                vec![db(), m(&[db(), file("contacts.json", b"[]")])],
            ),
            case(
                "wrong length",
                vec![
                    db(),
                    manifest_with(flavor, &[db()], |v| {
                        v["files"]["wallet.sqlite"]["bytes"] = 99.into()
                    }),
                ],
            ),
            case(
                "wrong digest",
                vec![db(), manifest_with(flavor, &[db()], wrong_digest)],
            ),
            case(
                "invalid app.json",
                vec![db(), broken_app(), m(&[db(), broken_app()])],
            ),
            case(
                "invalid contacts.json",
                vec![db(), broken_contacts(), m(&[db(), broken_contacts()])],
            ),
            case(
                "both JSON files invalid",
                vec![
                    db(),
                    broken_app(),
                    broken_contacts(),
                    m(&[db(), broken_app(), broken_contacts()]),
                ],
            ),
            case(
                "invalid app.json, manifest missing",
                vec![db(), broken_app()],
            ),
            case(
                "invalid app.json, manifest malformed",
                vec![db(), broken_app(), file("manifest.json", b"[")],
            ),
            case(
                "invalid app.json, wrong kind",
                vec![
                    db(),
                    broken_app(),
                    manifest_with(flavor, &[db(), broken_app()], |v| {
                        v["kind"] = "other".into()
                    }),
                ],
            ),
            case(
                "invalid app.json, wrong digest",
                vec![
                    db(),
                    broken_app(),
                    manifest_with(flavor, &[db()], wrong_digest),
                ],
            ),
            case(
                "wrong kind",
                vec![
                    db(),
                    manifest_with(flavor, &[db()], |v| v["kind"] = "other".into()),
                ],
            ),
            case(
                "wrong format",
                vec![
                    db(),
                    manifest_with(flavor, &[db()], |v| v["format"] = 99.into()),
                ],
            ),
            case(
                "wrong kind, no database",
                vec![
                    file("contacts.json", b"[]"),
                    manifest_with(flavor, &[file("contacts.json", b"[]")], |v| {
                        v["kind"] = "other".into()
                    }),
                ],
            ),
            case(
                "wrong network",
                vec![
                    db(),
                    manifest_with(flavor, &[db()], |v| v["network"] = "signet".into()),
                ],
            ),
            case(
                "wrong format and network",
                vec![
                    db(),
                    manifest_with(flavor, &[db()], |v| {
                        v["format"] = 99.into();
                        v["network"] = "signet".into();
                    }),
                ],
            ),
            case(
                "wrong network and digest",
                vec![
                    db(),
                    manifest_with(flavor, &[db()], |v| {
                        wrong_digest(v);
                        v["network"] = "signet".into();
                    }),
                ],
            ),
            case(
                "contract file declared 128 MiB, short body",
                vec![m(&[db()]), short(&big, CONTRACT_MOST, b"short")],
            ),
            case(
                "contract file declared 128 MiB and a byte, short body",
                vec![m(&[db()]), short(&big, CONTRACT_MOST + 1, b"short")],
            ),
            case(
                "contracts-change declared 128 MiB and a byte, short body",
                vec![
                    m(&[db()]),
                    short("contracts-change", CONTRACT_MOST + 1, b"short"),
                ],
            ),
        ];
        if flavor == Flavor::Snapshot {
            cases.push(case(
                "wrong generation",
                vec![
                    db(),
                    manifest_with(flavor, &[db()], |v| {
                        v["generation"] = (GENERATION + 1).into()
                    }),
                ],
            ));
        }
        cases
    }

    /// Each of `cases` run through `read`, against `expected`: `None` for
    /// one read, else the error's text. Every difference is reported at once.
    pub(crate) fn pin(
        reader: &str,
        cases: &[Case],
        expected: &[(&str, Option<&str>)],
        read: impl Fn(&Case) -> Result<()>,
    ) {
        let mut problems = Vec::new();
        for case in cases {
            let got = read(case).err().map(|e| e.to_string());
            match expected.iter().find(|(label, _)| *label == case.label) {
                None => problems.push(format!("{}: not pinned, got {got:?}", case.label)),
                Some((_, want)) if want.map(str::to_owned) != got => {
                    problems.push(format!("{}: want {want:?}, got {got:?}", case.label))
                }
                Some(_) => {}
            }
        }
        for (label, _) in expected {
            if !cases.iter().any(|case| case.label == *label) {
                problems.push(format!("{label}: pinned but no such case"));
            }
        }
        assert!(problems.is_empty(), "{reader}:\n{}", problems.join("\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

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

    const EOF_OBJECT: &str = "EOF while parsing an object at line 1 column 1";
    const EOF_LIST: &str = "EOF while parsing a list at line 1 column 1";
    const EOF_VALUE: &str = "EOF while parsing a value at line 1 column 3";

    #[test]
    fn the_snapshot_reader_on_the_shared_archives() {
        const LINK: &str = "a snapshot contains a link or non-file entry";
        const UNSAFE: &str = "unsafe or unsupported state path";
        const MANIFEST: &str = "invalid snapshot manifest";
        const LISTED: &str = "a snapshot's files are not as it lists them";
        const NEWER: &str = "a backup of a newer version of the app";
        const DISAGREE: &str = "a snapshot whose header and contents disagree";
        const TRUNCATED: &str = "truncated state file";
        const UNKNOWN: &str = "unknown field `extra`, expected one of `kind`, `format`, \
            `network`, `generation`, `made_at`, `files`, `detached` at line 1 column 22";
        pin(
            "snapshot::unpack",
            &cases(Flavor::Snapshot),
            &[
                ("database only, manifest last", None),
                ("database only, manifest first", None),
                ("every optional file", None),
                ("legacy contract file", None),
                ("manifest missing", Some("a snapshot without its manifest")),
                ("manifest twice", Some(MANIFEST)),
                ("manifest malformed", Some(EOF_OBJECT)),
                ("manifest with an unknown field", Some(UNKNOWN)),
                ("manifest of exactly 4 MiB", None),
                ("manifest one byte over 4 MiB", Some(MANIFEST)),
                ("symlink", Some(LINK)),
                ("directory", Some(LINK)),
                ("path with ..", Some(UNSAFE)),
                ("absolute path", Some(UNSAFE)),
                ("path of no wallet file", Some(UNSAFE)),
                ("duplicate name", Some("duplicate state file")),
                ("truncated payload", Some(TRUNCATED)),
                ("no database", Some(LISTED)),
                ("file unlisted", Some(LISTED)),
                ("listed file missing", Some(LISTED)),
                ("wrong length", Some(LISTED)),
                ("wrong digest", Some(LISTED)),
                ("invalid app.json", Some(EOF_OBJECT)),
                ("invalid contacts.json", Some(EOF_VALUE)),
                ("both JSON files invalid", Some(EOF_OBJECT)),
                (
                    "invalid app.json, manifest missing",
                    Some("a snapshot without its manifest"),
                ),
                ("invalid app.json, manifest malformed", Some(EOF_LIST)),
                ("invalid app.json, wrong kind", Some(NEWER)),
                ("invalid app.json, wrong digest", Some(LISTED)),
                ("wrong kind", Some(NEWER)),
                ("wrong format", Some(NEWER)),
                ("wrong kind, no database", Some(NEWER)),
                ("wrong network", Some(DISAGREE)),
                ("wrong generation", Some(DISAGREE)),
                ("wrong format and network", Some(NEWER)),
                ("wrong network and digest", Some(DISAGREE)),
                (
                    "contract file declared 128 MiB, short body",
                    Some(TRUNCATED),
                ),
                (
                    "contract file declared 128 MiB and a byte, short body",
                    Some(TRUNCATED),
                ),
                (
                    "contracts-change declared 128 MiB and a byte, short body",
                    Some(TRUNCATED),
                ),
            ],
            |case| unpack(&keys(), &sealed_tar(&case.tar), "regtest", MOST_UNPACKED).map(|_| ()),
        );
    }

    #[test]
    fn the_bundle_reader_on_the_shared_archives() {
        const LINK: &str = "bundle contains a link or non-file entry";
        const UNSAFE: &str = "unsafe or unsupported state path";
        const MANIFEST: &str = "invalid bundle manifest";
        const LISTED: &str = "state bundle checksum or file list mismatch";
        const FORMAT: &str = "unknown state bundle format";
        const TRUNCATED: &str = "truncated state file";
        const UNKNOWN: &str = "unknown field `extra`, expected one of `kind`, `format`, \
            `network`, `files` at line 1 column 8";
        pin(
            "snapshot::unpack_bundle",
            &cases(Flavor::Bundle),
            &[
                ("database only, manifest last", None),
                ("database only, manifest first", None),
                ("every optional file", None),
                ("legacy contract file", None),
                ("manifest missing", Some("not a Licash state bundle")),
                ("manifest twice", Some(MANIFEST)),
                ("manifest malformed", Some(EOF_OBJECT)),
                ("manifest with an unknown field", Some(UNKNOWN)),
                ("manifest of exactly 4 MiB", None),
                ("manifest one byte over 4 MiB", Some(MANIFEST)),
                ("symlink", Some(LINK)),
                ("directory", Some(LINK)),
                ("path with ..", Some(UNSAFE)),
                ("absolute path", Some(UNSAFE)),
                ("path of no wallet file", Some(UNSAFE)),
                ("duplicate name", Some("duplicate state file")),
                ("truncated payload", Some(TRUNCATED)),
                ("no database", Some(LISTED)),
                ("file unlisted", Some(LISTED)),
                ("listed file missing", Some(LISTED)),
                ("wrong length", Some(LISTED)),
                ("wrong digest", Some(LISTED)),
                ("invalid app.json", Some(EOF_OBJECT)),
                ("invalid contacts.json", Some(EOF_VALUE)),
                ("both JSON files invalid", Some(EOF_OBJECT)),
                (
                    "invalid app.json, manifest missing",
                    Some("not a Licash state bundle"),
                ),
                ("invalid app.json, manifest malformed", Some(EOF_LIST)),
                ("invalid app.json, wrong kind", Some(FORMAT)),
                ("invalid app.json, wrong digest", Some(LISTED)),
                ("wrong kind", Some(FORMAT)),
                ("wrong format", Some(FORMAT)),
                ("wrong kind, no database", Some(FORMAT)),
                ("wrong network", None),
                ("wrong format and network", Some(FORMAT)),
                ("wrong network and digest", Some(LISTED)),
                (
                    "contract file declared 128 MiB, short body",
                    Some(TRUNCATED),
                ),
                (
                    "contract file declared 128 MiB and a byte, short body",
                    Some("contract state file is too large"),
                ),
                (
                    "contracts-change declared 128 MiB and a byte, short body",
                    Some(TRUNCATED),
                ),
            ],
            |case| unpack_bundle(&case.tar, MOST_UNPACKED).map(|_| ()),
        );
    }

    #[test]
    fn the_snapshot_reader_counts_files_before_it_looks_at_the_manifest() {
        let read = |tar: Vec<u8>| {
            unpack(&keys(), &sealed_tar(&tar), "regtest", MOST_UNPACKED)
                .err()
                .map(|e| e.to_string())
        };
        let listed = Some("a snapshot's files are not as it lists them".to_owned());
        let too_large = Some("a snapshot too large".to_owned());
        assert_eq!(read(counted(Flavor::Snapshot, MAX_FILES, true)), listed);
        assert_eq!(
            read(counted(Flavor::Snapshot, MAX_FILES + 1, true)),
            too_large
        );
        assert_eq!(read(counted(Flavor::Snapshot, MAX_FILES, false)), too_large);
    }

    #[test]
    fn the_bundle_reader_counts_files_before_it_looks_at_the_manifest() {
        let read = |tar: Vec<u8>| {
            unpack_bundle(&tar, MOST_UNPACKED)
                .err()
                .map(|e| e.to_string())
        };
        let listed = Some("state bundle checksum or file list mismatch".to_owned());
        let too_large = Some("state bundle is too large".to_owned());
        assert_eq!(read(counted(Flavor::Bundle, MAX_FILES, true)), listed);
        assert_eq!(
            read(counted(Flavor::Bundle, MAX_FILES + 1, true)),
            too_large
        );
        assert_eq!(read(counted(Flavor::Bundle, MAX_FILES, false)), too_large);
    }

    #[test]
    fn what_a_header_declares_counts_against_the_most_before_the_file_is_read() {
        let db = file("wallet.sqlite", b"database");
        let declared = |flavor| {
            tar_of(&[
                manifest_with(flavor, std::slice::from_ref(&db), |_| {}),
                short("wallet.sqlite", 2 << 20, b"short"),
            ])
        };
        let snapshot = declared(Flavor::Snapshot);
        let err = unpack(&keys(), &sealed_tar(&snapshot), "regtest", 1 << 20).err();
        assert_eq!(err.unwrap().to_string(), "a snapshot too large");
        let bundle = declared(Flavor::Bundle);
        let err = unpack_bundle(&bundle, 1 << 20).err();
        assert_eq!(err.unwrap().to_string(), "state bundle is too large");
        let err = unpack_bundle(&bundle, bundle.len() as u64 - 1).err();
        assert_eq!(err.unwrap().to_string(), "state bundle is too large");
        assert!(unpack_bundle(&bundle, bundle.len() as u64).is_err());
    }
}

//! Durable PTLC transcripts. Only an unconsumed signing nonce lives in
//! memory. The completed transcript is immutable, including across retries.
use std::{
    collections::HashMap,
    sync::PoisonError,
    time::{Duration, Instant},
};

use bitcoin::{
    consensus::{deserialize, serialize},
    secp256k1::SecretKey,
    Amount, OutPoint, Transaction,
};
use licash_api::{
    swaps::{PtlcReply, PtlcSign},
    Hex, Problem,
};
use licash_onchain::{
    deposit::Htlc,
    ptlc::{self, Spend},
};
use licash_wallet::Transport;
use rand_core::{OsRng, RngCore};
use rusqlite::{params, Connection, OptionalExtension};

use crate::{declined, store, unavailable, Error, Provider};

pub(super) const COMPONENT: &str = "provider_ptlcs";
pub(super) const VERSION: i64 = 2;

/// 2 adds `access`, the verifier key of a private payout (empty for the
/// legacy ones, and for every deposit), `ephemeral`, the client's x-only
/// key of a private deposit, and `draft`. Every transcript of 1 stays as it
/// was, legacy.
pub(super) const STEPS: &[licash_store::Step] = &[licash_store::Step {
    from: 1,
    run: licash_store::Run::Sql(
        "
ALTER TABLE provider_ptlcs ADD COLUMN access BLOB NOT NULL DEFAULT X''
    CHECK(length(access)=0 OR (length(access)=32 AND deposit=0));
ALTER TABLE provider_ptlcs ADD COLUMN ephemeral BLOB
    CHECK(ephemeral IS NULL OR (length(ephemeral)=32 AND deposit=1));
ALTER TABLE provider_ptlcs ADD COLUMN draft BLOB;
CREATE UNIQUE INDEX provider_ptlcs_ephemeral ON provider_ptlcs(ephemeral);
",
    ),
}];

const SCHEMA: &str = "
CREATE TABLE provider_ptlcs (
    id BLOB PRIMARY KEY CHECK(length(id)=32),
    point BLOB NOT NULL CHECK(length(point)=33),
    deposit INTEGER NOT NULL CHECK(deposit IN (0,1)),
    request BLOB,
    spend BLOB,
    adaptor BLOB CHECK(length(adaptor)=65),
    access BLOB NOT NULL DEFAULT X''
        CHECK(length(access)=0 OR (length(access)=32 AND deposit=0)),
    ephemeral BLOB CHECK(ephemeral IS NULL OR (length(ephemeral)=32 AND deposit=1)),
    draft BLOB,
    CHECK((spend IS NULL) = (adaptor IS NULL))
) STRICT;
CREATE UNIQUE INDEX provider_ptlcs_ephemeral ON provider_ptlcs(ephemeral);
CREATE TABLE provider_ptlc_legs (
    id BLOB NOT NULL REFERENCES provider_ptlcs(id) ON DELETE CASCADE,
    idx INTEGER NOT NULL,
    offset BLOB NOT NULL CHECK(length(offset)=32),
    lock BLOB UNIQUE CHECK(length(lock)=32),
    settled INTEGER NOT NULL DEFAULT 0 CHECK(settled IN (0,1)),
    PRIMARY KEY(id,idx)
) STRICT;";

pub(super) fn record(
    c: &Connection,
    id: &[u8; 32],
    point: &[u8; 33],
    deposit: bool,
) -> Result<(), Error> {
    licash_store::component_in(c, COMPONENT, VERSION, SCHEMA).map_err(store::setup)?;
    c.execute(
        "INSERT INTO provider_ptlcs (id,point,deposit) VALUES (?1,?2,?3)",
        params![id, point, deposit],
    )?;
    Ok(())
}

pub(super) fn present(c: &Connection) -> Result<bool, Error> {
    match licash_store::component_version(c, COMPONENT).map_err(store::setup)? {
        None => Ok(false),
        Some(VERSION) => Ok(true),
        Some(v) => Err(Error::Setup(format!("unknown PTLC schema {v}"))),
    }
}

/// Whether the payout of the client's lock `id` is of a confidential split:
/// only who shows its capability is told of it, anyone else is answered as
/// by a provider that never saw the lock.
pub(super) fn hidden(c: &Connection, id: &[u8; 32]) -> Result<bool, Error> {
    Ok(present(c)?
        && c.prepare(
            "SELECT 1 FROM provider_ptlcs WHERE id=?1 AND deposit=0 AND length(access)=32",
        )?
        .exists([id])?)
}

/// Whether a swap holds `hash`, as anyone may be told: not the payout of a
/// confidential split, whose hash follows from its lock's public point and
/// has no known preimage for another swap to be paid with.
pub(super) fn swapped(c: &Connection, hash: &[u8; 32]) -> Result<bool, Error> {
    let id: Option<Vec<u8>> = c
        .query_row(
            "SELECT id FROM provider_swaps WHERE hash = ?1",
            [hash],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match id {
        Some(id) => !matches!(<[u8; 32]>::try_from(id), Ok(id) if hidden(c, &id)?),
        None => false,
    })
}

/// What the payout of a confidential split is held under while in hand, in
/// place of its lock's id: a request naming the lock without the capability
/// never finds it busy.
pub(super) fn hold_key(id: &[u8; 32]) -> [u8; 32] {
    licash::crypto::tagged_hash("licash/swaps/private/hold", &[id])
}

pub(super) struct Transcript {
    pub point: [u8; 33],
    pub access: Option<[u8; 32]>,
    pub signed: Option<(Transaction, [u8; 65])>,
}

pub(super) fn load(
    c: &Connection,
    id: &[u8; 32],
    deposit: bool,
) -> Result<Option<Transcript>, Error> {
    if !present(c)? {
        return Ok(None);
    }
    let row = c
        .query_row(
            "SELECT point,spend,adaptor,access FROM provider_ptlcs WHERE id=?1 AND deposit=?2",
            params![id, deposit],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get::<_, Option<Vec<u8>>>(1)?,
                    r.get(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((point, tx, signature, access)) = row else {
        return Ok(None);
    };
    let access = match access.len() {
        0 => None,
        32 => Some(access.try_into().expect("32 bytes")),
        _ => return Err(Error::Setup("invalid PTLC access key".into())),
    };
    let signed = match (tx, signature) {
        (None, None) => None,
        (Some(bytes), Some(signature)) => Some((
            deserialize(&bytes).map_err(|e| Error::Setup(e.to_string()))?,
            signature,
        )),
        _ => return Err(Error::Setup("incomplete PTLC signature".into())),
    };
    Ok(Some(Transcript {
        point,
        access,
        signed,
    }))
}

pub(super) type Sessions = HashMap<[u8; 32], Session>;
pub(super) struct Session {
    token: [u8; 32],
    created: Instant,
    nonce: ptlc::Started,
    tx: Transaction,
}

pub(super) struct Signing<'a> {
    pub id: &'a [u8; 32],
    pub terms: &'a Htlc,
    pub funding: OutPoint,
    pub value: Amount,
    pub key: &'a SecretKey,
    pub deposit: bool,
}

impl<T: Transport> Provider<T> {
    pub(super) fn sign_ptlc(
        &self,
        coin: Signing<'_>,
        ask: &PtlcSign,
        offer: impl FnOnce() -> Result<Transaction, Problem>,
    ) -> Result<PtlcReply, Problem> {
        let Signing {
            id,
            terms,
            funding,
            value,
            key,
            deposit,
        } = coin;
        let saved = self
            .store
            .read(|c| load(c, id, deposit))
            .map_err(unavailable)?
            .ok_or_else(|| declined("no such PTLC"))?;
        let answer = |tx: &Transaction, sig: [u8; 65]| PtlcReply::Signed {
            tx: Hex(serialize(tx)),
            adaptor: (!deposit).then(|| Hex(sig.to_vec())),
        };
        if let Some((tx, sig)) = saved.signed {
            if let PtlcSign::Start {
                tx: Some(requested),
            } = ask
            {
                if requested.0 != serialize(&tx) {
                    return Err(declined("another claim already signed"));
                }
            }
            return Ok(answer(&tx, sig));
        }
        let mut sessions = self.signing.lock().unwrap_or_else(PoisonError::into_inner);
        sessions.retain(|_, s| s.created.elapsed() < Duration::from_secs(120));
        match ask {
            PtlcSign::Start { .. } => {
                if sessions.len() >= 1024 {
                    return Err(unavailable("too many signing sessions"));
                }
                let tx = offer()?;
                terms
                    .key_sighash(&tx, funding, value)
                    .map_err(|e| Problem::invalid(e.to_string()))?;
                let (nonce, public) = ptlc::start(key);
                let mut token = [0; 32];
                OsRng.fill_bytes(&mut token);
                let reply = PtlcReply::Offer {
                    session: Hex(token.to_vec()),
                    tx: Hex(serialize(&tx)),
                    nonce: Hex(public.to_vec()),
                };
                sessions.insert(
                    *id,
                    Session {
                        token,
                        created: Instant::now(),
                        nonce,
                        tx,
                    },
                );
                Ok(reply)
            }
            PtlcSign::Finish {
                session,
                nonce,
                partial,
            } => {
                if !sessions
                    .get(id)
                    .is_some_and(|s| s.token.as_slice() == session.0)
                {
                    return Err(declined("start a new signing session"));
                }
                let started = sessions.remove(id).expect("matched");
                drop(sessions);
                let tx = started.tx;
                let spend = Spend {
                    terms,
                    tx: &tx,
                    funding,
                    value,
                    point: saved.point,
                };
                let sig = started
                    .nonce
                    .finish(
                        &spend,
                        key,
                        nonce
                            .0
                            .as_slice()
                            .try_into()
                            .map_err(|_| Problem::invalid("invalid nonce"))?,
                        partial
                            .0
                            .as_slice()
                            .try_into()
                            .map_err(|_| Problem::invalid("invalid partial"))?,
                    )
                    .map_err(|e| Problem::invalid(e.to_string()))?;
                let changed = self
                    .store
                    .write(|c| {
                        Ok(c.execute(
                            "UPDATE provider_ptlcs SET spend=?2, adaptor=?3
                         WHERE id=?1 AND deposit=?4 AND point=?5 AND adaptor IS NULL",
                            params![id, serialize(&tx), sig, deposit, saved.point],
                        )?)
                    })
                    .map_err(unavailable)?;
                if changed != 1 {
                    return Err(unavailable("PTLC changed while signing"));
                }
                Ok(answer(&tx, sig))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use licash_store::Kind;
    use std::path::{Path, PathBuf};

    const V1: &str = "
CREATE TABLE provider_ptlcs (
    id BLOB PRIMARY KEY CHECK(length(id)=32),
    point BLOB NOT NULL CHECK(length(point)=33),
    deposit INTEGER NOT NULL CHECK(deposit IN (0,1)),
    request BLOB,
    spend BLOB,
    adaptor BLOB CHECK(length(adaptor)=65),
    CHECK((spend IS NULL) = (adaptor IS NULL))
) STRICT;
CREATE TABLE provider_ptlc_legs (
    id BLOB NOT NULL REFERENCES provider_ptlcs(id) ON DELETE CASCADE,
    idx INTEGER NOT NULL,
    offset BLOB NOT NULL CHECK(length(offset)=32),
    lock BLOB UNIQUE CHECK(length(lock)=32),
    settled INTEGER NOT NULL DEFAULT 0 CHECK(settled IN (0,1)),
    PRIMARY KEY(id,idx)
) STRICT;";

    fn provider(dir: &tempfile::TempDir) -> PathBuf {
        let path = dir.path().join("wallet.db");
        licash_store::create(&path, Kind::Wallet).unwrap();
        drop(store::Store::create(&path, &[7; 32]).unwrap());
        path
    }

    fn raw(path: &Path) -> Connection {
        licash_store::open(path, Kind::Wallet).unwrap()
    }

    fn v1(dir: &tempfile::TempDir) -> PathBuf {
        let path = provider(dir);
        let c = raw(&path);
        licash_store::component_in(&c, COMPONENT, 1, V1).unwrap();
        c.execute(
            "INSERT INTO provider_ptlcs (id,point,deposit,request) VALUES (?1,?2,1,?3)",
            params![[1u8; 32], [2u8; 33], b"plan"],
        )
        .unwrap();
        c.execute(
            "INSERT INTO provider_ptlcs (id,point,deposit,spend,adaptor) VALUES (?1,?2,0,?3,?4)",
            params![[3u8; 32], [2u8; 33], serialize(&empty()), [9u8; 65]],
        )
        .unwrap();
        c.execute(
            "INSERT INTO provider_ptlc_legs (id,idx,offset,lock) VALUES (?1,0,?2,?3)",
            params![[1u8; 32], [4u8; 32], [5u8; 32]],
        )
        .unwrap();
        path
    }

    fn empty() -> Transaction {
        Transaction {
            version: bitcoin::transaction::Version::TWO,
            lock_time: bitcoin::absolute::LockTime::ZERO,
            input: Vec::new(),
            output: Vec::new(),
        }
    }

    fn version(path: &Path) -> Option<i64> {
        licash_store::component_version(&raw(path), COMPONENT).unwrap()
    }

    fn shape(c: &Connection) -> Vec<String> {
        let mut out = Vec::new();
        let mut stmt = c
            .prepare("SELECT name,type,\"notnull\",dflt_value,pk FROM pragma_table_info('provider_ptlcs')")
            .unwrap();
        for r in stmt
            .query_map([], |r| {
                Ok(format!(
                    "{:?}",
                    (
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, i64>(4)?
                    )
                ))
            })
            .unwrap()
        {
            out.push(r.unwrap());
        }
        let mut stmt = c
            .prepare("SELECT name,\"unique\",partial FROM pragma_index_list('provider_ptlcs') WHERE origin='c'")
            .unwrap();
        for r in stmt
            .query_map([], |r| {
                Ok(format!(
                    "{:?}",
                    (
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?
                    )
                ))
            })
            .unwrap()
        {
            out.push(r.unwrap());
        }
        out
    }

    #[test]
    fn migrated_tables_match_fresh_ones() {
        let fresh_dir = tempfile::tempdir().unwrap();
        let fresh = store::Store::open(&provider(&fresh_dir)).unwrap();
        fresh
            .write(|c| record(c, &[1; 32], &[2; 33], false))
            .unwrap();
        let old_dir = tempfile::tempdir().unwrap();
        let old = store::Store::open(&v1(&old_dir)).unwrap();
        assert_eq!(
            fresh.read(|c| Ok(shape(c))).unwrap(),
            old.read(|c| Ok(shape(c))).unwrap()
        );
    }

    #[test]
    fn v1_transcripts_stay_legacy() {
        let dir = tempfile::tempdir().unwrap();
        let path = v1(&dir);
        let s = store::Store::open(&path).unwrap();
        assert_eq!(version(&path), Some(VERSION));
        let plan = s.read(|c| load(c, &[1; 32], true)).unwrap().unwrap();
        assert_eq!((plan.point, plan.access), ([2; 33], None));
        assert!(plan.signed.is_none());
        let signed = s.read(|c| load(c, &[3; 32], false)).unwrap().unwrap();
        assert_eq!(signed.access, None);
        assert_eq!(signed.signed.unwrap().1, [9; 65]);
        s.read(|c| {
            let (request, ephemeral, draft): (Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>) = c
                .query_row(
                    "SELECT request,ephemeral,draft FROM provider_ptlcs WHERE id=?1",
                    [[1u8; 32]],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
            assert_eq!((request, ephemeral, draft), (b"plan".to_vec(), None, None));
            let legs: i64 =
                c.query_row("SELECT count(*) FROM provider_ptlc_legs", [], |r| r.get(0))?;
            assert_eq!(legs, 1);
            Ok(())
        })
        .unwrap();
        drop(s);
        store::Store::open(&path).unwrap();
        assert_eq!(version(&path), Some(VERSION));
    }

    #[test]
    fn access_and_ephemeral_keys_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let s = store::Store::open(&v1(&dir)).unwrap();
        let set = |c: &Connection, id: u8, col: &str, value: &[u8]| {
            c.execute(
                &format!("UPDATE provider_ptlcs SET {col}=?2 WHERE id=?1"),
                params![[id; 32], value],
            )
        };
        s.write(|c| {
            assert!(set(c, 3, "access", &[8; 31]).is_err());
            assert!(set(c, 1, "access", &[8; 32]).is_err());
            assert!(set(c, 3, "ephemeral", &[8; 32]).is_err());
            assert!(set(c, 1, "ephemeral", &[8; 31]).is_err());
            set(c, 3, "access", &[8; 32])?;
            set(c, 1, "ephemeral", &[8; 32])?;
            record(c, &[6; 32], &[2; 33], true)?;
            assert!(set(c, 6, "ephemeral", &[8; 32]).is_err());
            Ok(())
        })
        .unwrap();
        let signed = s.read(|c| load(c, &[3; 32], false)).unwrap().unwrap();
        assert_eq!(signed.access, Some([8; 32]));
        assert!(signed.signed.is_some());
    }

    #[test]
    fn absent_component_stays_absent() {
        let dir = tempfile::tempdir().unwrap();
        let path = provider(&dir);
        let s = store::Store::open(&path).unwrap();
        assert_eq!(version(&path), None);
        assert!(!s.read(present).unwrap());
        assert!(s.read(|c| load(c, &[1; 32], false)).unwrap().is_none());
        let tables: i64 = raw(&path)
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name LIKE 'provider_ptlc%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tables, 0);
    }

    #[test]
    fn unknown_or_partial_state_is_refused_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = v1(&dir);
        raw(&path)
            .execute(
                "UPDATE schema_versions SET version=3 WHERE component=?1",
                [COMPONENT],
            )
            .unwrap();
        assert!(store::Store::open(&path).is_err());
        assert_eq!(version(&path), Some(3));

        let dir = tempfile::tempdir().unwrap();
        let path = v1(&dir);
        raw(&path)
            .execute_batch("ALTER TABLE provider_ptlcs ADD COLUMN access BLOB")
            .unwrap();
        assert!(store::Store::open(&path).is_err());
        assert_eq!(version(&path), Some(1));
        let indexes: i64 = raw(&path)
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name='provider_ptlcs_ephemeral'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(indexes, 0);

        let dir = tempfile::tempdir().unwrap();
        let path = provider(&dir);
        raw(&path)
            .execute(
                "INSERT INTO schema_versions (component, version, created_at) VALUES (?1,1,0)",
                [COMPONENT],
            )
            .unwrap();
        assert!(store::Store::open(&path).is_err());
        assert_eq!(version(&path), Some(1));
    }
}

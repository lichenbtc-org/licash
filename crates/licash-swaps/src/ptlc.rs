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

const COMPONENT: &str = "provider_ptlcs";
const SCHEMA: &str = "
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

pub(super) fn record(
    c: &Connection,
    id: &[u8; 32],
    point: &[u8; 33],
    deposit: bool,
) -> Result<(), Error> {
    licash_store::component_in(c, COMPONENT, 1, SCHEMA).map_err(store::setup)?;
    c.execute(
        "INSERT INTO provider_ptlcs (id,point,deposit) VALUES (?1,?2,?3)",
        params![id, point, deposit],
    )?;
    Ok(())
}

pub(super) fn present(c: &Connection) -> Result<bool, Error> {
    match licash_store::component_version(c, COMPONENT).map_err(store::setup)? {
        None => Ok(false),
        Some(1) => Ok(true),
        Some(v) => Err(Error::Setup(format!("unknown PTLC schema {v}"))),
    }
}

pub(super) struct Transcript {
    pub point: [u8; 33],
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
            "SELECT point,spend,adaptor FROM provider_ptlcs WHERE id=?1 AND deposit=?2",
            params![id, deposit],
            |r| Ok((r.get(0)?, r.get::<_, Option<Vec<u8>>>(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((point, tx, signature)) = row else {
        return Ok(None);
    };
    let signed = match (tx, signature) {
        (None, None) => None,
        (Some(bytes), Some(signature)) => Some((
            deserialize(&bytes).map_err(|e| Error::Setup(e.to_string()))?,
            signature,
        )),
        _ => return Err(Error::Setup("incomplete PTLC signature".into())),
    };
    Ok(Some(Transcript { point, signed }))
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

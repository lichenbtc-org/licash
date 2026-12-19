//! `09-claim.json`: chapter 09, `docs/spec/09-claim.md`.

use crate::harness::File;
use bitcoin::{
    absolute,
    block::{Header, Version},
    consensus::{deserialize, serialize},
    hashes::Hash,
    pow::CompactTarget,
    transaction, Amount, Block, OutPoint, ScriptBuf, Transaction, TxIn, TxOut, Txid,
};
use hex::encode as h;
use k256::Scalar;
use licash::{
    address::{Ephemeral, OwnerKeys},
    authorization::{Authorization, SignedProposal},
    base::{Base, ChainTerms, Close, Fees, GraphTerms, Limits, Parts as BaseParts, Party, Recipe},
    chain::{self, ActivationRef, Chain, Checkpoint, Inclusion, TxReference},
    claim::{
        ActivationRecord, Branch, Context, Item, OwnTerms, Parts, Source, TxFact, TxRecord,
        UnsignedClaim,
    },
    crypto::{
        generator_mul, scalar_from_hash, schnorr_sign, schnorr_verify, tagged_hash, x_only_pub,
        Point, ScalarBytes, Signature,
    },
    hold::{authorization_root, Envelope},
    note::{Derivation, IssuerKeys, Keyset, Message, Note},
    recovery::{ActivationWitness, Filing, Format, Publication, SourceWitness, Witness},
    request::Request,
    source::{self, input_root, Certificate, Metadata},
    spend::{
        ChainProfile, FundedOutput, LockTerms, Output, PointTerms, Proposal, ProposalId, TimedLock,
        TimedTerms, TxTerms,
    },
    Error, Msat,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::HashMap, ops::Range};

const ALICE: [u8; 32] = [1; 32];
const EPHEMERAL: [u8; 32] = [0x31; 32];
const BASE: [u8; 32] = [0x11; 32];
const CAP: u32 = 100;
const LIMIT: usize = 128;
const NOTE_CTX: [u8; 32] = [0x77; 32];
const PREIMAGE: [u8; 32] = [0x41; 32];
const SCALAR: [u8; 32] = [0x2b; 32];
const PROFILE: ChainProfile = ChainProfile::Core30DefaultRegtest;
const CHECKPOINT: [u8; 32] = [0x47; 32];
const NOT_ON_CURVE_X: [u8; 32] = {
    let mut x = [0; 32];
    x[31] = 5;
    x
};
const AMOUNTS: [u64; 14] = [
    21_000, 9_000, 4_000, 6_000, 3_000, 2_000, 1_000, 5_000, 5_000, 1_000, 1_000, 1_000, 1_000,
    1_000,
];
const CERTIFICATES: [&str; 3] = ["certificate/hash", "certificate/point", "certificate/tx"];
const NOTE_OWNER: &str = "filing/one-item-lean";

fn seed() -> [u8; 32] {
    std::array::from_fn(|i| i as u8)
}

fn valid(ok: bool) -> Value {
    json!({ "valid": ok })
}

fn dec(n: u64) -> Value {
    json!(n.to_string())
}

fn sid(n: u8) -> ProposalId {
    ProposalId::from_bytes([n; 32])
}

fn deposit() -> [u8; 36] {
    let mut d = [0x22; 36];
    d[32..].copy_from_slice(&1u32.to_be_bytes());
    d
}

fn context() -> Context {
    Context {
        base: BASE,
        deposit: deposit(),
        cap: CAP,
    }
}

fn hash_terms() -> TimedTerms {
    TimedTerms::new(
        PROFILE,
        CHECKPOINT,
        1_000,
        3,
        Sha256::digest(PREIMAGE).into(),
    )
    .unwrap()
}

fn point_terms() -> PointTerms {
    let t = ScalarBytes(SCALAR).to_nonzero().unwrap();
    let point = Point::from_projective(&generator_mul(&t));
    PointTerms::new(PROFILE, CHECKPOINT, 1_000, 3, point).unwrap()
}

fn tx_terms() -> TxTerms {
    TxTerms::new(PROFILE, CHECKPOINT, 900, 1_000, 3, [0x43; 32]).unwrap()
}

fn activation(source: u8, tag: u8) -> ActivationRecord {
    ActivationRecord {
        source: sid(source),
        reference: ActivationRef {
            height: 960 + u32::from(tag),
            block_hash: [0x63 + tag; 32],
            txid: [0x64 + tag; 32],
            output: u32::from(tag),
        },
    }
}

fn tx_reference() -> TxReference {
    TxReference {
        height: 950,
        block_hash: [0x61; 32],
        txid: [0x62; 32],
    }
}

fn parts(items: Vec<Item>, sources: Vec<Source>, activations: Vec<ActivationRecord>) -> Parts {
    let mut authorizations: Vec<Message> = items.iter().map(|i| i.message().clone()).collect();
    for source in &sources {
        if let Source::OwnInputs { inputs, .. } = source {
            authorizations.extend(inputs.iter().cloned());
        }
    }
    authorizations.sort();
    authorizations.dedup();
    Parts {
        items,
        sources,
        activations,
        authorizations,
    }
}

fn msgs(list: &[Message]) -> Value {
    json!(list.iter().map(|m| h(m.to_bytes())).collect::<Vec<_>>())
}

fn item_json(item: &Item) -> Value {
    let mut v = json!({
        "message": h(item.message().to_bytes()),
        "s": h(item.blinding().0),
        "v": dec(item.amount().msat()),
    });
    let fields = v.as_object_mut().unwrap();
    match item {
        Item::Settled { .. } => fields.insert("kind".into(), json!(0)),
        Item::Pending {
            source,
            branch,
            index,
            preimage,
            ..
        } => {
            fields.insert("source".into(), json!(h(source.as_bytes())));
            fields.insert("branch".into(), json!(u8::from(*branch == Branch::Refund)));
            fields.insert("index".into(), json!(index));
            if let Some(z) = preimage {
                fields.insert("preimage".into(), json!(h(z)));
            }
            fields.insert("kind".into(), json!(1))
        }
        Item::Funded { index, .. } => {
            fields.insert("index".into(), json!(index));
            fields.insert("kind".into(), json!(2))
        }
    };
    v
}

fn source_json(source: &Source) -> Value {
    match source {
        Source::Plain { id, inputs } => {
            json!({ "id": h(id.as_bytes()), "inputs": msgs(inputs), "kind": 0 })
        }
        Source::OwnInputs { id, inputs, terms } => json!({
            "id": h(id.as_bytes()), "inputs": msgs(inputs), "terms": h(terms.to_bytes()),
            "kind": match terms { OwnTerms::Hash(_) => 1, OwnTerms::Point(_) => 3, OwnTerms::Signature(_) => 4 },
        }),
        Source::Admitted(cert) => json!({
            "certificate": h(cert.to_bytes()), "id": h(cert.metadata().source_id().as_bytes()),
            "kind": 2,
        }),
    }
}

fn activation_json(record: &ActivationRecord) -> Value {
    let r = &record.reference;
    json!({
        "block_hash": h(r.block_hash), "height": r.height, "output": r.output,
        "source": h(record.source.as_bytes()), "txid": h(r.txid),
    })
}

fn tx_json(record: &TxRecord) -> Value {
    let (kind, r) = match record.fact {
        TxFact::Included(r) => (0, r),
        TxFact::Conflicted(r) => (1, r),
    };
    json!({
        "block_hash": h(r.block_hash), "height": r.height, "kind": kind,
        "source": h(record.source.as_bytes()), "txid": h(r.txid),
    })
}

fn format_name(format: Format) -> &'static str {
    match format {
        Format::Legacy => "legacy",
        Format::Compact => "compact",
        Format::Lean => "lean",
        Format::Tx => "tx",
    }
}

fn admission_message(keyset: &Keyset, metadata: &Metadata) -> [u8; 32] {
    let domain = match metadata.terms() {
        LockTerms::Hash(_) => "licash/timed-lock-admission/v1",
        LockTerms::Tx(_) => "licash/tx-lock-admission/v1",
        LockTerms::Point(_) => "licash/point-lock-admission/v1",
        LockTerms::Signature(_) => "licash/signature-lock-admission/v1",
    };
    tagged_hash(
        domain,
        &[
            keyset.id(),
            metadata.source_id().as_bytes(),
            &input_root(metadata.inputs()).unwrap(),
            &metadata.terms().root(),
        ],
    )
}

fn replaced(bytes: &[u8], at: usize, with: &[u8]) -> Vec<u8> {
    let mut b = bytes.to_vec();
    b[at..at + with.len()].copy_from_slice(with);
    b
}

fn spliced(bytes: &[u8], range: Range<usize>, with: &[u8]) -> Vec<u8> {
    [&bytes[..range.start], with, &bytes[range.end..]].concat()
}

#[derive(Clone)]
struct Spec {
    ctx: Context,
    b: u32,
    parts: Parts,
    tx: Vec<TxRecord>,
}

impl Spec {
    fn new(b: u32, parts: Parts) -> Spec {
        Spec {
            ctx: context(),
            b,
            parts,
            tx: vec![],
        }
    }

    fn with_tx(mut self, tx: Vec<TxRecord>) -> Spec {
        self.tx = tx;
        self
    }

    fn claim(&self, keyset: &Keyset) -> Result<UnsignedClaim, Error> {
        UnsignedClaim::with_tx(
            self.ctx,
            keyset,
            self.b,
            self.parts.clone(),
            self.tx.clone(),
            LIMIT,
        )
    }

    fn input(&self, keyset: &Keyset) -> Value {
        json!({
            "activations": self.parts.activations.iter().map(activation_json).collect::<Vec<_>>(),
            "b": self.b,
            "base": h(self.ctx.base),
            "cap": self.ctx.cap,
            "deposit": h(self.ctx.deposit),
            "hold_set": msgs(&self.parts.authorizations),
            "items": self.parts.items.iter().map(item_json).collect::<Vec<_>>(),
            "keyset_id": h(keyset.id()),
            "sources": self.parts.sources.iter().map(source_json).collect::<Vec<_>>(),
            "tx_records": self.tx.iter().map(tx_json).collect::<Vec<_>>(),
        })
    }
}

struct Env {
    hub: IssuerKeys,
    alice: OwnerKeys,
    ds: Vec<Derivation>,
    certs: Vec<Certificate>,
    published: RefCell<HashMap<String, Publication>>,
}

impl Env {
    fn new(f: &File) -> Env {
        let hub = IssuerKeys::from_seed(&seed(), 0);
        let alice = OwnerKeys::from_seed(&ALICE).unwrap();
        let payer = Ephemeral::from_scalar(ScalarBytes(EPHEMERAL).to_scalar().unwrap()).unwrap();
        let ds = AMOUNTS
            .iter()
            .enumerate()
            .map(|(position, v)| {
                let amount = Msat::from_msat(*v);
                let d = payer.derive(&alice.address(), amount, Branch::Pay, position);
                d.unwrap()
            })
            .collect();
        let mut env = Env {
            hub,
            alice,
            ds,
            certs: vec![],
            published: RefCell::default(),
        };
        env.certs = (0..3)
            .map(|kind| env.certificate(f, kind, CERTIFICATES[kind], "signature"))
            .collect();
        env
    }

    fn keyset(&self) -> &Keyset {
        self.hub.keyset()
    }

    fn m(&self, n: usize) -> Message {
        self.ds[n].message().clone()
    }

    fn metadata(&self, kind: usize) -> Metadata {
        let (id, input, terms): (u8, usize, LockTerms) = match kind {
            0 => (0x54, 11, hash_terms().into()),
            1 => (0x55, 12, point_terms().into()),
            _ => (0x56, 13, tx_terms().into()),
        };
        Metadata::new(*self.keyset().id(), sid(id), vec![self.m(input)], terms).unwrap()
    }

    fn admission_secret(&self) -> Scalar {
        let path = 0u32.to_be_bytes();
        let secret = scalar_from_hash(&tagged_hash(
            "licash/issuer/admission/v4",
            &[&seed(), &path],
        ));
        assert_eq!(&x_only_pub(&secret), self.keyset().issuer());
        secret
    }

    fn certificate(&self, f: &File, kind: usize, vector: &str, field: &str) -> Certificate {
        let (keyset, metadata) = (self.keyset(), self.metadata(kind));
        f.kept(vector, field)
            .and_then(|b| <[u8; 64]>::try_from(b).ok())
            .and_then(|b| Certificate::from_parts(keyset, metadata.clone(), Signature(b)).ok())
            .unwrap_or_else(|| {
                let message = admission_message(keyset, &metadata);
                let sig = schnorr_sign(&self.admission_secret(), &message).unwrap();
                Certificate::from_parts(keyset, metadata, sig).unwrap()
            })
    }

    fn settled(&self, n: usize) -> Item {
        let d = &self.ds[n];
        Item::Settled {
            message: d.message().clone(),
            amount: d.amount(),
            blinding: d.blinding(),
        }
    }

    fn funded(&self, n: usize, index: u32) -> Item {
        let d = &self.ds[n];
        Item::Funded {
            message: d.message().clone(),
            amount: d.amount(),
            blinding: d.blinding(),
            index,
        }
    }

    fn pending(
        &self,
        n: usize,
        source: u8,
        branch: Branch,
        index: u32,
        preimage: Option<[u8; 32]>,
    ) -> Item {
        let d = &self.ds[n];
        Item::Pending {
            message: d.message().clone(),
            amount: d.amount(),
            blinding: d.blinding(),
            source: sid(source),
            branch,
            index,
            preimage,
        }
    }

    fn plain(&self) -> Source {
        Source::Plain {
            id: sid(0x51),
            inputs: vec![self.m(0)],
        }
    }

    fn own_hash(&self) -> Source {
        Source::OwnInputs {
            id: sid(0x52),
            inputs: vec![self.m(9)],
            terms: hash_terms().into(),
        }
    }

    fn own_point(&self) -> Source {
        Source::OwnInputs {
            id: sid(0x53),
            inputs: vec![self.m(10)],
            terms: point_terms().into(),
        }
    }

    fn admitted(&self, kind: usize) -> Source {
        Source::Admitted(self.certs[kind].clone())
    }

    fn one_item(&self) -> Spec {
        Spec::new(21, parts(vec![self.settled(0)], vec![], vec![]))
    }

    fn one_source(&self) -> Spec {
        let items = vec![self.settled(0), self.pending(2, 0x51, Branch::Pay, 0, None)];
        Spec::new(21, parts(items, vec![self.plain()], vec![]))
    }

    fn own_lock(&self) -> Spec {
        let items = vec![
            self.settled(0),
            self.pending(3, 0x52, Branch::Refund, 0, None),
        ];
        Spec::new(27, parts(items, vec![self.own_hash()], vec![]))
    }

    fn two_sources(&self) -> Spec {
        let items = vec![
            self.settled(0),
            self.pending(2, 0x51, Branch::Pay, 0, None),
            self.pending(5, 0x54, Branch::Pay, 1, Some(PREIMAGE)),
        ];
        let sources = vec![self.plain(), self.admitted(0)];
        Spec::new(23, parts(items, sources, vec![activation(0x54, 0)]))
    }

    fn three_sources(&self) -> Spec {
        let items = vec![
            self.settled(0),
            self.pending(2, 0x51, Branch::Pay, 0, None),
            self.pending(3, 0x52, Branch::Refund, 0, None),
            self.pending(4, 0x53, Branch::Pay, 0, Some(SCALAR)),
        ];
        let sources = vec![self.plain(), self.own_hash(), self.own_point()];
        Spec::new(30, parts(items, sources, vec![]))
    }

    fn all_kinds(&self) -> Spec {
        let items = vec![
            self.settled(0),
            self.funded(1, 3),
            self.pending(2, 0x51, Branch::Pay, 0, None),
            self.pending(3, 0x52, Branch::Refund, 0, None),
            self.pending(4, 0x53, Branch::Pay, 0, Some(SCALAR)),
            self.pending(5, 0x54, Branch::Pay, 1, Some(PREIMAGE)),
            self.pending(6, 0x55, Branch::Pay, 0, Some(SCALAR)),
        ];
        let sources = vec![
            self.plain(),
            self.own_hash(),
            self.own_point(),
            self.admitted(0),
            self.admitted(1),
        ];
        let activations = vec![activation(0x54, 0), activation(0x55, 1)];
        Spec::new(42, parts(items, sources, activations))
    }

    fn tx_lock(&self, refund: bool, record: bool) -> Spec {
        let (n, branch) = match refund {
            true => (8, Branch::Refund),
            false => (7, Branch::Pay),
        };
        let items = vec![self.settled(0), self.pending(n, 0x56, branch, 0, None)];
        let spec = Spec::new(26, parts(items, vec![self.admitted(2)], vec![]));
        let fact = match refund {
            true => TxFact::Conflicted(tx_reference()),
            false => TxFact::Included(tx_reference()),
        };
        let source = sid(0x56);
        spec.with_tx(if record {
            vec![TxRecord { source, fact }]
        } else {
            vec![]
        })
    }

    fn funded_claim(&self) -> Spec {
        let items = vec![self.settled(0), self.funded(1, 0)];
        Spec::new(30, parts(items, vec![], vec![]))
    }

    fn hold_keys(&self, claim: &UnsignedClaim) -> Vec<(Message, ScalarBytes)> {
        let root = self.alice.hold_root();
        let keys = |m: &Message| {
            let d = self.ds.iter().find(|d| d.message() == m).unwrap();
            (m.clone(), d.hold_key(root).unwrap())
        };
        claim.parts().authorizations.iter().map(keys).collect()
    }

    /// The publication of `claim` whose hold signatures are the ones kept in `owner`.
    fn publish(&self, f: &File, owner: &str, claim: &UnsignedClaim) -> Publication {
        if let Some(made) = self.published.borrow().get(owner) {
            return made.clone();
        }
        let made = self.sign_kept(f, owner, claim);
        self.published
            .borrow_mut()
            .insert(owner.to_string(), made.clone());
        made
    }

    fn sign_kept(&self, f: &File, owner: &str, claim: &UnsignedClaim) -> Publication {
        let fresh = Publication::sign(claim.clone(), &self.hold_keys(claim), LIMIT).unwrap();
        let Some(kept) = f.kept(owner, "signatures") else {
            return fresh;
        };
        let records = fresh.envelope().records();
        if kept.len() != 64 * records.len() {
            return fresh;
        }
        let items = &claim.parts().items;
        let size = |m: &Message| {
            if items.iter().any(|i| i.message() == m) {
                66
            } else {
                129
            }
        };
        let mut bytes = fresh.to_bytes(Format::Tx);
        let mut end = bytes.len();
        for (i, record) in records.iter().enumerate().rev() {
            bytes[end - 64..end].copy_from_slice(&kept[i * 64..(i + 1) * 64]);
            end -= size(&record.message);
        }
        Publication::from_bytes(Format::Tx, self.keyset(), LIMIT, &bytes).unwrap_or(fresh)
    }

    fn settled_note(&self, f: &File) -> Note {
        let (keyset, d) = (self.keyset(), &self.ds[0]);
        let same = |n: &Note| {
            n.message() == d.message() && n.amount() == d.amount() && n.blinding() == &d.blinding()
        };
        f.kept(NOTE_OWNER, "note")
            .and_then(|b| Note::from_bytes(keyset, &b).ok())
            .filter(same)
            .unwrap_or_else(|| {
                let c = d.commitment(keyset);
                let issued = self.hub.value().issue(&NOTE_CTX, 0, &c).unwrap();
                Note::new(keyset, d.opening(), NOTE_CTX, 0, issued).unwrap()
            })
    }
}

fn signatures(p: &Publication) -> String {
    h(p.envelope()
        .records()
        .iter()
        .flat_map(|r| r.sig.0)
        .collect::<Vec<u8>>())
}

#[derive(Default)]
struct Parsed {
    items: Vec<Range<usize>>,
    sources: Vec<Range<usize>>,
    refs: Vec<Vec<u8>>,
    metadata: Vec<Vec<u8>>,
    activations: Vec<Range<usize>>,
    tx: Vec<Range<usize>>,
    records: Vec<Range<usize>>,
    source_count_at: usize,
    tx_count_at: usize,
    records_at: usize,
}

/// The sections of a publication of the compact formats, found by the
/// layout of the chapter.
fn parse(bytes: &[u8], tx: bool) -> Parsed {
    let count = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let mut p = Parsed::default();
    let mut at = 9 + 32 + 36 + 4 + 32 + 4;
    let n = count(at);
    at += 4;
    for _ in 0..n {
        let len = match bytes[at] {
            0 => 105,
            2 => 109,
            _ if bytes[at + 142] == 1 => 175,
            _ => 143,
        };
        p.items.push(at..at + len);
        at += len;
    }
    p.source_count_at = at;
    let n = count(at);
    at += 4;
    for _ in 0..n {
        let kind = bytes[at];
        let len = if kind == 2 {
            let len = count(at + 1);
            let cert = &bytes[at + 5..at + 5 + len];
            p.refs.push([&[2][..], &cert[43..75]].concat());
            p.metadata.push(cert[11..len - 64].to_vec());
            5 + len
        } else {
            let terms = match kind {
                1 => 73,
                3 => 74,
                _ => 0,
            };
            let len = 37 + 64 * count(at + 33) + terms;
            p.refs.push(bytes[at..at + len].to_vec());
            len
        };
        p.sources.push(at..at + len);
        at += len;
    }
    let n = count(at);
    at += 4;
    for _ in 0..n {
        p.activations.push(at..at + 104);
        at += 104;
    }
    if tx {
        p.tx_count_at = at;
        let n = count(at);
        at += 4;
        for _ in 0..n {
            p.tx.push(at..at + 101);
            at += 101;
        }
    }
    p.records_at = at;
    let n = count(at);
    at += 4;
    for _ in 0..n {
        let len = if bytes[at] == 0 { 66 } else { 129 };
        p.records.push(at..at + len);
        at += len;
    }
    p
}

struct Analysis {
    claim: UnsignedClaim,
    bytes: Vec<u8>,
    parsed: Parsed,
    roots: Value,
}

/// The roots of the claim digest, computed by the chapter's formulas from
/// the parts of its own publication and checked against the library's `E`.
fn analyze(env: &Env, spec: &Spec) -> Analysis {
    let claim = spec.claim(env.keyset()).unwrap();
    let publication = Publication::sign(claim.clone(), &env.hold_keys(&claim), LIMIT).unwrap();
    let bytes = publication.to_bytes(Format::Tx);
    let parsed = parse(&bytes, true);
    let slices = |ranges: &[Range<usize>]| -> Vec<Vec<u8>> {
        ranges.iter().map(|r| bytes[r.clone()].to_vec()).collect()
    };
    let root = |tag: &str, list: &[Vec<u8>]| {
        let mut counted = (list.len() as u32).to_be_bytes().to_vec();
        counted.extend(list.concat());
        tagged_hash(tag, &[&counted])
    };
    let items_root = root("licash/claim-items/v3", &slices(&parsed.items));
    let references_root = root("licash/claim-source-references/v2", &parsed.refs);
    let metadata_root = root("licash/claim-sources/v2", &parsed.metadata);
    let certs: Vec<Certificate> = (claim.parts().sources.iter())
        .filter_map(|s| match s {
            Source::Admitted(c) => Some(c.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        metadata_root,
        source::metadata_root(env.keyset(), &certs).unwrap()
    );
    let activations_root = root("licash/claim-activations/v2", &slices(&parsed.activations));
    let tx_root = root("licash/claim-tx-records/v1", &slices(&parsed.tx));
    let hold_root = authorization_root(&claim.parts().authorizations, LIMIT).unwrap();
    assert_eq!(&hold_root, claim.hold_root());
    let b = spec.b.to_be_bytes();
    let mut body: Vec<&[u8]> = vec![
        &spec.ctx.base,
        &spec.ctx.deposit,
        env.keyset().id(),
        &b,
        &items_root,
        &references_root,
        &metadata_root,
        &activations_root,
    ];
    let locked = claim.parts().sources.iter().any(|s| s.tx_terms().is_some());
    let body_tag = if locked {
        body.push(&tx_root);
        "licash/claim-body/v4"
    } else {
        "licash/claim-body/v3"
    };
    let body_root = tagged_hash(body_tag, &body);
    let e = tagged_hash("licash/claim/v4", &[&body_root, &hold_root]);
    assert_eq!(&e, claim.digest());
    let mut roots = json!({
        "E": h(e), "activations_root": h(activations_root), "body_root": h(body_root),
        "body_tag": body_tag, "hold_root": h(hold_root), "items_root": h(items_root),
        "metadata_root": h(metadata_root), "references_root": h(references_root),
    });
    if locked {
        roots["tx_root"] = json!(h(tx_root));
    }
    Analysis {
        claim,
        bytes,
        parsed,
        roots,
    }
}

#[test]
fn claim() {
    let mut f = File::new("09-claim", "09-claim.md");
    let env = Env::new(&f);
    bind(&mut f, &env);
    items(&mut f, &env);
    well_formed(&mut f, &env);
    references(&mut f, &env);
    source_rules(&mut f, &env);
    certificates(&mut f, &env);
    records(&mut f, &env);
    hold(&mut f, &env);
    digest(&mut f, &env);
    publications(&mut f, &env);
    filings(&mut f, &env);
    anchored(&mut f, &env);
    f.check();
}

fn items(f: &mut File, env: &Env) {
    let r = analyze(env, &env.all_kinds());
    let names = [
        "settled",
        "funded",
        "pending-pay-without-preimage",
        "pending-refund",
        "pending-pay-with-preimage",
    ];
    for (i, name) in names.iter().enumerate() {
        let bytes = &r.bytes[r.parsed.items[i].clone()];
        f.vector(
            &format!("item/{name}"),
            "Items",
            item_json(&r.claim.parts().items[i]),
            json!({ "bytes": h(bytes), "length": bytes.len() }),
        );
    }
}

fn well_formed(f: &mut File, env: &Env) {
    let section = "What makes the items well formed";
    let keyset = env.keyset();
    let mut refuse = |name: &str, spec: Spec| {
        assert!(spec.claim(keyset).is_err(), "{name}");
        f.vector(
            &format!("well-formed/refuse-{name}"),
            section,
            spec.input(keyset),
            valid(false),
        );
    };
    let single = |b, items: Vec<Item>| Spec::new(b, parts(items, vec![], vec![]));
    refuse(
        "amount-zero",
        Spec {
            b: 0,
            ..env.one_item()
        },
    );
    let mut capped = env.one_item();
    capped.ctx.cap = 20;
    refuse("amount-above-cap", capped);
    refuse("no-items", single(1, vec![]));
    let big = Item::Settled {
        message: env.m(0),
        amount: Msat::from_msat(1 << 48),
        blinding: env.ds[0].blinding(),
    };
    refuse("item-amount-2-48", single(21, vec![big]));
    let unreduced = Item::Settled {
        message: env.m(0),
        amount: env.ds[0].amount(),
        blinding: ScalarBytes([0xff; 32]),
    };
    refuse("blinding-above-n", single(21, vec![unreduced]));
    refuse(
        "duplicate-identity",
        single(21, vec![env.settled(0), env.settled(0)]),
    );
    let items = vec![env.funded(1, 0), env.funded(2, 0)];
    refuse("duplicate-funded-index", single(13, items));
    let items = vec![
        env.pending(2, 0x51, Branch::Pay, 0, None),
        env.pending(3, 0x51, Branch::Pay, 0, None),
        env.settled(0),
    ];
    refuse(
        "duplicate-pending-position",
        Spec::new(21, parts(items, vec![env.plain()], vec![])),
    );
    let items = vec![env.settled(0), env.pending(2, 0x59, Branch::Pay, 0, None)];
    refuse("unknown-source", single(21, items));
    let items = vec![
        env.settled(0),
        env.pending(3, 0x52, Branch::Refund, 0, None),
        env.pending(4, 0x52, Branch::Pay, 1, Some(PREIMAGE)),
    ];
    refuse(
        "opposite-branches-of-one-source",
        Spec::new(27, parts(items, vec![env.own_hash()], vec![])),
    );
    let mut with_preimage = env.tx_lock(false, true);
    with_preimage.parts.items[1] = env.pending(7, 0x56, Branch::Pay, 0, Some(PREIMAGE));
    refuse("preimage-of-a-transaction-lock", with_preimage);
    let mut wrong = env.two_sources();
    wrong.parts.items[2] = env.pending(5, 0x54, Branch::Pay, 1, Some([0x42; 32]));
    refuse("preimage-that-does-not-pay", wrong);
    let mut fallback = env.one_source();
    fallback.parts.items[1] = env.pending(2, 0x51, Branch::Pay, 0, Some(PREIMAGE));
    refuse("plain-source-with-a-preimage", fallback);
    let items = vec![env.pending(2, 0x51, Branch::Pay, 0, None), env.settled(1)];
    refuse(
        "plain-input-is-not-a-settled-item",
        Spec::new(9, parts(items, vec![env.plain()], vec![])),
    );
    refuse(
        "amount-above-face-value",
        Spec {
            b: 22,
            ..env.one_source()
        },
    );
    refuse(
        "source-no-item-names",
        Spec::new(21, parts(vec![env.settled(0)], vec![env.plain()], vec![])),
    );
    let items = vec![
        env.settled(0),
        env.settled(9),
        env.pending(3, 0x52, Branch::Refund, 0, None),
    ];
    refuse(
        "own-input-is-an-item",
        Spec::new(28, parts(items, vec![env.own_hash()], vec![])),
    );
    let mut missing = env.own_lock();
    missing.parts.authorizations.retain(|m| m != &env.m(9));
    refuse("hold-set-misses-an-input", missing);
    let mut extra = env.one_item();
    extra.parts.authorizations.push(env.m(9));
    extra.parts.authorizations.sort();
    refuse("hold-set-has-another-identity", extra);
    let mut unsorted = env.one_source();
    unsorted.parts.authorizations.reverse();
    refuse("hold-set-not-in-order", unsorted);
}

fn references(f: &mut File, env: &Env) {
    let section = "The reference bytes";
    let all = analyze(env, &env.all_kinds());
    let names = [
        "plain",
        "own-hash",
        "own-point",
        "admitted-hash",
        "admitted-point",
    ];
    for (i, name) in names.iter().enumerate() {
        f.vector(
            &format!("source/reference-{name}"),
            section,
            json!({ "source": source_json(&all.claim.parts().sources[i]) }),
            json!({ "length": all.parsed.refs[i].len(), "reference": h(&all.parsed.refs[i]) }),
        );
    }
    let locked = analyze(env, &env.tx_lock(false, true));
    f.vector(
        "source/reference-admitted-tx",
        section,
        json!({ "source": source_json(&locked.claim.parts().sources[0]) }),
        json!({ "length": locked.parsed.refs[0].len(), "reference": h(&locked.parsed.refs[0]) }),
    );
    let counts = [
        ("none", env.one_item()),
        ("one", env.one_source()),
        ("two", env.two_sources()),
        ("three", env.three_sources()),
        ("five", env.all_kinds()),
    ];
    for (name, spec) in counts {
        let a = analyze(env, &spec);
        f.vector(
            &format!("source/references-root-{name}"),
            section,
            json!({ "sources": spec.parts.sources.iter().map(source_json).collect::<Vec<_>>() }),
            json!({
                "references": a.parsed.refs.iter().map(h).collect::<Vec<_>>(),
                "references_root": a.roots["references_root"],
            }),
        );
    }
}

fn source_rules(f: &mut File, env: &Env) {
    let section = "Sources and references";
    let keyset = env.keyset();
    let mut pair = vec![env.m(0), env.m(1)];
    pair.sort();
    let named = |inputs: Vec<Message>| Source::Plain {
        id: sid(0x51),
        inputs,
    };
    let items = || {
        vec![
            env.settled(0),
            env.settled(1),
            env.pending(2, 0x51, Branch::Pay, 0, None),
        ]
    };
    let with = |sources: Vec<Source>| Spec::new(30, parts(items(), sources, vec![]));
    let mut descending = pair.clone();
    descending.reverse();
    let refused = [
        ("inputs-not-increasing", with(vec![named(descending)])),
        ("no-inputs", with(vec![named(vec![])])),
        (
            "two-descriptions-of-one-id",
            with(vec![named(pair.clone()), named(pair[..1].to_vec())]),
        ),
    ];
    for (name, spec) in refused {
        assert!(spec.claim(keyset).is_err(), "{name}");
        f.vector(
            &format!("source/refuse-{name}"),
            section,
            spec.input(keyset),
            valid(false),
        );
    }
    let once = with(vec![named(pair.clone())]);
    let twice = with(vec![named(pair.clone()), named(pair)]);
    let (once, repeated) = (once.claim(keyset).unwrap(), twice.claim(keyset).unwrap());
    assert_eq!(once.digest(), repeated.digest());
    assert_eq!(repeated.parts().sources.len(), 1);
    f.vector(
        "source/same-description-twice-counts-once",
        section,
        twice.input(keyset),
        json!({ "E": h(repeated.digest()), "source_count": 1 }),
    );
}

fn certificates(f: &mut File, env: &Env) {
    let section = "The certificate";
    let keyset = env.keyset();
    let full = h(keyset.to_bytes());
    for (kind, name) in CERTIFICATES.iter().enumerate() {
        let cert = &env.certs[kind];
        let md = cert.metadata();
        let message = admission_message(keyset, md);
        schnorr_verify(keyset.issuer(), &message, &cert.signature()).unwrap();
        assert_eq!(
            &Certificate::from_bytes(keyset, &cert.to_bytes()).unwrap(),
            cert
        );
        f.vector(
            name,
            section,
            json!({
                "inputs": msgs(md.inputs()), "keyset": full, "signature": h(cert.signature().0),
                "source": h(md.source_id().as_bytes()), "terms": h(md.terms().to_bytes()),
            }),
            json!({
                "certificate": h(cert.to_bytes()), "message": h(message),
                "unsigned": h(md.unsigned_bytes()), "valid": true,
            }),
        );
    }

    let bytes = env.certs[0].to_bytes();
    let other = IssuerKeys::from_seed(&seed(), 1);
    let last = bytes.len() - 1;
    let cases: Vec<(&str, &Keyset, Vec<u8>)> = vec![
        (
            "signature-flipped",
            keyset,
            replaced(&bytes, last, &[bytes[last] ^ 1]),
        ),
        (
            "source-changed",
            keyset,
            replaced(&bytes, 43, &[bytes[43] ^ 1]),
        ),
        ("tag-version", keyset, replaced(&bytes, 10, &[0x09])),
        ("trailing-byte", keyset, [&bytes[..], &[0]].concat()),
        ("no-inputs", keyset, replaced(&bytes, 75, &[0; 4])),
        ("another-keyset", other.keyset(), bytes.clone()),
    ];
    for (name, under, bytes) in cases {
        assert!(Certificate::from_bytes(under, &bytes).is_err(), "{name}");
        f.vector(
            &format!("certificate/refuse-{name}"),
            section,
            json!({ "certificate": h(&bytes), "keyset": h(under.to_bytes()) }),
            valid(false),
        );
    }

    let root_of = |certs: &[&Certificate]| {
        let owned: Vec<Certificate> = certs.iter().map(|c| (*c).clone()).collect();
        source::metadata_root(keyset, &owned).unwrap()
    };
    let second = env.certificate(
        f,
        0,
        "metadata-root/two-signatures-one-metadata",
        "signature_2",
    );
    assert_ne!(second.signature(), env.certs[0].signature());
    let (z, v) = (&env.certs[0], &env.certs[1]);
    let roots: Vec<(&str, Vec<&Certificate>)> = vec![
        ("none", vec![]),
        ("one", vec![z]),
        ("two", vec![z, v]),
        ("two-signatures-one-metadata", vec![z, &second]),
    ];
    for (name, certs) in roots {
        let mut input = json!({
            "certificates": certs.iter().map(|c| h(c.to_bytes())).collect::<Vec<_>>(),
            "keyset": full,
        });
        if name == "two-signatures-one-metadata" {
            input["signature_2"] = json!(h(second.signature().0));
        }
        let root = root_of(&certs);
        if name == "two-signatures-one-metadata" {
            assert_eq!(root, root_of(&[z]));
        }
        f.vector(
            &format!("metadata-root/{name}"),
            section,
            input,
            json!({ "metadata_root": h(root), "valid": true }),
        );
    }
}

fn records(f: &mut File, env: &Env) {
    let keyset = env.keyset();
    let all = analyze(env, &env.all_kinds());
    let names = ["hash-lock", "point-lock"];
    for (i, name) in names.iter().enumerate() {
        let bytes = &all.bytes[all.parsed.activations[i].clone()];
        f.vector(
            &format!("activation/record-{name}"),
            "Activation records",
            activation_json(&all.claim.parts().activations[i]),
            json!({ "bytes": h(bytes), "length": bytes.len() }),
        );
    }
    let mut refuse = |name: &str, section: &str, spec: Spec| {
        assert!(spec.claim(keyset).is_err(), "{name}");
        f.vector(
            &format!("activation/refuse-{name}"),
            section,
            spec.input(keyset),
            valid(false),
        );
    };
    let mut plain = env.one_source();
    plain.parts.activations = vec![activation(0x51, 0)];
    refuse("source-is-not-admitted", "Activation records", plain);
    let mut reversed = env.all_kinds();
    reversed.parts.activations.reverse();
    refuse("not-in-source-order", "Activation records", reversed);
    let mut twice = env.two_sources();
    twice.parts.activations.push(activation(0x54, 0));
    refuse("record-twice", "Activation records", twice);
    let mut lock = env.tx_lock(false, true);
    lock.parts.activations = vec![activation(0x56, 0)];
    refuse("source-is-a-transaction-lock", "Activation records", lock);

    for (name, refund) in [("included", false), ("conflicted", true)] {
        let a = analyze(env, &env.tx_lock(refund, true));
        let bytes = &a.bytes[a.parsed.tx[0].clone()];
        f.vector(
            &format!("tx-record/{name}"),
            "Transaction records",
            tx_json(&a.claim.tx_records()[0]),
            json!({ "bytes": h(bytes), "length": bytes.len() }),
        );
    }
    let mut refuse = |name: &str, spec: Spec| {
        assert!(spec.claim(keyset).is_err(), "{name}");
        f.vector(
            &format!("tx-record/refuse-{name}"),
            "Transaction records",
            spec.input(keyset),
            valid(false),
        );
    };
    let record = |source: u8, fact| TxRecord {
        source: sid(source),
        fact,
    };
    refuse(
        "conflict-of-a-pay",
        env.tx_lock(false, false)
            .with_tx(vec![record(0x56, TxFact::Conflicted(tx_reference()))]),
    );
    refuse(
        "inclusion-of-a-refund",
        env.tx_lock(true, false)
            .with_tx(vec![record(0x56, TxFact::Included(tx_reference()))]),
    );
    refuse(
        "source-is-not-a-transaction-lock",
        env.one_source()
            .with_tx(vec![record(0x51, TxFact::Included(tx_reference()))]),
    );
    let twice = TxFact::Included(tx_reference());
    refuse(
        "two-records-of-one-source",
        env.tx_lock(false, false)
            .with_tx(vec![record(0x56, twice), record(0x56, twice)]),
    );
}

fn hold(f: &mut File, env: &Env) {
    let keyset = env.keyset();
    let spec = env.own_lock();
    let claim = spec.claim(keyset).unwrap();
    let p = env.publish(f, "publication/own-lock-lean", &claim);
    let context = claim.hold_context();

    let mut three: Vec<Message> = (0..3).map(|n| env.m(n)).collect();
    three.sort();
    let mut order = three.clone();
    order.reverse();
    let sets: Vec<(&str, Vec<Message>, usize, bool)> = vec![
        ("none", vec![], LIMIT, true),
        ("one", three[..1].to_vec(), LIMIT, true),
        ("three", three.clone(), LIMIT, true),
        ("refuse-unsorted", order, LIMIT, false),
        (
            "refuse-duplicate",
            vec![three[0].clone(), three[0].clone()],
            LIMIT,
            false,
        ),
        ("refuse-above-the-limit", three, 2, false),
    ];
    for (name, set, limit, ok) in sets {
        let root = authorization_root(&set, limit);
        assert_eq!(root.is_ok(), ok, "{name}");
        let output = match root {
            Ok(root) => json!({ "hold_root": h(root), "valid": true }),
            Err(_) => valid(false),
        };
        f.vector(
            &format!("hold-set/{name}"),
            "The hold root",
            json!({ "max_authorizations": limit, "messages": msgs(&set) }),
            output,
        );
    }

    f.vector(
        "hold/context",
        "The context",
        json!({
            "E": h(claim.digest()), "amount": claim.amount(), "base": h(context.base),
            "deposit": h(context.deposit),
        }),
        json!({ "context": h(context.to_bytes()), "length": context.to_bytes().len() }),
    );

    for (name, position) in [("alice-pay-0", 0), ("alice-pay-9", 9)] {
        let d = &env.ds[position];
        let root = env.alice.hold_root();
        let secret = d.hold_key(root).unwrap();
        assert_eq!(
            &x_only_pub(&secret.to_scalar().unwrap()),
            d.message().hold()
        );
        f.vector(
            &format!("hold/key-{name}"),
            "Hold signatures",
            json!({
                "a": h(EPHEMERAL), "amount": dec(d.amount().msat()), "branch": "pay",
                "position": position, "wallet_seed": h(ALICE),
            }),
            json!({
                "Q": h(d.message().hold()), "b_h": h(root.to_bytes()),
                "hold_secret": h(secret.0), "valid": true,
            }),
        );
    }
    let bob = OwnerKeys::from_seed(&[2; 32]).unwrap();
    assert!(env.ds[0].hold_key(bob.hold_root()).is_err());
    f.vector(
        "hold/key-refuse-another-wallets-hold-root",
        "Hold signatures",
        json!({
            "a": h(EPHEMERAL), "amount": dec(env.ds[0].amount().msat()), "branch": "pay",
            "position": 0, "wallet_seed": h([2u8; 32]),
        }),
        valid(false),
    );

    let records = p.envelope().records();
    let section = "What is signed";
    let input = |message: &Message, sig: &Signature, context: &[u8]| json!({ "context": h(context), "message": h(message.to_bytes()), "signature": h(sig.0) });
    for (name, record) in [("item", &records[0]), ("input-of-a-lock", &records[2])] {
        let digest = context.signing_digest(&record.message);
        schnorr_verify(record.message.hold(), &digest, &record.sig).unwrap();
        assert!(p.envelope().verify_record(&record.message).is_ok());
        f.vector(
            &format!("hold/signature-{name}"),
            section,
            input(&record.message, &record.sig, &context.to_bytes()),
            json!({ "digest": h(digest), "valid": true }),
        );
    }
    let (first, second) = (&records[0], &records[1]);
    let mut flipped = first.sig;
    flipped.0[40] ^= 1;
    let mut other_claim = context;
    other_claim.claim_digest[0] ^= 1;
    let refused = [
        ("flipped-signature", first.message.clone(), flipped, context),
        ("another-note", second.message.clone(), first.sig, context),
        (
            "another-claim",
            first.message.clone(),
            first.sig,
            other_claim,
        ),
    ];
    for (name, message, sig, context) in refused {
        let digest = context.signing_digest(&message);
        assert!(
            schnorr_verify(message.hold(), &digest, &sig).is_err(),
            "{name}"
        );
        f.vector(
            &format!("hold/signature-refuse-{name}"),
            section,
            input(&message, &sig, &context.to_bytes()),
            valid(false),
        );
    }
    let key = |n: usize| env.ds[n].hold_key(env.alice.hold_root()).unwrap();
    let signers = [
        ("another-notes-key", env.m(0), key(1)),
        ("zero-key", env.m(0), ScalarBytes([0; 32])),
    ];
    for (name, message, secret) in signers {
        let entry = [(message.clone(), secret)];
        assert!(Envelope::sign(context, &entry, LIMIT).is_err(), "{name}");
        f.vector(
            &format!("hold/sign-refuse-{name}"),
            section,
            json!({
                "context": h(context.to_bytes()), "hold_secret": h(secret.0),
                "message": h(message.to_bytes()),
            }),
            valid(false),
        );
    }
}

fn digest(f: &mut File, env: &Env) {
    let section = "The claim digest";
    let keyset = env.keyset();
    let claims = [
        ("one-item", env.one_item()),
        ("two-items-one-source", env.one_source()),
        ("own-lock", env.own_lock()),
        ("three-items-two-sources", env.two_sources()),
        ("three-sources", env.three_sources()),
        ("all-kinds", env.all_kinds()),
        ("tx-lock-included", env.tx_lock(false, true)),
        ("tx-lock-conflicted", env.tx_lock(true, true)),
        ("tx-lock-no-record", env.tx_lock(false, false)),
        ("funded", env.funded_claim()),
    ];
    for (name, spec) in claims {
        let a = analyze(env, &spec);
        f.vector(
            &format!("e/{name}"),
            section,
            spec.input(keyset),
            a.roots.clone(),
        );
    }

    let base = env.one_source();
    let original = *base.claim(keyset).unwrap().digest();
    let other_hub = IssuerKeys::from_seed(&seed(), 1);
    let mut changes: Vec<(&str, Spec, &Keyset, bool)> = vec![];
    let mut c = base.clone();
    c.ctx.base[0] ^= 1;
    changes.push(("base", c, keyset, true));
    let mut c = base.clone();
    c.ctx.deposit[35] ^= 1;
    changes.push(("deposit", c, keyset, true));
    changes.push((
        "amount",
        Spec {
            b: 20,
            ..base.clone()
        },
        keyset,
        true,
    ));
    let mut c = base.clone();
    c.parts.items.reverse();
    changes.push(("item-order", c, keyset, true));
    changes.push(("keyset", base.clone(), other_hub.keyset(), true));
    let mut c = base.clone();
    c.ctx.cap = 50;
    changes.push(("cap-is-not-in-it", c, keyset, false));
    for (name, spec, under, differs) in changes {
        let claim = spec.claim(under).unwrap();
        assert_eq!(claim.digest() != &original, differs, "{name}");
        f.vector(
            &format!("e-change/{name}"),
            section,
            spec.input(under),
            json!({ "E": h(claim.digest()) }),
        );
    }
}

fn publication_vector(
    f: &mut File,
    env: &Env,
    name: &str,
    spec: &Spec,
    p: &Publication,
    format: Format,
) {
    let keyset = env.keyset();
    let bytes = p.to_bytes(format);
    let decoded = Publication::from_bytes(format, keyset, LIMIT, &bytes).unwrap();
    assert_eq!(decoded.claim().digest(), p.claim().digest());
    assert_eq!(decoded.to_bytes(format), bytes);
    f.vector(
        &format!("publication/{name}"),
        "The publication",
        json!({
            "claim": spec.input(keyset), "format": format_name(format),
            "signatures": signatures(p),
        }),
        json!({
            "E": h(p.claim().digest()), "bytes": h(&bytes), "length": bytes.len(), "valid": true,
        }),
    );
}

struct Reader<'a> {
    env: &'a Env,
}

impl Reader<'_> {
    fn refuse(
        &self,
        f: &mut File,
        (name, section): (&str, &str),
        (format, limit): (Format, usize),
        bytes: Vec<u8>,
    ) {
        self.refuse_under(
            f,
            (name, section),
            (format, limit),
            self.env.keyset(),
            bytes,
        );
    }

    fn refuse_under(
        &self,
        f: &mut File,
        (name, section): (&str, &str),
        (format, limit): (Format, usize),
        keyset: &Keyset,
        bytes: Vec<u8>,
    ) {
        assert!(
            Publication::from_bytes(format, keyset, limit, &bytes).is_err(),
            "{name}"
        );
        f.vector(
            &format!("publication/refuse-{name}"),
            section,
            json!({
                "format": format_name(format), "keyset": h(keyset.to_bytes()),
                "max_authorizations": limit, "publication": h(bytes),
            }),
            valid(false),
        );
    }
}

fn publications(f: &mut File, env: &Env) {
    let keyset = env.keyset();
    let one = env.one_item();
    let one_claim = one.claim(keyset).unwrap();
    let one_p = env.publish(f, "publication/one-item-lean", &one_claim);
    assert_eq!(one_p.to_bytes(Format::Lean).len(), 304);
    assert_eq!(one_p.to_bytes(Format::Tx).len(), 308);
    publication_vector(f, env, "one-item-lean", &one, &one_p, Format::Lean);
    publication_vector(f, env, "one-item-tx", &one, &one_p, Format::Tx);

    let lock = env.own_lock();
    let lock_claim = lock.claim(keyset).unwrap();
    let lock_p = env.publish(f, "publication/own-lock-lean", &lock_claim);
    for format in [Format::Legacy, Format::Compact, Format::Lean, Format::Tx] {
        let name = format!("own-lock-{}", format_name(format));
        publication_vector(f, env, &name, &lock, &lock_p, format);
    }

    let two = env.two_sources();
    let two_claim = two.claim(keyset).unwrap();
    let two_p = env.publish(f, "publication/two-sources-lean", &two_claim);
    publication_vector(f, env, "two-sources-lean", &two, &two_p, Format::Lean);

    let three = env.three_sources();
    let three_claim = three.claim(keyset).unwrap();
    let three_p = env.publish(f, "publication/three-sources-tx", &three_claim);
    publication_vector(f, env, "three-sources-tx", &three, &three_p, Format::Tx);

    let all = env.all_kinds();
    let all_claim = all.claim(keyset).unwrap();
    let all_p = env.publish(f, "publication/all-kinds-tx", &all_claim);
    publication_vector(f, env, "all-kinds-tx", &all, &all_p, Format::Tx);

    let locked = env.tx_lock(false, true);
    let locked_claim = locked.claim(keyset).unwrap();
    let locked_p = env.publish(f, "publication/tx-lock-tx", &locked_claim);
    publication_vector(f, env, "tx-lock-tx", &locked, &locked_p, Format::Tx);

    let funded = env.funded_claim();
    let funded_claim = funded.claim(keyset).unwrap();
    let funded_p = env.publish(f, "publication/funded-tx", &funded_claim);
    publication_vector(f, env, "funded-tx", &funded, &funded_p, Format::Tx);

    readers(f, env, &lock_p, &two_p, &three_p, &locked_p);
}

fn readers(
    f: &mut File,
    env: &Env,
    lock_p: &Publication,
    two_p: &Publication,
    three_p: &Publication,
    locked_p: &Publication,
) {
    let reader = Reader { env };
    let lean = lock_p.to_bytes(Format::Lean);
    let p = parse(&lean, false);
    let at = |range: &Range<usize>| range.start;
    let checked = "What a reader checks";
    let lean_args = (Format::Lean, LIMIT);

    reader.refuse(
        f,
        ("trailing-byte", checked),
        lean_args,
        [&lean[..], &[0]].concat(),
    );
    reader.refuse(
        f,
        ("one-byte-short", checked),
        lean_args,
        lean[..lean.len() - 1].to_vec(),
    );
    reader.refuse(
        f,
        ("magic-of-tx", "The published bytes"),
        lean_args,
        replaced(&lean, 8, &[4]),
    );
    reader.refuse(
        f,
        ("magic-of-legacy", "The published bytes"),
        lean_args,
        replaced(&lean, 8, &[2]),
    );
    reader.refuse(
        f,
        ("tx-format-reads-lean-bytes", "The published bytes"),
        (Format::Tx, LIMIT),
        lean.clone(),
    );
    let other = IssuerKeys::from_seed(&seed(), 1);
    reader.refuse_under(
        f,
        ("another-keyset", checked),
        lean_args,
        other.keyset(),
        lean.clone(),
    );
    reader.refuse(
        f,
        ("item-count-above-64", "Limits"),
        lean_args,
        replaced(&lean, 117, &65u32.to_be_bytes()),
    );
    reader.refuse(
        f,
        ("source-count-above-64", "Limits"),
        lean_args,
        replaced(&lean, p.source_count_at, &65u32.to_be_bytes()),
    );
    reader.refuse(
        f,
        ("records-above-max-authorizations", "Limits"),
        (Format::Lean, 2),
        lean.clone(),
    );
    let pending = at(&p.items[1]);
    reader.refuse(
        f,
        ("item-kind", "Items"),
        lean_args,
        replaced(&lean, at(&p.items[0]), &[3]),
    );
    reader.refuse(
        f,
        ("item-branch", "Items"),
        lean_args,
        replaced(&lean, pending + 137, &[2]),
    );
    reader.refuse(
        f,
        ("item-preimage-flag", "Items"),
        lean_args,
        replaced(&lean, pending + 142, &[2]),
    );
    reader.refuse(
        f,
        ("item-message-not-on-curve", "Items"),
        lean_args,
        replaced(&lean, at(&p.items[0]) + 1, &NOT_ON_CURVE_X),
    );
    reader.refuse(
        f,
        ("source-kind", checked),
        lean_args,
        replaced(&lean, at(&p.sources[0]), &[4]),
    );
    reader.refuse(
        f,
        ("record-form", checked),
        lean_args,
        replaced(&lean, at(&p.records[0]), &[2]),
    );
    let item_form = p.records.iter().find(|r| lean[r.start] == 0).unwrap();
    reader.refuse(
        f,
        ("record-item-index-beyond-the-items", checked),
        lean_args,
        replaced(&lean, item_form.start + 1, &[2]),
    );
    let end = p.records.last().unwrap().end;
    reader.refuse(
        f,
        ("record-signature-flipped", checked),
        lean_args,
        replaced(&lean, end - 1, &[lean[end - 1] ^ 1]),
    );
    let last = p.records.last().unwrap().clone();
    let fewer = replaced(
        &spliced(&lean, last, &[]),
        p.records_at,
        &2u32.to_be_bytes(),
    );
    reader.refuse(
        f,
        ("record-set-is-not-the-hold-set", checked),
        lean_args,
        fewer,
    );
    let index = usize::from(lean[item_form.start + 1]);
    let message = lock_p.claim().parts().items[index].message().to_bytes();
    let other_form = [
        &[1][..],
        &message,
        &lean[item_form.start + 2..item_form.end],
    ]
    .concat();
    reader.refuse(
        f,
        ("item-record-in-the-other-form", checked),
        lean_args,
        spliced(&lean, item_form.clone(), &other_form),
    );

    let two = two_p.to_bytes(Format::Lean);
    let q = parse(&two, false);
    let cert_end = q.sources[1].end;
    reader.refuse(
        f,
        ("certificate-signature", checked),
        lean_args,
        replaced(&two, cert_end - 1, &[two[cert_end - 1] ^ 1]),
    );

    let three = three_p.to_bytes(Format::Tx);
    let t = parse(&three, true);
    let swapped = [
        &three[..t.sources[0].start],
        &three[t.sources[1].clone()],
        &three[t.sources[0].clone()],
        &three[t.sources[1].end..],
    ]
    .concat();
    reader.refuse(
        f,
        ("sources-out-of-order", checked),
        (Format::Tx, LIMIT),
        swapped,
    );
    let repeated = replaced(
        &spliced(
            &three,
            t.sources[0].end..t.sources[0].end,
            &three[t.sources[0].clone()],
        ),
        t.source_count_at,
        &4u32.to_be_bytes(),
    );
    reader.refuse(
        f,
        ("source-repeated", checked),
        (Format::Tx, LIMIT),
        repeated,
    );
    let to_lean = |bytes: &[u8], p: &Parsed| {
        let without = spliced(bytes, p.tx_count_at..p.records_at, &[]);
        replaced(&without, 8, &[3])
    };
    reader.refuse(
        f,
        ("point-lock-of-her-own-below-tx", checked),
        lean_args,
        to_lean(&three, &t),
    );
    let locked = locked_p.to_bytes(Format::Tx);
    let l = parse(&locked, true);
    reader.refuse(
        f,
        ("transaction-lock-below-tx", checked),
        lean_args,
        to_lean(&locked, &l),
    );
}

fn filings(f: &mut File, env: &Env) {
    let keyset = env.keyset();
    let note = env.settled_note(f);
    let one = env.one_item();
    let one_p = env.publish(f, "publication/one-item-lean", &one.claim(keyset).unwrap());
    let funded = env.funded_claim();
    let funded_p = env.publish(f, "publication/funded-tx", &funded.claim(keyset).unwrap());
    let output = FundedOutput::from_opening(keyset, env.ds[1].opening()).unwrap();

    let cases = [
        ("one-item-legacy", Format::Legacy, &one, &one_p, vec![]),
        ("one-item-compact", Format::Compact, &one, &one_p, vec![]),
        ("one-item-lean", Format::Lean, &one, &one_p, vec![]),
        ("one-item-tx", Format::Tx, &one, &one_p, vec![]),
        (
            "funded-legacy",
            Format::Legacy,
            &funded,
            &funded_p,
            vec![output],
        ),
        (
            "funded-compact",
            Format::Compact,
            &funded,
            &funded_p,
            vec![output],
        ),
        ("funded-tx", Format::Tx, &funded, &funded_p, vec![output]),
    ];
    let mut baseline = vec![];
    for (name, format, spec, p, outputs) in cases {
        let witness = Witness {
            notes: vec![note.clone()],
            sources: vec![],
            activations: vec![],
            funded: outputs.to_vec(),
        };
        let filing = Filing::new(p.clone(), witness).unwrap();
        let bytes = filing.to_bytes(format);
        let decoded = Filing::from_bytes(format, keyset, LIMIT, &bytes).unwrap();
        assert_eq!(decoded.to_bytes(format), bytes);
        let blob = p.to_bytes(format);
        let mut input = json!({
            "claim": spec.input(keyset), "format": format_name(format),
            "funded": outputs.iter().map(|o| h(o.to_bytes())).collect::<Vec<_>>(),
            "signatures": signatures(p),
        });
        input["note"] = json!(h(note.to_bytes()));
        f.vector(
            &format!("filing/{name}"),
            "The filing",
            input,
            json!({
                "bytes": h(&bytes), "length": bytes.len(), "prefix": h(&bytes[..9]),
                "publication": h(&blob), "valid": true,
            }),
        );
        if name == "one-item-lean" {
            baseline = bytes;
        }
    }

    let blob_len = one_p.to_bytes(Format::Lean).len();
    let notes_at = 9 + 4 + blob_len;
    let lean = Format::Lean;
    let flip = |at: usize| replaced(&baseline, at, &[baseline[at] ^ 1]);
    let refused: Vec<(&str, &str, Vec<u8>)> = vec![
        (
            "trailing-byte",
            "What a reader checks",
            [&baseline[..], &[0]].concat(),
        ),
        (
            "one-byte-short",
            "What a reader checks",
            baseline[..baseline.len() - 1].to_vec(),
        ),
        (
            "prefix",
            "The published bytes",
            replaced(&baseline, 8, &[0x15]),
        ),
        (
            "funded-prefix-without-outputs",
            "The filing",
            replaced(&baseline, 8, &[0x13]),
        ),
        (
            "note-count-is-not-the-settled-items",
            "The filing",
            replaced(&baseline, notes_at, &0u32.to_be_bytes()),
        ),
        (
            "note-count-above-64",
            "Limits",
            replaced(&baseline, notes_at, &65u32.to_be_bytes()),
        ),
        (
            "publication-blob-above-64000",
            "Limits",
            replaced(&baseline, 9, &64_001u32.to_be_bytes()),
        ),
        (
            "note-issuance-flipped",
            "The filing",
            flip(notes_at + 4 + 4 + 60),
        ),
    ];
    for (name, section, bytes) in refused {
        assert!(
            Filing::from_bytes(lean, keyset, LIMIT, &bytes).is_err(),
            "{name}"
        );
        f.vector(
            &format!("filing/refuse-{name}"),
            section,
            json!({
                "filing": h(bytes), "format": format_name(lean), "keyset": h(keyset.to_bytes()),
                "max_authorizations": LIMIT,
            }),
            valid(false),
        );
    }
}

fn base_point(value: u64) -> Point {
    Point::from_projective(&generator_mul(&Scalar::from(value)))
}

fn party(value: u64) -> Party {
    let mut script = vec![0x51, 0x20];
    script.extend(base_point(value + 3).x_only());
    Party {
        funding: base_point(value).x_only(),
        payment: base_point(value + 1).x_only(),
        delayed: base_point(value + 2).x_only(),
        payout_script: script,
    }
}

fn contract_base(nonce: u8, deposit: [u8; 36], cap: u32, keyset: Keyset) -> Base {
    let id = 20;
    Base::new(BaseParts {
        nonce: [nonce; 32],
        holder_wots: [5; 32],
        funded: [1; 32],
        claim_key: base_point(19).x_only(),
        keyset,
        deposit,
        cap,
        parties: [party(23), party(29)],
        graph: GraphTerms {
            id,
            unit_sats: 1,
            bits: 21,
            low_bits: 9,
            deposit_units: 4,
            close_height: 1_000,
            reserve_alice: 0,
            reserve_hub: 100_000,
            to_self_delay: 6,
            commit_fee: 1_000,
            presign_fee: 1_000,
            dust: 330,
            delta: 6,
            delta_prime: 6,
            deadline_margin: 8,
            request_height: 800,
            response_window: 12,
            publication_window: 3,
            contest_window: 12,
            assert_window: 12,
            challenge_window: 24,
            answer_window: 12,
        },
        recipe: Recipe {
            graph_version: 3,
            program: [11; 32],
            setup: [13; 32],
            instances: 4,
            kept: 2,
        },
        chain: ChainTerms {
            checkpoint: Checkpoint::genesis(PROFILE).unwrap(),
            funding_depth: 1,
            work_depth: 6,
            max_headers: 1_000,
        },
        limits: Limits {
            max_transaction_bytes: 100_000,
            max_publication_bytes: 64_000,
            max_authorizations: LIMIT as u32,
            max_source_inputs: 128,
        },
        fees: Fees {
            max_rate_sat_per_kvb: 10_000,
            opening_fee_quote: 3_000,
        },
        close: Close {
            script: vec![],
            fee: 0,
        },
    })
    .unwrap()
}

fn bind(f: &mut File, env: &Env) {
    let keyset = env.keyset();
    let base = contract_base(53, deposit(), CAP, keyset.clone());
    let spec = Spec {
        ctx: Context {
            base: base.digest(),
            deposit: base.parts().deposit,
            cap: base.parts().cap,
        },
        ..env.one_item()
    };
    let claim = spec.claim(keyset).unwrap();
    let fresh = Publication::sign(claim.clone(), &env.hold_keys(&claim), LIMIT).unwrap();
    let p = f
        .kept("bind/valid", "publication")
        .and_then(|b| Publication::from_bytes(Format::Tx, keyset, LIMIT, &b).ok())
        .filter(|p| p.claim().digest() == claim.digest())
        .unwrap_or(fresh);
    let bytes = p.to_bytes(Format::Tx);
    let request = Request {
        amount: claim.amount(),
        claim_digest: *claim.digest(),
    };
    let mut other_deposit = deposit();
    other_deposit[0] ^= 1;
    let other_keyset = IssuerKeys::from_seed(&seed(), 1);
    let flipped = {
        let mut e = *claim.digest();
        e[31] ^= 1;
        e
    };
    let cases: Vec<(&str, Base, Request)> = vec![
        ("valid", base.clone(), request),
        (
            "refuse-another-base",
            contract_base(54, deposit(), CAP, keyset.clone()),
            request,
        ),
        (
            "refuse-another-deposit",
            contract_base(53, other_deposit, CAP, keyset.clone()),
            request,
        ),
        (
            "refuse-another-cap",
            contract_base(53, deposit(), CAP + 1, keyset.clone()),
            request,
        ),
        (
            "refuse-another-keyset",
            contract_base(53, deposit(), CAP, other_keyset.keyset().clone()),
            request,
        ),
        (
            "refuse-another-amount",
            base.clone(),
            Request {
                amount: request.amount - 1,
                ..request
            },
        ),
        (
            "refuse-another-digest",
            base.clone(),
            Request {
                claim_digest: flipped,
                ..request
            },
        ),
    ];
    for (name, base, request) in cases {
        let ok = name == "valid";
        assert_eq!(p.bind(&base, &request).is_ok(), ok, "{name}");
        let parts = base.parts();
        let input = json!({
            "base": {
                "cap": parts.cap, "deposit": h(parts.deposit), "digest": h(base.digest()),
                "keyset_id": h(parts.keyset.id()),
            },
            "format": "tx",
            "publication": h(&bytes),
            "request": { "E": h(request.claim_digest), "b": request.amount },
        });
        f.vector(
            &format!("bind/{name}"),
            "Overview",
            input,
            if ok {
                json!({ "E": h(claim.digest()), "valid": true })
            } else {
                valid(false)
            },
        );
    }
}

fn plain_tx(tag: u8, script: Vec<u8>) -> Transaction {
    Transaction {
        version: transaction::Version::TWO,
        lock_time: absolute::LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint {
                txid: Txid::from_byte_array([tag; 32]),
                vout: 1,
            },
            ..Default::default()
        }],
        output: vec![TxOut {
            value: Amount::ZERO,
            script_pubkey: ScriptBuf::from_bytes(script),
        }],
    }
}

fn coinbase() -> Transaction {
    Transaction {
        version: transaction::Version::TWO,
        lock_time: absolute::LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint::null(),
            script_sig: ScriptBuf::from_bytes(vec![1, 1, 0, 0]),
            ..Default::default()
        }],
        output: vec![TxOut {
            value: Amount::from_sat(50_000),
            script_pubkey: ScriptBuf::from_bytes(vec![0x51]),
        }],
    }
}

struct Mined {
    block: Block,
    raw: Vec<u8>,
    activation: ActivationRef,
    chain: Chain,
}

fn mined(genesis: &Checkpoint) -> Mined {
    let previous: Header = deserialize(genesis.header()).unwrap();
    let txdata = vec![
        coinbase(),
        plain_tx(0x21, vec![0x6a, 1, 1]),
        plain_tx(0x22, chain::activation_script(&PREIMAGE)),
        plain_tx(0x23, vec![0x6a, 1, 3]),
    ];
    let mut block = Block {
        header: Header {
            version: Version::from_consensus(4),
            prev_blockhash: previous.block_hash(),
            merkle_root: previous.merkle_root,
            time: previous.time + 600,
            bits: CompactTarget::from_consensus(0x207fffff),
            nonce: 0,
        },
        txdata,
    };
    block.header.merkle_root = block.compute_merkle_root().unwrap();
    while block.header.validate_pow(block.header.target()).is_err() {
        block.header.nonce += 1;
    }
    let activation = ActivationRef {
        height: 1,
        block_hash: block.block_hash().to_byte_array(),
        txid: block.txdata[2].compute_txid().to_byte_array(),
        output: 0,
    };
    let header = serialize(&block.header).try_into().unwrap();
    let chain = Chain::verify(genesis.clone(), &genesis.commitment(), vec![header], 100).unwrap();
    Mined {
        raw: serialize(&block),
        block,
        activation,
        chain,
    }
}

fn blob(bytes: &[u8]) -> Vec<u8> {
    [&(bytes.len() as u32).to_be_bytes()[..], bytes].concat()
}

fn paths(list: &[[u8; 32]]) -> Vec<u8> {
    [&(list.len() as u32).to_be_bytes()[..], &list.concat()].concat()
}

/// An inclusion's bytes by the layout of the chapter.
fn inclusion_bytes(i: &Inclusion) -> Vec<u8> {
    [
        blob(&i.transaction),
        i.index.to_be_bytes().to_vec(),
        paths(&i.siblings),
        blob(&i.coinbase),
        paths(&i.coinbase_siblings),
    ]
    .concat()
}

fn inclusion_json(i: &Inclusion) -> Value {
    json!({
        "coinbase": h(&i.coinbase),
        "coinbase_siblings": i.coinbase_siblings.iter().map(h).collect::<Vec<_>>(),
        "index": i.index, "siblings": i.siblings.iter().map(h).collect::<Vec<_>>(),
        "transaction": h(&i.transaction),
    })
}

fn find(haystack: &[u8], needle: &[u8]) -> usize {
    let at = haystack
        .windows(needle.len())
        .position(|w| w == needle)
        .expect("the bytes are in the filing");
    assert!(haystack[at + 1..]
        .windows(needle.len())
        .all(|w| w != needle));
    at
}

struct Anchored {
    spec: Spec,
    funded: Spec,
    certificate: Certificate,
    certified: Vec<Signature>,
    own_signed: SignedProposal,
    own_note: Note,
    witnesses: Vec<(ProposalId, SourceWitness)>,
    mined: Mined,
    genesis: Checkpoint,
}

impl Anchored {
    fn new(f: &File, env: &Env) -> Anchored {
        let (keyset, name) = (env.keyset(), "filing/anchored-lean");
        let genesis = Checkpoint::genesis(PROFILE).unwrap();
        let terms = TimedTerms::new(
            PROFILE,
            genesis.commitment(),
            1_000,
            3,
            Sha256::digest(PREIMAGE).into(),
        )
        .unwrap();
        let bob = OwnerKeys::from_seed(&[2; 32]).unwrap();
        let payer = Ephemeral::from_scalar(ScalarBytes([0x35; 32]).to_scalar().unwrap()).unwrap();
        let from_bob = |amount: u64, branch: Branch, position: usize| {
            let d = payer.derive(&bob.address(), Msat::from_msat(amount), branch, position);
            d.unwrap()
        };
        let output = |d: &Derivation| Output::from_derivation(keyset, d).unwrap();
        let lock = |refund: &Derivation| {
            TimedLock::new(terms.clone(), vec![output(refund)], Msat::ZERO).unwrap()
        };
        let proposal = |input: &Derivation, pay: &Derivation, refund: &Derivation| {
            Proposal::new(
                keyset,
                vec![input.message().clone()],
                payer.public(),
                vec![output(pay)],
                Msat::ZERO,
                Some(lock(refund)),
            )
            .unwrap()
        };

        let bob_input = from_bob(5_000, Branch::Pay, 20);
        let admitted = proposal(&bob_input, &env.ds[5], &from_bob(5_000, Branch::Refund, 21));
        let bob_secret = bob_input
            .ownership()
            .owner_secret(bob.spend_secret())
            .unwrap();
        let certificate = f
            .kept(name, "certificate")
            .and_then(|b| Certificate::from_bytes(keyset, &b).ok());
        let certified = f
            .kept(name, "certified_signatures")
            .filter(|b| b.len() % 64 == 0)
            .map(|b| {
                b.chunks(64)
                    .map(|s| Signature(s.try_into().unwrap()))
                    .collect::<Vec<_>>()
            });
        let kept = certificate.zip(certified).filter(|(c, s)| {
            c.authenticate_source(keyset, &admitted, s).is_ok()
                && c.metadata().source_id() == admitted.id()
        });
        let (certificate, certified) = kept.unwrap_or_else(|| {
            let signed = SignedProposal::sign(
                keyset,
                admitted.clone(),
                Authorization::Plain,
                &[bob_secret],
            )
            .unwrap();
            let c = Certificate::attest(&env.hub, &signed).unwrap();
            (c, signed.signatures().to_vec())
        });

        let own_input = &env.ds[9];
        let own = proposal(own_input, &from_bob(1_000, Branch::Pay, 22), &env.ds[3]);
        let own_secret = own_input
            .ownership()
            .owner_secret(env.alice.spend_secret())
            .unwrap();
        let own_signed = f
            .kept(name, "own_signed")
            .and_then(|b| SignedProposal::from_bytes(keyset, &b).ok())
            .filter(|s| s.proposal() == &own)
            .unwrap_or_else(|| {
                SignedProposal::sign(keyset, own.clone(), Authorization::Plain, &[own_secret])
                    .unwrap()
            });
        let own_note = f
            .kept(name, "own_note")
            .and_then(|b| Note::from_bytes(keyset, &b).ok())
            .filter(|n| n.message() == own_input.message() && n.amount() == own_input.amount())
            .unwrap_or_else(|| {
                let c = own_input.commitment(keyset);
                let issued = env.hub.value().issue(&NOTE_CTX, 1, &c).unwrap();
                Note::new(keyset, own_input.opening(), NOTE_CTX, 1, issued).unwrap()
            });

        let admitted_id = certificate.metadata().source_id();
        let items = vec![
            env.settled(0),
            Item::Pending {
                message: env.ds[3].message().clone(),
                amount: env.ds[3].amount(),
                blinding: env.ds[3].blinding(),
                source: own.id(),
                branch: Branch::Refund,
                index: 0,
                preimage: None,
            },
            Item::Pending {
                message: env.ds[5].message().clone(),
                amount: env.ds[5].amount(),
                blinding: env.ds[5].blinding(),
                source: admitted_id,
                branch: Branch::Pay,
                index: 0,
                preimage: Some(PREIMAGE),
            },
        ];
        let mut sources = vec![
            Source::Admitted(certificate.clone()),
            Source::OwnInputs {
                id: own.id(),
                inputs: vec![own_input.message().clone()],
                terms: terms.clone().into(),
            },
        ];
        sources.sort_by_key(|s| *s.id().as_bytes());
        let mut witnesses = vec![
            (
                admitted_id,
                SourceWitness::Certified {
                    proposal: admitted,
                    signatures: certified.clone(),
                },
            ),
            (
                own.id(),
                SourceWitness::Signed {
                    signed: own_signed.clone(),
                    notes: vec![own_note.clone()],
                },
            ),
        ];
        witnesses.sort_by_key(|(id, _)| *id.as_bytes());
        let mined = mined(&genesis);
        let record = ActivationRecord {
            source: admitted_id,
            reference: mined.activation,
        };
        let spec = Spec::new(29, parts(items.clone(), sources.clone(), vec![record]));
        let mut funded_items = items;
        funded_items.insert(1, env.funded(1, 0));
        let funded = Spec::new(29, parts(funded_items, sources, vec![record]));
        Anchored {
            spec,
            funded,
            certificate,
            certified,
            own_signed,
            own_note,
            witnesses,
            mined,
            genesis,
        }
    }

    fn witness(&self, settled: &Note, funded: Vec<FundedOutput>) -> Witness {
        let inclusion = Inclusion::capture(&self.mined.raw, 2, self.mined.raw.len()).unwrap();
        Witness {
            notes: vec![settled.clone()],
            sources: self.witnesses.iter().map(|(_, w)| w.clone()).collect(),
            activations: vec![ActivationWitness {
                inclusion,
                anchor: Some(self.genesis.clone()),
            }],
            funded,
        }
    }

    fn sources_json(&self) -> Value {
        json!(self
            .witnesses
            .iter()
            .map(|(_, w)| match w {
                SourceWitness::Signed { signed, notes } => json!({
                    "kind": 0,
                    "notes": notes.iter().map(|n| h(n.to_bytes())).collect::<Vec<_>>(),
                    "signed": h(signed.to_bytes()),
                }),
                SourceWitness::Certified {
                    proposal,
                    signatures,
                } => json!({
                    "commitment": h(proposal.commitment_bytes()), "kind": 1,
                    "signatures": signatures.iter().map(|s| h(s.0)).collect::<Vec<_>>(),
                }),
            })
            .collect::<Vec<_>>())
    }
}

fn anchored(f: &mut File, env: &Env) {
    let keyset = env.keyset();
    let a = Anchored::new(f, env);
    let note = env.settled_note(f);
    let funded_output = FundedOutput::from_opening(keyset, env.ds[1].opening()).unwrap();
    let filing_section = "The filing";
    let mut baseline: Option<(Vec<u8>, Inclusion)> = None;

    let cases = [
        ("anchored-lean", Format::Lean, false),
        ("anchored-tx", Format::Tx, false),
        ("funded-anchored-tx", Format::Tx, true),
    ];
    for (name, format, funded) in cases {
        let spec = if funded { &a.funded } else { &a.spec };
        let owner = if funded {
            "filing/funded-anchored-tx"
        } else {
            "filing/anchored-lean"
        };
        let p = env.publish(f, owner, &spec.claim(keyset).unwrap());
        let outputs = if funded { vec![funded_output] } else { vec![] };
        let witness = a.witness(&note, outputs.clone());
        let filing = Filing::new(p.clone(), witness.clone()).unwrap();
        let bytes = filing.to_bytes(format);
        let decoded = Filing::from_bytes(format, keyset, LIMIT, &bytes).unwrap();
        assert_eq!(decoded.to_bytes(format), bytes);
        let prefix = bytes[..9].to_vec();
        let expected = match (format, funded) {
            (Format::Lean, false) => 0x12,
            (_, false) => 0x22,
            _ => 0x23,
        };
        assert_eq!(prefix[8], expected);
        let inclusion = &witness.activations[0].inclusion;
        let included = inclusion_bytes(inclusion);
        let at = find(&bytes, &included);
        let anchor = a.genesis.to_bytes();
        assert_eq!(
            bytes[at + included.len()..][..4 + anchor.len()],
            blob(&anchor)
        );
        let input = json!({
            "activations": [{ "anchor": h(&anchor), "inclusion": inclusion_json(inclusion) }],
            "certificate": h(a.certificate.to_bytes()),
            "certified_signatures": h(a.certified.iter().flat_map(|s| s.0).collect::<Vec<u8>>()),
            "claim": spec.input(keyset), "format": format_name(format),
            "funded": outputs.iter().map(|o| h(o.to_bytes())).collect::<Vec<_>>(),
            "note": h(note.to_bytes()), "own_note": h(a.own_note.to_bytes()),
            "own_signed": h(a.own_signed.to_bytes()), "signatures": signatures(&p),
            "sources": a.sources_json(),
        });
        f.vector(
            &format!("filing/{name}"),
            filing_section,
            input,
            json!({
                "bytes": h(&bytes), "length": bytes.len(), "prefix": h(&prefix),
                "publication": h(p.to_bytes(format)), "valid": true,
            }),
        );
        if name == "anchored-lean" {
            baseline = Some((bytes, inclusion.clone()));
        }
    }

    let (bytes, inclusion) = baseline.unwrap();
    let keyset_ref = keyset;
    let included = inclusion_bytes(&inclusion);
    let at = find(&bytes, &included);
    let flip = |at: usize| replaced(&bytes, at, &[bytes[at] ^ 1]);
    let commitment = a
        .witnesses
        .iter()
        .find_map(|(_, w)| match w {
            SourceWitness::Certified { proposal, .. } => Some(proposal.commitment_bytes()),
            _ => None,
        })
        .unwrap();
    let kind_at = find(&bytes, &commitment) - 5;
    let path_count_at = at + 4 + inclusion.transaction.len() + 4;
    assert_eq!(bytes[kind_at], 1);
    let refused: Vec<(&str, &str, Vec<u8>)> = vec![
        (
            "source-witness-kind",
            filing_section,
            replaced(&bytes, kind_at, &[2]),
        ),
        (
            "source-witness-of-another-proposal",
            filing_section,
            flip(kind_at + 5 + commitment.len() - 1),
        ),
        (
            "path-count-beyond-the-bytes",
            "The inclusion",
            replaced(&bytes, path_count_at, &0xffff_ffffu32.to_be_bytes()),
        ),
        (
            "anchor-checkpoint-flipped",
            filing_section,
            flip(at + included.len() + 4 + 9),
        ),
    ];
    for (name, section, refused) in refused {
        assert!(
            Filing::from_bytes(Format::Lean, keyset_ref, LIMIT, &refused).is_err(),
            "{name}"
        );
        f.vector(
            &format!("filing/refuse-{name}"),
            section,
            json!({
                "filing": h(refused), "format": format_name(Format::Lean),
                "keyset": h(keyset.to_bytes()), "max_authorizations": LIMIT,
            }),
            valid(false),
        );
    }
    inclusions(f, &a);
}

fn inclusions(f: &mut File, a: &Anchored) {
    let m = &a.mined;
    let header: [u8; 80] = serialize(&m.block.header).try_into().unwrap();
    let section = "The inclusion";
    let max = m.raw.len();
    let capture = |index: usize| Inclusion::capture(&m.raw, index, max).unwrap();
    let input = |i: &Inclusion| {
        let mut v = inclusion_json(i);
        v["header"] = json!(h(header));
        v
    };
    for index in [1usize, 2, 3] {
        let i = capture(index);
        let included = i.verify(&m.chain, 1, max).unwrap();
        assert_eq!(i.siblings.len(), 2);
        assert_eq!(
            included.transaction().txid(),
            m.block.txdata[index].compute_txid().to_byte_array()
        );
        f.vector(
            &format!("inclusion/index-{index}-of-4"),
            section,
            input(&i),
            json!({
                "bytes": h(inclusion_bytes(&i)), "merkle_root": h(&header[36..68]),
                "txid": h(included.transaction().txid()), "valid": true,
            }),
        );
    }
    let good = capture(2);
    let mut flipped = good.clone();
    flipped.siblings[0][0] ^= 1;
    let mut zero = good.clone();
    zero.index = 0;
    let mut beyond = good.clone();
    beyond.index = 4;
    let mut short = good.clone();
    short.coinbase_siblings.pop();
    let mut deep = good.clone();
    deep.siblings = vec![[0x11; 32]; 32];
    deep.coinbase_siblings = vec![[0x11; 32]; 32];
    let mut as_coinbase = good.clone();
    as_coinbase.transaction = good.coinbase.clone();
    as_coinbase.index = 1;
    let refused = [
        ("sibling-flipped", flipped),
        ("index-zero", zero),
        ("index-beyond-the-tree", beyond),
        ("paths-of-different-lengths", short),
        ("32-siblings", deep),
        ("coinbase-as-the-transaction", as_coinbase),
    ];
    for (name, i) in refused {
        assert!(i.verify(&m.chain, 1, max).is_err(), "{name}");
        f.vector(
            &format!("inclusion/refuse-{name}"),
            section,
            input(&i),
            valid(false),
        );
    }
}

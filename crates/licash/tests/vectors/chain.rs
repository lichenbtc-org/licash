//! `11-statement-chain.json`: chapter 11, the checkpoint and the header rules,
//! `docs/spec/11-statement.md`.
//!
//! Real mainnet blocks 1 to 3 (their hashes are Bitcoin's) are hard-coded. No
//! other header can be taken from a real chain at the difficulty a rule needs,
//! so the rest were mined once at the lowest difficulty their profile allows
//! (`M*`: mainnet bits `0x1d00ffff`, `S*`: signet bits as named) and are hard-coded
//! too. Regtest headers are mined by the test.

use crate::harness::File;
use hex::encode as h;
use licash::{
    chain::{sha256d, Chain, Checkpoint},
    crypto::tagged_hash,
    spend::ChainProfile,
};
use serde_json::{json, Value};

type Header = [u8; 80];

const BLOCK_1: &str = "010000006fe28c0ab6f1b372c1a6a246ae63f74f931e8365e15a089c68d6190000000000982051fd1e4ba744bbbe680e1fee14677ba1a3c3540bf7b1cdb606e857233e0e61bc6649ffff001d01e36299";
const BLOCK_2: &str = "010000004860eb18bf1b1620e37e9490fc8a427514416fd75159ab86688e9a8300000000d5fdcc541e25de1c7a5addedf24858b8bb665c9f36ef744ee42c316022c90f9bb0bc6649ffff001d08d2bd61";
const BLOCK_3: &str = "01000000bddd99ccfda39da1b108ce1a5d70038d0a967bacb68b6b63065f626a0000000044f672226090d85db9a9f2fbfe5f0f9609b387af7be5b7fbb7a1767c831c9e995dbe6649ffff001d05e0ed6d";

const M1: &str = "0100000000000000000000000000000000000000000000000000000000000000000000001111111111111111111111111111111111111111111111111111111111111111006d7c4dffff001dc1f1221d";
const M2: &str = "0200000000000000000000000000000000000000000000000000000000000000000000002222222222222222222222222222222222222222222222222222222222222222004e7253ffff001dbeedff2e";
const M3: &str = "0300000000000000000000000000000000000000000000000000000000000000000000003333333333333333333333333333333333333333333333333333333333333333803e6d56ffff001d5cdc3cca";
const M4: &str = "0400000000000000000000000000000000000000000000000000000000000000000000004444444444444444444444444444444444444444444444444444444444444444002f6859ffff001d4f483386";
const MB: &str = "0100000044ec58225b5be4da19543797ea92f6ef7db2a5f65bb0aa9620bf53d4000000005858585858585858585858585858585858585858585858585858585858585858586f7c4dffff001d00ee64f4";

const SA: &str = "040000000000000000000000000000000000000000000000000000000000000000000000666666666666666666666666666666666666666666666666666666666666666600f15365ae77031eb9985c00";
const SB1: &str = "04000000f09a97cc2948bde59cd4d0c5327d3ea1c7b8b7956115d0ed2a54829f46010000777777777777777777777777777777777777777777777777777777777777777758f35365ae77031e47833a01";
const SB2: &str = "04000000f09a97cc2948bde59cd4d0c5327d3ea1c7b8b7956115d0ed2a54829f46010000787878787878787878787878787878787878787878787878787878787878787858f35365d7bb011ee4519f00";
const SB3: &str = "04000000f09a97cc2948bde59cd4d0c5327d3ea1c7b8b7956115d0ed2a54829f46010000797979797979797979797979797979797979797979797979797979797979797958f35365ebdd001ef7047f00";
const SD: &str = "04000000b2855db72d7e5613a4063e60bee807a8ed19b9c0fbed3312442ca4ee9c0000007a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7ab0f55365ac77031e49870600";

const MAINNET: ChainProfile = ChainProfile::Core30Mainnet;
const REGTEST: ChainProfile = ChainProfile::Core30DefaultRegtest;
const SIGNET: ChainProfile = ChainProfile::Core30Signet;
const MUTINYNET: ChainProfile = ChainProfile::Mutinynet;

fn hdr(hex: &str) -> Header {
    hex::decode(hex).unwrap().try_into().unwrap()
}

fn time(header: &Header) -> u32 {
    u32::from_le_bytes(header[68..72].try_into().unwrap())
}

fn with_bits(mut header: Header, bits: u32) -> Header {
    header[72..76].copy_from_slice(&bits.to_le_bytes());
    header
}

fn with_nonce(mut header: Header, nonce: u32) -> Header {
    header[76..80].copy_from_slice(&nonce.to_le_bytes());
    header
}

fn with_prev(mut header: Header, prev: [u8; 32]) -> Header {
    header[4..36].copy_from_slice(&prev);
    header
}

/// A regtest header on `prev`, mined by the first nonce whose hash is under the target.
fn mine(prev: &[u8; 32], version: i32, time: u32, tag: u8) -> Header {
    let mut header = [0u8; 80];
    header[..4].copy_from_slice(&version.to_le_bytes());
    header[4..36].copy_from_slice(prev);
    header[36..68].fill(tag);
    header[68..72].copy_from_slice(&time.to_le_bytes());
    header[72..76].copy_from_slice(&0x207f_ffffu32.to_le_bytes());
    for nonce in 0u32.. {
        header[76..80].copy_from_slice(&nonce.to_le_bytes());
        if sha256d(&header)[31] < 0x7f {
            return header;
        }
    }
    unreachable!()
}

fn name(profile: ChainProfile) -> &'static str {
    match profile {
        ChainProfile::Core30Mainnet => "mainnet",
        ChainProfile::Core30DefaultRegtest => "regtest",
        ChainProfile::Core30Signet => "signet",
        ChainProfile::Mutinynet => "mutinynet",
    }
}

/// The fields of a checkpoint's bytes.
#[derive(Clone)]
struct Ctx {
    profile: ChainProfile,
    height: u32,
    header: Header,
    times: Vec<u32>,
    period: Option<u32>,
}

impl Ctx {
    /// The window of times of a chain `600` seconds a block ending at the header.
    fn at(profile: ChainProfile, height: u32, header: Header, period: Option<u32>) -> Ctx {
        let n = (u64::from(height) + 1).min(11) as u32;
        let last = time(&header);
        Ctx {
            profile,
            height,
            header,
            times: (0..n).map(|i| last - 600 * (n - 1 - i)).collect(),
            period,
        }
    }

    fn raw(&self) -> Vec<u8> {
        let mut bytes = b"LICASH-CP\x02".to_vec();
        bytes.push(self.profile.tag());
        bytes.extend(self.height.to_be_bytes());
        bytes.extend(self.header);
        bytes.extend((self.times.len() as u32).to_be_bytes());
        for t in &self.times {
            bytes.extend(t.to_be_bytes());
        }
        match self.period {
            Some(t) => {
                bytes.push(1);
                bytes.extend(t.to_be_bytes());
            }
            None => bytes.push(0),
        }
        bytes
    }

    fn input(&self) -> Value {
        json!({
            "profile": name(self.profile),
            "height": self.height,
            "header": h(self.header),
            "times": self.times,
            "period": self.period,
        })
    }

    fn state(&self) -> Vec<u8> {
        let bytes = self.raw();
        assert_eq!(Checkpoint::from_bytes(&bytes).unwrap().to_bytes(), bytes);
        bytes
    }
}

fn accepted(f: &mut File, vector: &str, section: &str, c: &Ctx) {
    let cp = Checkpoint::new(c.profile, c.height, c.header, c.times.clone(), c.period).unwrap();
    let bytes = cp.to_bytes();
    assert_eq!(bytes, c.raw(), "{vector}");
    assert_eq!(Checkpoint::from_bytes(&bytes).unwrap().to_bytes(), bytes);
    f.vector(
        vector,
        section,
        c.input(),
        json!({"valid": true, "bytes": h(&bytes), "block_hash": h(cp.block_hash())}),
    );
}

fn refused(f: &mut File, vector: &str, section: &str, bytes: &[u8]) {
    assert!(Checkpoint::from_bytes(bytes).is_err(), "{vector}");
    f.vector(
        vector,
        section,
        json!({"bytes": h(bytes)}),
        json!({"valid": false}),
    );
}

fn commitment(f: &mut File, vector: &str, bytes: &[u8]) {
    let cp = Checkpoint::from_bytes(bytes).unwrap();
    let context = tagged_hash("licash/header-checkpoint/v2", &[&bytes[10..]]);
    assert_eq!(cp.commitment(), context, "{vector}");
    f.vector(
        vector,
        "Commitment",
        json!({"bytes": h(bytes)}),
        json!({"commitment": h(context)}),
    );
}

/// Pushes `header` to the checkpoint `state`; the state is unchanged on a refusal.
fn push(
    f: &mut File,
    vector: &str,
    section: &str,
    state: &[u8],
    header: &Header,
    ok: bool,
) -> Vec<u8> {
    let mut cp = Checkpoint::from_bytes(state).unwrap();
    let result = cp.push(*header);
    assert_eq!(result.is_ok(), ok, "{vector}: {result:?}");
    let input = json!({"checkpoint": h(state), "header": h(header)});
    if !ok {
        assert_eq!(cp.to_bytes(), state, "{vector}: unchanged");
        f.vector(vector, section, input, json!({"valid": false}));
        return state.to_vec();
    }
    let after = cp.to_bytes();
    assert_eq!(Checkpoint::from_bytes(&after).unwrap().to_bytes(), after);
    f.vector(
        vector,
        section,
        input,
        json!({
            "valid": true,
            "checkpoint": h(&after),
            "height": cp.height(),
            "hash": h(cp.block_hash()),
            "commitment": h(cp.commitment()),
        }),
    );
    after
}

#[test]
fn chain() {
    let mut f = File::new("11-statement-chain", "11-statement.md");
    let genesis = |p| Checkpoint::genesis(p).unwrap();
    let genesis_ctx = |p: ChainProfile| {
        let cp = genesis(p);
        Ctx {
            profile: p,
            height: 0,
            header: *cp.header(),
            times: vec![time(cp.header())],
            period: p.retarget_interval().map(|_| time(cp.header())),
        }
    };

    bytes(&mut f, &genesis_ctx);
    validity(&mut f, &genesis_ctx);
    commitments(&mut f, &genesis_ctx);
    rules(&mut f, &genesis_ctx);
    targets(&mut f);
    retargeting(&mut f);
    bounds(&mut f, &genesis_ctx);
    f.check();
}

fn bytes(f: &mut File, genesis_ctx: &dyn Fn(ChainProfile) -> Ctx) {
    let s = "Bytes";
    for p in ChainProfile::ALL {
        accepted(
            f,
            &format!("checkpoint/genesis-{}", name(p)),
            s,
            &genesis_ctx(p),
        );
    }
    let b3 = Ctx {
        profile: MAINNET,
        height: 3,
        header: hdr(BLOCK_3),
        times: [
            genesis_ctx(MAINNET).header,
            hdr(BLOCK_1),
            hdr(BLOCK_2),
            hdr(BLOCK_3),
        ]
        .iter()
        .map(time)
        .collect(),
        period: Some(time(&genesis_ctx(MAINNET).header)),
    };
    accepted(f, "checkpoint/mainnet-block-3", s, &b3);
    accepted(
        f,
        "checkpoint/mainnet-full-window",
        s,
        &Ctx::at(MAINNET, 388_381, hdr(M4), Some(1_499_000_000)),
    );
    accepted(
        f,
        "checkpoint/mainnet-period-start",
        s,
        &Ctx::at(MAINNET, 2_016, hdr(M1), Some(time(&hdr(M1)))),
    );
    accepted(
        f,
        "checkpoint/signet-2015",
        s,
        &Ctx::at(SIGNET, 2_015, hdr(SA), Some(1_699_000_000)),
    );
    let reg_genesis = *Checkpoint::genesis(REGTEST).unwrap().header();
    let reg = mine(&sha256d(&reg_genesis), 4, time(&reg_genesis) + 600, 1);
    accepted(
        f,
        "checkpoint/regtest-height-1",
        s,
        &Ctx::at(REGTEST, 1, reg, None),
    );

    let good = genesis_ctx(MAINNET);
    let raw = good.raw();
    refused(f, "checkpoint/refuse/short", s, &raw[..raw.len() - 1]);
    let mut long = raw.clone();
    long.push(0);
    refused(f, "checkpoint/refuse/trailing-byte", s, &long);
    let mut tag = raw.clone();
    tag[9] = 1;
    refused(f, "checkpoint/refuse/tag", s, &tag);
    for unknown in [2u8, 5] {
        let mut bad = raw.clone();
        bad[10] = unknown;
        refused(f, &format!("checkpoint/refuse/profile-{unknown}"), s, &bad);
    }
    let mut none = good.clone();
    none.times = vec![];
    refused(f, "checkpoint/refuse/count-0", s, &none.raw());
    let mut many = good.clone();
    many.times = vec![time(&good.header); 12];
    refused(f, "checkpoint/refuse/count-12", s, &many.raw());
    let mut flag = raw.clone();
    let at = flag.len() - 5;
    flag[at] = 2;
    refused(f, "checkpoint/refuse/period-flag-2", s, &flag);
    let mut cut = raw.clone();
    cut.truncate(raw.len() - 2);
    refused(f, "checkpoint/refuse/period-truncated", s, &cut);
    let mut zero = raw.clone();
    zero[raw.len() - 5] = 0;
    refused(f, "checkpoint/refuse/period-flag-0-with-a-time", s, &zero);
}

fn validity(f: &mut File, genesis_ctx: &dyn Fn(ChainProfile) -> Ctx) {
    let s = "Validity";
    let m4 = Ctx::at(MAINNET, 1_000_000, hdr(M4), Some(1_499_000_000));

    let mut count = m4.clone();
    count.height = 5;
    refused(
        f,
        "checkpoint/refuse/count-not-min-height-11",
        s,
        &count.raw(),
    );
    let mut short = Ctx::at(MAINNET, 20, hdr(M4), Some(1_499_000_000));
    short.times.remove(0);
    refused(
        f,
        "checkpoint/refuse/count-10-at-height-20",
        s,
        &short.raw(),
    );

    let mut last = m4.clone();
    *last.times.last_mut().unwrap() += 1;
    refused(
        f,
        "checkpoint/refuse/last-time-not-header-time",
        s,
        &last.raw(),
    );

    refused(
        f,
        "checkpoint/refuse/pow-not-met",
        s,
        &Ctx {
            header: with_nonce(hdr(M4), 7),
            ..m4.clone()
        }
        .raw(),
    );

    let mut other = genesis_ctx(MAINNET);
    other.header = hdr(M4);
    other.times = vec![time(&other.header)];
    refused(
        f,
        "checkpoint/refuse/height-0-not-the-genesis-header",
        s,
        &other.raw(),
    );

    let mut no_period = m4.clone();
    no_period.period = None;
    refused(
        f,
        "checkpoint/refuse/retargeting-profile-without-period",
        s,
        &no_period.raw(),
    );

    let at_multiple = Ctx::at(MAINNET, 2_016, hdr(M1), Some(time(&hdr(M1)) + 1));
    refused(
        f,
        "checkpoint/refuse/period-not-header-time-at-multiple",
        s,
        &at_multiple.raw(),
    );
    let later = Ctx::at(MUTINYNET, 40_320, hdr(SA), Some(time(&hdr(SA)) - 1));
    refused(
        f,
        "checkpoint/refuse/period-not-header-time-at-mutinynet-multiple",
        s,
        &later.raw(),
    );
    accepted(
        f,
        "checkpoint/mutinynet-multiple-of-its-interval",
        s,
        &Ctx::at(MUTINYNET, 40_320, hdr(SA), Some(time(&hdr(SA)))),
    );
    accepted(
        f,
        "checkpoint/mutinynet-period-away-from-multiple",
        s,
        &Ctx::at(MUTINYNET, 2_016, hdr(SA), Some(time(&hdr(SA)) - 1)),
    );

    let reg_genesis = genesis_ctx(REGTEST).header;
    let reg = mine(&sha256d(&reg_genesis), 4, time(&reg_genesis) + 600, 1);
    let with_period = Ctx::at(REGTEST, 1, reg, Some(time(&reg)));
    refused(
        f,
        "checkpoint/refuse/regtest-with-period",
        s,
        &with_period.raw(),
    );
    refused(
        f,
        "checkpoint/refuse/regtest-bits-not-207fffff",
        s,
        &Ctx::at(REGTEST, 20, hdr(SA), None).raw(),
    );
}

fn commitments(f: &mut File, genesis_ctx: &dyn Fn(ChainProfile) -> Ctx) {
    for p in ChainProfile::ALL {
        commitment(
            f,
            &format!("commitment/genesis-{}", name(p)),
            &genesis_ctx(p).state(),
        );
    }
    commitment(
        f,
        "commitment/mainnet-full-window",
        &Ctx::at(MAINNET, 388_381, hdr(M4), Some(1_499_000_000)).state(),
    );
    commitment(
        f,
        "commitment/signet-2015",
        &Ctx::at(SIGNET, 2_015, hdr(SA), Some(1_699_000_000)).state(),
    );
}

fn rules(f: &mut File, genesis_ctx: &dyn Fn(ChainProfile) -> Ctx) {
    let s = "Header rules";
    let genesis = genesis_ctx(MAINNET).state();
    let b1 = push(f, "push/mainnet-block-1", s, &genesis, &hdr(BLOCK_1), true);
    let b2 = push(f, "push/mainnet-block-2", s, &b1, &hdr(BLOCK_2), true);
    push(f, "push/mainnet-block-3", s, &b2, &hdr(BLOCK_3), true);
    push(
        f,
        "push/refuse/mainnet-block-2-after-genesis",
        s,
        &genesis,
        &hdr(BLOCK_2),
        false,
    );
    push(
        f,
        "push/refuse/ancestry",
        s,
        &genesis,
        &with_prev(hdr(BLOCK_1), [9; 32]),
        false,
    );
    push(
        f,
        "push/refuse/bits-not-expected",
        s,
        &genesis,
        &with_bits(hdr(BLOCK_1), 0x1d00_fffe),
        false,
    );
    push(
        f,
        "push/refuse/proof-of-work",
        s,
        &genesis,
        &with_nonce(hdr(BLOCK_1), 1),
        false,
    );

    let reg_genesis_cp = Checkpoint::genesis(REGTEST).unwrap();
    let reg_genesis = reg_genesis_cp.to_bytes();
    let g = *reg_genesis_cp.header();
    let (gh, gt) = (sha256d(&g), time(&g));
    push(
        f,
        "push/refuse/median-of-one-equal",
        s,
        &reg_genesis,
        &mine(&gh, 4, gt, 2),
        false,
    );
    push(
        f,
        "push/refuse/median-of-one-before",
        s,
        &reg_genesis,
        &mine(&gh, 4, gt - 1, 2),
        false,
    );
    push(
        f,
        "push/regtest-median-of-one-after",
        s,
        &reg_genesis,
        &mine(&gh, 4, gt + 1, 2),
        true,
    );
    push(
        f,
        "push/refuse/version-3-at-regtest-height-1",
        s,
        &reg_genesis,
        &mine(&gh, 3, gt + 1, 3),
        false,
    );
    push(
        f,
        "push/refuse/version-0-at-regtest-height-1",
        s,
        &reg_genesis,
        &mine(&gh, 0, gt + 1, 3),
        false,
    );
    push(
        f,
        "push/regtest-version-5",
        s,
        &reg_genesis,
        &mine(&gh, 5, gt + 1, 4),
        true,
    );
    push(
        f,
        "push/regtest-time-far-ahead",
        s,
        &reg_genesis,
        &mine(&gh, 4, u32::MAX, 5),
        true,
    );
    push(
        f,
        "push/refuse/regtest-bits-signet-limit",
        s,
        &reg_genesis,
        &with_bits(mine(&gh, 4, gt + 1, 6), 0x1e03_77ae),
        false,
    );

    let base = 1_500_000_000u32;
    let unsorted = [500, 300, 900, 100, 700, 200, 800, 400, 600, 1000, 650];
    let tip = mine(&[1; 32], 4, base + 650, 7);
    let state = Ctx {
        profile: REGTEST,
        height: 20,
        header: tip,
        times: unsorted.iter().map(|d| base + d).collect(),
        period: None,
    };
    let state_bytes = state.state();
    let tip_hash = sha256d(&tip);
    for (label, t, ok) in [
        ("at-median", base + 600, false),
        ("below-median", base + 500, false),
        ("above-median", base + 601, true),
        ("above-the-latest-time", base + 700, true),
    ] {
        let name = if ok {
            format!("push/regtest-median-of-11-{label}")
        } else {
            format!("push/refuse/median-of-11-{label}")
        };
        push(f, &name, s, &state_bytes, &mine(&tip_hash, 4, t, 8), ok);
    }

    floors(f);
}

fn floors(f: &mut File) {
    let s = "Header rules";
    let table: [(&str, u32, &str, bool); 14] = [
        ("m1", 100, M1, true),
        ("m1", 227_930, M1, true),
        ("m1", 227_931, M1, false),
        ("m2", 227_931, M2, true),
        ("m2", 363_724, M2, true),
        ("m2", 363_725, M2, false),
        ("m3", 363_725, M3, true),
        ("m3", 388_380, M3, true),
        ("m3", 388_381, M3, false),
        ("m4", 388_381, M4, true),
        ("m4", 227_931, M4, true),
        ("m1", 227_929, M1, true),
        ("m2", 227_930, M2, true),
        ("m3", 363_724, M3, true),
    ];
    for (_, height, header, ok) in table {
        let c = Ctx::at(MAINNET, height, hdr(header), Some(1_299_000_000));
        let version = i32::from_le_bytes(hdr(header)[..4].try_into().unwrap());
        let vector = format!(
            "version-floor/{}-v{version}-at-{height}",
            if ok { "accepted" } else { "refused" }
        );
        match ok {
            true => accepted(f, &vector, s, &c),
            false => refused(f, &vector, s, &c.raw()),
        }
    }
}

fn targets(f: &mut File) {
    let s = "Targets";
    let m4 = Ctx::at(MAINNET, 1_000_000, hdr(M4), Some(1_499_000_000));
    let mut refuse = |label: &str, profile: ChainProfile, bits: u32, period: Option<u32>| {
        let c = Ctx {
            profile,
            header: with_bits(hdr(M4), bits),
            period,
            ..m4.clone()
        };
        refused(f, &format!("bits/refuse/{label}"), s, &c.raw());
    };
    refuse("sign-bit", MAINNET, 0x1d80_ffff, m4.period);
    refuse("zero-mantissa", MAINNET, 0x1d00_0000, m4.period);
    refuse(
        "small-size-shifts-mantissa-to-zero",
        MAINNET,
        0x0100_3456,
        m4.period,
    );
    refuse("size-35", MAINNET, 0x2300_0001, m4.period);
    refuse("size-34-word-above-0xff", MAINNET, 0x2200_0100, m4.period);
    refuse("size-33-word-above-0xffff", MAINNET, 0x2101_0000, m4.period);
    refuse("above-mainnet-limit", MAINNET, 0x1d01_ffff, m4.period);
    refuse("above-signet-limit", SIGNET, 0x1e03_77af, m4.period);
    refuse("regtest-limit-on-mainnet", MAINNET, 0x207f_ffff, m4.period);
    refuse("above-regtest-limit", REGTEST, 0x2080_0001, None);
    refuse("hash-over-the-target", MAINNET, 0x1b04_04cb, m4.period);

    let reg_genesis = *Checkpoint::genesis(REGTEST).unwrap().header();
    let reg = mine(&sha256d(&reg_genesis), 4, time(&reg_genesis) + 600, 1);
    accepted(f, "bits/regtest-limit", s, &Ctx::at(REGTEST, 1, reg, None));
    accepted(
        f,
        "bits/mainnet-limit",
        s,
        &Ctx::at(MAINNET, 1_000_000, hdr(M4), Some(1_499_000_000)),
    );
    accepted(
        f,
        "bits/signet-limit",
        s,
        &Ctx::at(SIGNET, 1_000_000, hdr(SA), Some(1_699_000_000)),
    );
}

fn retargeting(f: &mut File) {
    let s = "Retargeting";
    let a = hdr(SA);
    let ta = time(&a);
    let signet = |height: u32, header: Header, period: u32| {
        Ctx::at(SIGNET, height, header, Some(period)).state()
    };

    for (label, period, next, ok) in [
        ("elapsed-4838401-gives-the-limit", ta - 4_838_401, SB1, true),
        (
            "elapsed-two-weeks-gives-the-limit",
            ta - 1_209_600,
            SB1,
            true,
        ),
        (
            "elapsed-two-weeks-less-one-is-harder",
            ta - 1_209_599,
            SB1,
            false,
        ),
        (
            "elapsed-one-week-halves-the-target",
            ta - 604_800,
            SB2,
            true,
        ),
        ("elapsed-one-week-not-the-limit", ta - 604_800, SB1, false),
        ("elapsed-0-clamps-to-a-quarter", ta, SB3, true),
        (
            "elapsed-negative-clamps-to-a-quarter",
            ta + 1_000,
            SB3,
            true,
        ),
        ("elapsed-302400-is-a-quarter", ta - 302_400, SB3, true),
        ("elapsed-0-not-the-limit", ta, SB1, false),
        ("elapsed-negative-not-the-limit", ta + 1_000, SB2, false),
    ] {
        let name = if ok {
            format!("retarget/signet-{label}")
        } else {
            format!("retarget/refuse/signet-{label}")
        };
        push(f, &name, s, &signet(2_015, a, period), &hdr(next), ok);
    }

    let d_state = signet(4_031, hdr(SB3), time(&hdr(SB3)) - 100_000_000);
    push(
        f,
        "retarget/signet-elapsed-huge-clamps-to-four-times",
        s,
        &d_state,
        &hdr(SD),
        true,
    );
    push(
        f,
        "retarget/refuse/signet-elapsed-huge-not-the-limit",
        s,
        &d_state,
        &with_bits(hdr(SD), 0x1e03_77ae),
        false,
    );

    push(
        f,
        "retarget/signet-not-at-a-multiple",
        s,
        &signet(100, a, ta),
        &hdr(SB1),
        true,
    );
    push(
        f,
        "retarget/refuse/signet-not-at-a-multiple-bits-change",
        s,
        &signet(100, a, ta - 604_800),
        &hdr(SB2),
        false,
    );

    let mutiny = |height: u32, period: u32| Ctx::at(MUTINYNET, height, a, Some(period)).state();
    push(
        f,
        "retarget/mutinynet-2016-is-not-a-multiple",
        s,
        &mutiny(2_015, ta),
        &hdr(SB1),
        true,
    );
    push(
        f,
        "retarget/refuse/mutinynet-2016-keeps-the-bits",
        s,
        &mutiny(2_015, ta - 604_800),
        &hdr(SB2),
        false,
    );
    push(
        f,
        "retarget/mutinynet-40320-two-weeks-of-30-second-blocks",
        s,
        &mutiny(40_319, ta - 604_800),
        &hdr(SB2),
        true,
    );
    push(
        f,
        "retarget/refuse/mutinynet-40320-limit-after-a-week",
        s,
        &mutiny(40_319, ta - 604_800),
        &hdr(SB1),
        false,
    );

    let m1 = hdr(M1);
    let t1 = time(&m1);
    let mainnet = |height: u32, period: u32| Ctx::at(MAINNET, height, m1, Some(period)).state();
    push(
        f,
        "retarget/mainnet-elapsed-over-clamp-gives-the-limit",
        s,
        &mainnet(2_015, t1 - 5_000_000),
        &hdr(MB),
        true,
    );
    push(
        f,
        "retarget/mainnet-elapsed-two-weeks-gives-the-limit",
        s,
        &mainnet(2_015, t1 - 1_209_600),
        &hdr(MB),
        true,
    );
    push(
        f,
        "retarget/refuse/mainnet-elapsed-two-weeks-less-one",
        s,
        &mainnet(2_015, t1 - 1_209_599),
        &hdr(MB),
        false,
    );
    push(
        f,
        "retarget/refuse/mainnet-elapsed-0",
        s,
        &mainnet(2_015, t1),
        &hdr(MB),
        false,
    );
    push(
        f,
        "retarget/mainnet-not-at-a-multiple",
        s,
        &mainnet(2_014, t1),
        &hdr(MB),
        true,
    );
}

fn bounds(f: &mut File, genesis_ctx: &dyn Fn(ChainProfile) -> Ctx) {
    let s = "Bounds";
    let cp = Checkpoint::genesis(REGTEST).unwrap();
    let g = genesis_ctx(REGTEST).state();
    let mut prev = sha256d(cp.header());
    let mut t = time(cp.header());
    let mut headers = Vec::new();
    for tag in 1..=3u8 {
        t += 600;
        let header = mine(&prev, 4, t, tag);
        prev = sha256d(&header);
        headers.push(header);
    }
    let commitment = cp.commitment();
    let mut run = |label: &str, expected: [u8; 32], max: usize, count: usize, ok: bool| {
        let result = Chain::verify(cp.clone(), &expected, headers[..count].to_vec(), max);
        assert_eq!(result.is_ok(), ok, "{label}");
        let input = json!({
            "checkpoint": h(&g),
            "expected": h(expected),
            "headers": headers[..count].iter().map(h).collect::<Vec<_>>(),
            "max_headers": max,
        });
        let output = match result {
            Ok(chain) => json!({
                "valid": true,
                "tip_height": chain.tip_height(),
                "tip_hash": h(chain.block_hash(chain.tip_height()).unwrap()),
            }),
            Err(_) => json!({"valid": false}),
        };
        f.vector(label, s, input, output);
    };
    run("chain/within-the-budget", commitment, 3, 3, true);
    run(
        "chain/budget-of-the-count-minus-one",
        commitment,
        2,
        3,
        false,
    );
    run("chain/no-headers", commitment, 0, 0, true);
    run("chain/other-commitment", [7; 32], 3, 3, false);
}

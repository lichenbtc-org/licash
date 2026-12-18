//! `16-codes-words.json`: the words of chapter 16, `docs/spec/16-codes.md`.
//! `restore.rs` is a module of a binary crate that does not compile alone,
//! so its two functions are written here exactly as it writes them.

use crate::harness::File;
use anyhow::Context;
use bip39::{Language, Mnemonic};
use hex::encode as h;
use serde_json::json;

const SECTION: &str = "The words";

fn words_of(seed: &[u8; 32]) -> anyhow::Result<String> {
    Ok(Mnemonic::from_entropy_in(Language::English, seed)?.to_string())
}

fn seed_of(words: &str) -> anyhow::Result<[u8; 32]> {
    let normalized = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let parsed = Mnemonic::parse_in_normalized(Language::English, &normalized)
        .context("not recovery words")?;
    parsed
        .to_entropy()
        .try_into()
        .map_err(|_| anyhow::anyhow!("a Licash phrase has 24 words"))
}

fn seed_a() -> [u8; 32] {
    std::array::from_fn(|i| i as u8)
}

fn read(f: &mut File, name: &str, text: &str, ok: bool) {
    let result = seed_of(text);
    assert_eq!(result.is_ok(), ok, "{name}: {text:?}");
    let output = match result {
        Ok(seed) => json!({ "seed": h(seed), "valid": true }),
        Err(_) => json!({ "valid": false }),
    };
    f.vector(
        &format!("words/read/{name}"),
        SECTION,
        json!({ "text": text }),
        output,
    );
}

#[test]
fn words() {
    let mut f = File::new("16-codes-words", "16-codes.md");
    let seeds = [
        ("ones", [1u8; 32]),
        ("twos", [2; 32]),
        ("sequence", seed_a()),
        ("zeros", [0; 32]),
        ("ff", [0xff; 32]),
    ];
    for (name, seed) in seeds {
        let words = words_of(&seed).unwrap();
        assert_eq!(words.split(' ').count(), 24);
        assert_eq!(seed_of(&words).unwrap(), seed);
        f.vector(
            &format!("words/write/{name}"),
            SECTION,
            json!({ "seed": h(seed) }),
            json!({ "words": words }),
        );
    }

    let ones = words_of(&[1; 32]).unwrap();
    let list: Vec<&str> = ones.split(' ').collect();
    let join = |words: &[&str]| words.join(" ");
    let mut last_changed = list[..23].to_vec();
    last_changed.push(if list[23] == "abandon" {
        "ability"
    } else {
        "abandon"
    });
    let twelve = Mnemonic::from_entropy_in(Language::English, &[7; 16])
        .unwrap()
        .to_string();
    let eighteen = Mnemonic::from_entropy_in(Language::English, &[7; 24])
        .unwrap()
        .to_string();
    let cases: Vec<(&str, String, bool)> = vec![
        ("single-spaces", ones.clone(), true),
        (
            "leading-and-trailing-whitespace",
            format!("  {ones}\n"),
            true,
        ),
        ("double-spaces", ones.replace(' ', "  "), true),
        ("tabs-and-newlines", ones.replace(' ', "\t\n"), true),
        ("one-word-a-line", ones.replace(' ', "\n"), true),
        ("upper-case", ones.to_uppercase(), false),
        ("refuse-wrong-checksum", join(&last_changed), false),
        (
            "refuse-word-not-in-the-list",
            join(&[&list[..23], &["licash"][..]].concat()),
            false,
        ),
        ("refuse-23-words", join(&list[..23]), false),
        ("refuse-25-words", format!("{ones} {}", list[0]), false),
        ("refuse-12-words-with-a-right-checksum", twelve, false),
        ("refuse-18-words-with-a-right-checksum", eighteen, false),
        ("refuse-empty", String::new(), false),
        ("refuse-whitespace-only", " \n\t ".to_string(), false),
        ("refuse-words-joined-without-spaces", list.concat(), false),
    ];
    for (name, text, ok) in cases {
        read(&mut f, name, &text, ok);
    }
    f.check();
}

//! `16-codes-words.json`: the words of chapter 16, `docs/spec/16-codes.md`.
//! Checked against the real `Phrase`.

use bip39::{Language, Mnemonic};
use hex::encode as h;
use licash::crypto::tagged_hash;
use licash_wallet::Phrase;
use serde_json::json;

use crate::harness::File;

const SECTION: &str = "The words";

fn read(f: &mut File, name: &str, text: &str, ok: bool) {
    let result = Phrase::parse(text);
    assert_eq!(result.is_ok(), ok, "{name}: {text:?}");
    let output = match result {
        Ok(phrase) => json!({ "seed": h(*phrase.seed()), "valid": true }),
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
    let entropies = [
        ("ones", [1u8; 16]),
        ("sequence", std::array::from_fn(|i| i as u8)),
        ("zeros", [0; 16]),
        ("ff", [0xff; 16]),
    ];
    for (name, entropy) in entropies {
        let phrase = Phrase::of_entropy(entropy);
        let words = phrase.words();
        assert_eq!(words.split(' ').count(), 12);
        let seed = tagged_hash("licash/words/seed", &[&entropy]);
        assert_eq!(*Phrase::parse(&words).unwrap().seed(), seed);
        f.vector(
            &format!("words/write/{name}"),
            SECTION,
            json!({ "entropy": h(entropy) }),
            json!({ "seed": h(seed), "words": *words }),
        );
    }

    let twelve = Phrase::of_entropy([7; 16]).words().to_string();
    let list: Vec<&str> = twelve.split(' ').collect();
    let join = |words: &[&str]| words.join(" ");
    let longer = |bytes: usize| {
        Mnemonic::from_entropy_in(Language::English, &vec![7; bytes])
            .unwrap()
            .to_string()
    };
    let cases: Vec<(&str, String, bool)> = vec![
        ("single-spaces", twelve.clone(), true),
        (
            "leading-and-trailing-whitespace",
            format!("  {twelve}\n"),
            true,
        ),
        ("double-spaces", twelve.replace(' ', "  "), true),
        ("tabs-and-newlines", twelve.replace(' ', "\t\n"), true),
        ("one-word-a-line", twelve.replace(' ', "\n"), true),
        ("upper-case", twelve.to_uppercase(), false),
        (
            "refuse-wrong-checksum",
            join(&[&list[..11], &["ability"][..]].concat()),
            false,
        ),
        (
            "refuse-word-not-in-the-list",
            join(&[&list[..11], &["licash"][..]].concat()),
            false,
        ),
        ("refuse-11-words", join(&list[..11]), false),
        ("refuse-13-words", format!("{twelve} {}", list[0]), false),
        ("refuse-18-words-with-a-right-checksum", longer(24), false),
        ("refuse-24-words-with-a-right-checksum", longer(32), false),
        ("refuse-empty", String::new(), false),
        ("refuse-whitespace-only", " \n\t ".to_string(), false),
        ("refuse-words-joined-without-spaces", list.concat(), false),
    ];
    for (name, text, ok) in cases {
        read(&mut f, name, &text, ok);
    }
    f.check();
}

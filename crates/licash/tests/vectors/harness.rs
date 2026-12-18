//! The files of `docs/spec/vectors/`: built by a test from the library's own
//! functions, compared with the committed file, rewritten on request.
//! Depends on `std`, `serde_json` and `hex` alone, so other crates can include
//! it by path.

use serde_json::{json, Value};
use std::{fs, path::PathBuf};

pub struct File {
    name: String,
    chapter: String,
    path: PathBuf,
    headings: Vec<String>,
    committed: Option<Value>,
    vectors: Vec<Value>,
}

impl File {
    /// The file `docs/spec/vectors/{stem}.json` of the chapter `chapter`.
    pub fn new(stem: &str, chapter: &str) -> File {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .map(|up| up.join("docs/spec/vectors"))
            .find(|dir| dir.is_dir())
            .expect("docs/spec/vectors above CARGO_MANIFEST_DIR");
        let text = fs::read_to_string(dir.parent().unwrap().join(chapter)).expect("the chapter");
        let headings = text
            .lines()
            .filter_map(|l| l.strip_prefix("### ").or_else(|| l.strip_prefix("## ")))
            .map(str::to_string)
            .collect();
        let path = dir.join(format!("{stem}.json"));
        let committed = fs::read_to_string(&path).ok();
        File {
            name: format!("{stem}.json"),
            chapter: chapter.to_string(),
            committed: committed.map(|t| serde_json::from_str(&t).expect("the file is JSON")),
            path,
            headings,
            vectors: Vec::new(),
        }
    }

    /// The bytes the committed file holds at `input.{field}` of the vector.
    pub fn kept(&self, vector: &str, field: &str) -> Option<Vec<u8>> {
        let vectors = self.committed.as_ref()?["vectors"].as_array()?;
        let found = vectors.iter().find(|v| v["name"] == vector)?;
        hex::decode(found["input"][field].as_str()?).ok()
    }

    pub fn vector(&mut self, name: &str, section: &str, input: Value, output: Value) {
        let word = |w: &str| {
            !w.is_empty()
                && w.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        };
        assert!(
            name.split('/').all(|g| g.split('-').all(word)),
            "name {name}"
        );
        assert!(
            self.headings.iter().any(|h| h == section),
            "{name}: no heading {section:?}"
        );
        assert!(
            self.vectors.iter().all(|v| v["name"] != name),
            "duplicate vector {name}"
        );
        self.vectors
            .push(json!({"name": name, "section": section, "input": input, "output": output}));
    }

    /// Writes the file under `LICASH_VECTORS=write`, else fails on a difference.
    pub fn check(self) {
        if std::env::var("LICASH_VECTORS").as_deref() == Ok("write") {
            return fs::write(&self.path, self.render()).expect("write the file");
        }
        let target = match (env!("CARGO_CRATE_NAME"), option_env!("CARGO_BIN_NAME")) {
            (name, _) if name.starts_with("vectors") => format!("--test {name}"),
            (_, Some(bin)) => format!("--bin {bin} vectors"),
            _ => "--lib vectors".to_string(),
        };
        let rewrite = format!(
            "LICASH_VECTORS=write cargo test --locked --manifest-path {}/Cargo.toml {target}",
            env!("CARGO_MANIFEST_DIR")
        );
        let Some(committed) = &self.committed else {
            panic!("{} is missing: write it with `{rewrite}`", self.name);
        };
        let held = committed["vectors"].as_array().expect("vectors");
        for v in &self.vectors {
            match held.iter().find(|w| w["name"] == v["name"]) {
                None => panic!("vector {} is not in {}: `{rewrite}`", v["name"], self.name),
                Some(w) if w != v => panic!(
                    "vector {} differs from {}: `{rewrite}`\nfile: {w}\ncomputed: {v}",
                    v["name"], self.name
                ),
                Some(_) => {}
            }
        }
        if let Some(w) = held
            .iter()
            .find(|w| self.vectors.iter().all(|v| v["name"] != w["name"]))
        {
            panic!(
                "{} holds vector {} that is no longer made: `{rewrite}`",
                self.name, w["name"]
            );
        }
        let fresh = json!({"chapter": self.chapter, "vectors": self.vectors});
        assert_eq!(
            committed, &fresh,
            "{}: chapter or order differs: `{rewrite}`",
            self.name
        );
    }

    fn render(&self) -> String {
        let vectors: Vec<String> = self.vectors.iter().map(|v| {
            let (mut input, mut output) = (String::new(), String::new());
            pretty(&v["input"], 3, &mut input);
            pretty(&v["output"], 3, &mut output);
            format!("    {{\n      \"name\": {},\n      \"section\": {},\n      \"input\": {input},\n      \"output\": {output}\n    }}", v["name"], v["section"])
        }).collect();
        format!(
            "{{\n  \"chapter\": {},\n  \"vectors\": [\n{}\n  ]\n}}\n",
            json!(self.chapter),
            vectors.join(",\n")
        )
    }
}

/// Two-space indentation, keys sorted, whatever order the map keeps.
fn pretty(v: &Value, depth: usize, out: &mut String) {
    let (pad, close) = ("  ".repeat(depth + 1), "  ".repeat(depth));
    let mut items: Vec<(Option<&String>, &Value)> = match v {
        Value::Object(m) => m.iter().map(|(k, v)| (Some(k), v)).collect(),
        Value::Array(a) => a.iter().map(|v| (None, v)).collect(),
        _ => return out.push_str(&v.to_string()),
    };
    if items.is_empty() {
        return out.push_str(&v.to_string());
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
    out.push_str(if v.is_object() { "{\n" } else { "[\n" });
    for (i, (key, item)) in items.iter().enumerate() {
        out.push_str(&pad);
        if let Some(key) = key {
            out.push_str(&format!("{}: ", json!(key)));
        }
        pretty(item, depth + 1, out);
        out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
    }
    out.push_str(&close);
    out.push(if v.is_object() { '}' } else { ']' });
}

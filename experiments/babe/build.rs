use std::{env, fs, path::PathBuf, process::Command};

const REV: &str = "9689ec5bb10187a167119ce7f08bae1dad50e978";

fn main() {
    println!("cargo:rerun-if-env-changed=LICHEN");
    let repo = env::var("LICHEN").expect("set LICHEN to a clone containing the pinned revision");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut modules = String::new();
    let mut names = vec![
        "circuit", "field", "gadget", "garble", "setup", "vsss", "we",
    ];
    let mut patches = vec![];
    if env::var_os("CARGO_FEATURE_BLS").is_some() {
        patches.push("bls.patch");
    }
    if env::var_os("CARGO_FEATURE_REVEAL").is_some() {
        names.push("reveal");
        patches.push("reveal.patch");
    }
    if env::var_os("CARGO_FEATURE_STRICT").is_some() {
        patches.push("stream.patch");
    } else if env::var_os("CARGO_FEATURE_BLS").is_some() {
        patches.push("cofactor.patch");
    }
    for name in names {
        let file = Command::new("git")
            .args([
                "-C",
                &repo,
                "show",
                &format!("{REV}:crates/babe/src/{name}.rs"),
            ])
            .output()
            .unwrap();
        assert!(file.status.success(), "cannot read {name} at {REV}");
        fs::write(out.join(format!("{name}.rs")), file.stdout).unwrap();
        modules.push_str(&format!("pub mod {name};\n"));
    }
    for patch in patches {
        println!("cargo:rerun-if-changed={patch}");
        assert!(Command::new("patch")
            .args(["-p1", "-F0", "--batch"])
            .current_dir(&out)
            .stdin(fs::File::open(patch).unwrap())
            .status()
            .unwrap()
            .success());
    }
    fs::write(out.join("modules.rs"), modules).unwrap();
}

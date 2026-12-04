//! A job of the hub's prover on a machine it rented: `licash-prover-job`
//! (apps/hub/prover-worker/job.sh) over SSH, its files in as a tar, the
//! files it made out as one.
//!
//! The machine is not trusted: its host key is the one the hub made for it
//! and pinned, and what it sends back is taken by name alone (those the
//! job is to make), as regular files of bounded size, written into the
//! job's directory. A proof is then verified by whoever uses it, as one
//! made here would be.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Context, Result};

/// The most a job sends back, all its files together: a receipt of the
/// header chain is some MB.
const MOST_BACK: u64 = 64 << 20;

/// The most of a job's stderr appended to its log: a machine is not to
/// fill the hub's disk.
const MOST_LOG: u64 = 4 << 20;

/// How long past a job's `within` the hub waits for a machine that does
/// not stop it there, before taking it as lost.
pub(super) const LOST_AFTER: Duration = Duration::from_secs(120);

/// A machine reached over SSH.
#[derive(Clone, Debug)]
pub(super) struct Remote {
    /// The SSH client: `ssh`, unless a test's.
    pub ssh: String,
    pub host: String,
    pub port: u16,
    /// The hub's private key, which the machine was started trusting.
    pub key: PathBuf,
    /// The machine's host key, pinned: a known_hosts file of that line
    /// alone.
    pub known_hosts: PathBuf,
}

/// One job: `licash-sp1 <command> <args>` there, run on `inputs` (each
/// a name it is sent as, and the local file), back with those of `outputs`
/// it made, into `out`. Its stderr is appended to `log`.
pub(super) struct Job<'a> {
    pub command: &'a str,
    pub args: Vec<String>,
    pub inputs: Vec<(&'a str, PathBuf)>,
    pub outputs: &'a [&'a str],
    pub out: &'a Path,
    pub log: &'a Path,
    /// Stopped there after so long.
    pub within: Duration,
}

/// How a job ended.
#[derive(Debug, PartialEq)]
pub(super) enum Outcome {
    /// Its files are in `out`.
    Done,
    /// Stopped as asked.
    Stopped,
    /// The prover failed on it: the job's fault, as it would be here.
    Failed(String),
    /// The machine failed: not reached, its host key not the one pinned,
    /// out of time, busy with another job, or its answer unreadable. The
    /// job is to be run elsewhere, and the machine let go of.
    Lost(String),
}

impl Remote {
    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.ssh);
        cmd.arg("-F")
            .arg("/dev/null")
            .arg("-i")
            .arg(&self.key)
            .arg("-p")
            .arg(self.port.to_string())
            .arg("-o")
            .arg(format!("UserKnownHostsFile={}", self.known_hosts.display()));
        for option in [
            "StrictHostKeyChecking=yes",
            "IdentitiesOnly=yes",
            "BatchMode=yes",
            "ConnectTimeout=20",
            "ServerAliveInterval=15",
            "ServerAliveCountMax=8",
            "LogLevel=ERROR",
            // Nothing of the hub's but the key it was given: no agent, no
            // forwarding, no other known host, no key it learns.
            "IdentityAgent=none",
            "ClearAllForwardings=yes",
            "ForwardAgent=no",
            "UpdateHostKeys=no",
            "GlobalKnownHostsFile=/dev/null",
        ] {
            cmd.arg("-o").arg(option);
        }
        cmd.arg(format!("root@{}", self.host)).arg("--");
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        cmd
    }

    /// Run `job`, stopped when `stop` says so (polled each second).
    pub fn run(&self, job: &Job, stop: &dyn Fn() -> bool) -> Outcome {
        match self.try_run(job, stop) {
            Ok(outcome) => outcome,
            Err(e) => Outcome::Lost(format!("{e:#}")),
        }
    }

    fn try_run(&self, job: &Job, stop: &dyn Fn() -> bool) -> Result<Outcome> {
        let tar = pack(&job.inputs)?;
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(job.log)
            .with_context(|| format!("open {}", job.log.display()))?;
        let mut cmd = self.command();
        cmd.arg("licash-prover-job")
            .arg("--within")
            .arg(job.within.as_secs().max(1).to_string())
            .arg(job.command)
            .args(&job.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = spawn(&mut cmd).with_context(|| format!("run {}", self.ssh))?;
        let stderr = child.stderr.take().context("no stderr")?;
        let logger = std::thread::spawn(move || log_capped(stderr, log));
        let mut stdin = child.stdin.take().context("no stdin")?;
        let writer = std::thread::spawn(move || stdin.write_all(&tar));
        let stdout = child.stdout.take().context("no stdout")?;
        let reader = std::thread::spawn(move || {
            let mut back = Vec::new();
            // One byte past the most: too much is told from enough.
            let read = stdout.take(MOST_BACK + 1).read_to_end(&mut back);
            read.map(|_| back)
        });
        // Past `within` there, the machine stops it: a little more here,
        // for a machine that does not.
        let deadline = Instant::now() + job.within + LOST_AFTER;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if stop() {
                end(&mut child);
                let _ = reader.join();
                let _ = logger.join();
                return Ok(Outcome::Stopped);
            }
            if Instant::now() > deadline {
                end(&mut child);
                let _ = reader.join();
                let _ = logger.join();
                return Ok(Outcome::Lost(format!(
                    "no end within {}s",
                    job.within.as_secs()
                )));
            }
            std::thread::sleep(Duration::from_secs(1));
        };
        // A job that ended before reading all it was sent: its answer says.
        let _ = writer.join();
        let _ = logger.join();
        let back = reader
            .join()
            .map_err(|_| anyhow::anyhow!("its answer's reader panicked"))?
            .context("its answer")?;
        match status.code() {
            Some(0) => {}
            // ssh's own, and the job's when the machine is at fault: a
            // refused command (another image), busy, out of time, its
            // session lost.
            Some(code @ (255 | 2 | 75 | 124 | 129)) => {
                return Ok(Outcome::Lost(format!("{} exited {code}", job.command)))
            }
            Some(code) => return Ok(Outcome::Failed(format!("licash-sp1 exited {code}"))),
            None => return Ok(Outcome::Lost(format!("ssh ended by {status}"))),
        }
        ensure!(
            back.len() as u64 <= MOST_BACK,
            "it sent more than {MOST_BACK} bytes"
        );
        unpack(&back, job.outputs, job.out)?;
        Ok(Outcome::Done)
    }
}

/// `stderr` appended to `log`, at most [`MOST_LOG`] of it; the rest read
/// and dropped, so the job is not held up writing it.
fn log_capped(mut stderr: impl Read, mut log: std::fs::File) {
    let _ = std::io::copy(&mut (&mut stderr).take(MOST_LOG), &mut log);
    let mut rest = std::io::sink();
    if std::io::copy(&mut stderr, &mut rest).unwrap_or(0) > 0 {
        let _ = writeln!(log, "[more of its stderr dropped]");
    }
}

/// Spawn `cmd`, again while its file is busy being written (ETXTBSY: a
/// fork elsewhere in this process holding it open a moment, as a test's
/// script just written may be).
fn spawn(cmd: &mut Command) -> std::io::Result<Child> {
    let mut tries = 0;
    loop {
        match cmd.spawn() {
            Err(e) if e.raw_os_error() == Some(26) && tries < 10 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            spawned => return spawned,
        }
    }
}

/// End an SSH client and what it started here: its session ends there,
/// and with it the job (job.sh).
fn end(child: &mut Child) {
    #[cfg(unix)]
    {
        use rustix::process::{kill_process_group, Pid, Signal};
        let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// A tar of `inputs`, each under its name.
fn pack(inputs: &[(&str, PathBuf)]) -> Result<Vec<u8>> {
    let mut tar = tar::Builder::new(Vec::new());
    tar.mode(tar::HeaderMode::Deterministic);
    for (name, path) in inputs {
        ensure!(plain_name(name), "an input's name {name:?}");
        let mut file =
            std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
        tar.append_file(name, &mut file)
            .with_context(|| format!("pack {}", path.display()))?;
    }
    Ok(tar.into_inner()?)
}

/// A name of a file in the job's directory itself.
fn plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/') && !name.contains('\0')
}

/// The files of the tar `back` named in `outputs`, written into `out`,
/// each whole or not at all; anything else in it refused.
fn unpack(back: &[u8], outputs: &[&str], out: &Path) -> Result<()> {
    let mut archive = tar::Archive::new(back);
    let mut seen = Vec::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let name = path
            .to_str()
            .map(|p| p.strip_prefix("./").unwrap_or(p))
            .unwrap_or_default()
            .to_owned();
        if !entry.header().entry_type().is_file() {
            // Only `.`, the directory it was made in, is no file.
            if entry.header().entry_type().is_dir() && (name.is_empty() || name == ".") {
                continue;
            }
            bail!("it sent {path:?}, not a file");
        }
        if !outputs.contains(&name.as_str()) || seen.contains(&name) {
            bail!("it sent {path:?}, which the job does not make");
        }
        ensure!(
            entry.size() <= MOST_BACK,
            "it sent {name} of {} bytes",
            entry.size()
        );
        let part = out.join(format!("{name}.part"));
        let mut file = std::fs::File::create(&part)?;
        let copied = std::io::copy(&mut (&mut entry).take(MOST_BACK), &mut file)?;
        ensure!(copied == entry.size(), "{name} cut short");
        file.sync_all()?;
        std::fs::rename(&part, out.join(&name))?;
        seen.push(name);
    }
    Ok(())
}

/// Make an ed25519 key pair at `path` (and `path.pub`), anew.
pub(super) fn keygen(path: &Path, comment: &str) -> Result<()> {
    for p in [path.to_owned(), public_file(path)] {
        let _ = std::fs::remove_file(p);
    }
    let out = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", comment, "-f"])
        .arg(path)
        .output()
        .context("run ssh-keygen (openssh-client)")?;
    ensure!(
        out.status.success(),
        "ssh-keygen: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

/// A key pair made at `path` and removed again: its private key file's
/// bytes, and its public half (`<type> <key>`). For a machine's host key,
/// which it is started with and which is pinned.
pub(super) fn key_pair(path: &Path, comment: &str) -> Result<(Vec<u8>, String)> {
    keygen(path, comment)?;
    let pair = std::fs::read(path)
        .with_context(|| format!("read {}", path.display()))
        .and_then(|private| Ok((private, public_key(path)?)));
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(public_file(path));
    pair
}

/// Where ssh-keygen puts the public half of the key at `path`.
fn public_file(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".pub");
    PathBuf::from(name)
}

/// The public half of the key pair at `path`, `<type> <key>`.
pub(super) fn public_key(path: &Path) -> Result<String> {
    let line = std::fs::read_to_string(public_file(path))?;
    let mut words = line.split_whitespace();
    match (words.next(), words.next()) {
        (Some(kind), Some(key)) => Ok(format!("{kind} {key}")),
        _ => bail!("{}.pub: no key", path.display()),
    }
}

/// A known_hosts line pinning `host`:`port` to the public key `key`.
pub(super) fn known_host(host: &str, port: u16, key: &str) -> String {
    match port {
        22 => format!("{host} {key}\n"),
        _ => format!("[{host}]:{port} {key}\n"),
    }
}

/// A machine as the hub reaches it, its SSH client a script that runs
/// the command here: the image's own job.sh, with a fake prover.
#[cfg(test)]
pub(super) fn test_machine(dir: &Path, prover: &str) -> Remote {
    let job = Path::new(env!("CARGO_MANIFEST_DIR")).join("../hub/prover-worker/job.sh");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = |name: &str, body: &str| {
        let path = bin.join(name);
        std::fs::write(&path, format!("#!/usr/bin/env bash\n{body}")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    };
    script("licash-sp1", prover);
    let ssh = script(
        "ssh",
        &format!(
            "while [[ $1 != -- ]]; do shift; done; shift\n\
             [[ $1 == licash-prover-job ]] || exit 255; shift\n\
             export LICASH_PROVER_JOB_STATE={state} LICASH_PROVER_JOB_SP1={sp1}\n\
             exec bash {job} \"$@\"\n",
            state = dir.join("state").display(),
            sp1 = bin.join("licash-sp1").display(),
            job = job.display(),
        ),
    );
    Remote {
        ssh: ssh.display().to_string(),
        host: "machine".into(),
        port: 2222,
        key: dir.join("key"),
        known_hosts: dir.join("known_hosts"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tar_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for (name, bytes) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(bytes.len() as u64);
            h.set_mode(0o600);
            // Raw, as a hostile machine may write it (the builder refuses
            // `..`).
            h.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
            h.set_cksum();
            tar.append(&h, *bytes).unwrap();
        }
        tar.into_inner().unwrap()
    }

    #[test]
    fn takes_back_what_the_job_makes_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let back = tar_of(&[("./proof.json", b"{}"), ("stdout", b"ok")]);
        unpack(&back, &["proof.json", "stdout"], dir.path()).unwrap();
        assert_eq!(std::fs::read(dir.path().join("proof.json")).unwrap(), b"{}");
        for (bad, why) in [
            (tar_of(&[("input.bin", b"x")]), "not made"),
            (tar_of(&[("../proof.json", b"x")]), "out of its directory"),
            (
                tar_of(&[("proof.json", b"a"), ("proof.json", b"b")]),
                "twice",
            ),
        ] {
            let other = tempfile::tempdir().unwrap();
            assert!(
                unpack(&bad, &["proof.json"], other.path()).is_err(),
                "{why}"
            );
        }
        // A link is no file.
        let mut tar = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        tar.append_link(&mut h, "proof.json", "/etc/passwd")
            .unwrap();
        let link = tar.into_inner().unwrap();
        let other = tempfile::tempdir().unwrap();
        assert!(unpack(&link, &["proof.json"], other.path()).is_err());
        assert!(!other.path().join("proof.json").exists());
    }

    #[test]
    fn names_of_inputs_are_plain() {
        for bad in ["", ".", "..", "a/b", "/etc/x"] {
            assert!(!plain_name(bad), "{bad}");
        }
        assert!(plain_name("chain.receipt"));
    }

    fn job<'a>(dir: &'a Path, out: &'a Path, outputs: &'a [&'a str]) -> Job<'a> {
        let input = dir.join("input.bin");
        std::fs::write(&input, b"statement").unwrap();
        Job {
            command: "hp-prove",
            args: vec!["input.bin".into(), ".".into(), "aa".into()],
            inputs: vec![("input.bin", input)],
            outputs,
            out,
            log: Box::leak(dir.join("prover.log").into_boxed_path()),
            within: Duration::from_secs(30),
        }
    }

    #[test]
    fn a_proof_made_there_comes_back_here() {
        let dir = tempfile::tempdir().unwrap();
        let remote = test_machine(
            dir.path(),
            r#"[[ $1 == hp-prove && $(cat input.bin) == statement ]] || exit 3
               echo '{"seal":"00"}' > proof.json; echo proved"#,
        );
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let outputs = ["proof.json", "stdout"];
        let outcome = remote.run(&job(dir.path(), &out, &outputs), &|| false);
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(
            std::fs::read_to_string(out.join("proof.json")).unwrap(),
            "{\"seal\":\"00\"}\n"
        );
        assert_eq!(
            std::fs::read_to_string(out.join("stdout")).unwrap(),
            "proved\n"
        );
    }

    #[test]
    fn a_prover_failing_is_the_jobs_a_machine_failing_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let outputs = ["proof.json"];
        let failing = test_machine(dir.path(), "echo boom >&2; exit 1");
        let outcome = failing.run(&job(dir.path(), &out, &outputs), &|| false);
        assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
        let log = std::fs::read_to_string(dir.path().join("prover.log")).unwrap();
        assert!(log.contains("boom"), "{log}");
        // What it sends back that the job does not make: the machine's.
        let liar = test_machine(dir.path(), "echo x > proof.json; echo y > other.bin");
        assert!(matches!(
            liar.run(&job(dir.path(), &out, &outputs), &|| false),
            Outcome::Lost(_)
        ));
        // Out of time there.
        let slow = test_machine(dir.path(), "sleep 30");
        let mut j = job(dir.path(), &out, &outputs);
        j.within = Duration::from_secs(1);
        assert!(matches!(slow.run(&j, &|| false), Outcome::Lost(_)));
    }

    #[test]
    fn a_job_stopped_here_ends() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let outputs = ["proof.json"];
        let remote = test_machine(dir.path(), "sleep 60; echo x > proof.json");
        let started = Instant::now();
        let stop = || started.elapsed() > Duration::from_secs(2);
        let outcome = remote.run(&job(dir.path(), &out, &outputs), &stop);
        assert_eq!(outcome, Outcome::Stopped);
        assert!(started.elapsed() < Duration::from_secs(20));
        assert!(!out.join("proof.json").exists());
    }

    /// A job right after one that is ending there (its session gone, it
    /// notices within a second) waits for it: the machine is not taken as
    /// busy, nor let go of.
    #[test]
    fn a_job_waits_for_the_one_ending_there() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let outputs = ["proof.json", "stdout"];
        let remote = test_machine(dir.path(), "echo x > proof.json");
        let state = dir.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        let mut ending = Command::new("flock")
            .arg(state.join("lock"))
            .args(["sleep", "2"])
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(
            remote.run(&job(dir.path(), &out, &outputs), &|| false),
            Outcome::Done
        );
        ending.wait().unwrap();
    }

    #[test]
    fn a_key_made_and_pinned() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("host");
        if keygen(&key, "test").is_err() {
            eprintln!("no ssh-keygen here: skipped");
            return;
        }
        let public = public_key(&key).unwrap();
        assert!(public.starts_with("ssh-ed25519 "), "{public}");
        assert_eq!(
            known_host("1.2.3.4", 2222, &public),
            format!("[1.2.3.4]:2222 {public}\n")
        );
        assert_eq!(known_host("h", 22, "k"), "h k\n");
    }
}

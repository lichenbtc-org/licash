use bitcoin::{consensus::serialize, Address, Network, Transaction};
use serde_json::{json, Value};
use std::process::Command;

pub(super) struct Core(String);

impl Drop for Core {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "-f", &self.0]).output();
    }
}

impl Core {
    pub(super) fn new() -> Self {
        let run = Command::new("docker")
            .args([
                "run",
                "-d",
                "--rm",
                "--network=none",
                "--entrypoint",
                "bitcoind",
                "bitcoin/bitcoin:32.1",
                "-regtest",
                "-listen=0",
                "-fallbackfee=0.0001",
            ])
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let node = Self(String::from_utf8(run.stdout).unwrap().trim().to_owned());
        node.rpc("miner", "createwallet", &["miner"]);
        node.mine(101);
        node
    }

    pub(super) fn rpc(&self, wallet: &str, method: &str, args: &[&str]) -> Value {
        let result = Command::new("docker")
            .args([
                "exec",
                &self.0,
                "bitcoin-cli",
                "-regtest",
                "-rpcwait",
                "-rpcwaittimeout=15",
                &format!("-rpcwallet={wallet}"),
                method,
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{method}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let text = String::from_utf8(result.stdout).unwrap();
        serde_json::from_str(text.trim()).unwrap_or_else(|_| json!(text.trim()))
    }

    pub(super) fn mine(&self, blocks: u32) {
        self.rpc("miner", "-generate", &[&blocks.to_string()]);
    }

    pub(super) fn check(&self, tx: &Transaction) -> Value {
        self.rpc(
            "miner",
            "testmempoolaccept",
            &[&json!([hex::encode(serialize(tx))]).to_string()],
        )[0]
        .clone()
    }

    pub(super) fn send(&self, tx: &Transaction) {
        assert_eq!(
            self.rpc(
                "miner",
                "sendrawtransaction",
                &[&hex::encode(serialize(tx))]
            ),
            tx.compute_txid().to_string()
        );
    }
}

pub(super) fn destination(core: &Core, wallet: &str) -> Address {
    core.rpc(wallet, "getnewaddress", &[])
        .as_str()
        .unwrap()
        .parse::<Address<_>>()
        .unwrap()
        .require_network(Network::Regtest)
        .unwrap()
}

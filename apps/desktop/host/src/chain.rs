//! Bitcoin as the desktop reads it: an Esplora server or a node, which it
//! trusts for the chain, as the light client of the phones trusts none.

use std::{future::Future, sync::mpsc};

use bitcoin::{
    consensus::{deserialize, serialize},
    hashes::Hash,
    BlockHash, Transaction,
};
use licash::spend::ChainProfile;
use licash_chain_client::Source;
use licash_mobile::{ChainError, ChainSource, Network};

/// A chain source the mobile wallet reads Bitcoin from: its calls block,
/// each run on a runtime of its own, as the wallet calls them from its
/// blocking threads.
pub struct Chain {
    source: Source,
    runtime: tokio::runtime::Runtime,
}

impl Chain {
    pub fn new(source: Source) -> anyhow::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("chain")
            .enable_all()
            .build()?;
        Ok(Self { source, runtime })
    }

    /// How it shows: its scheme, host and path, never its credentials.
    pub fn shown(&self) -> String {
        self.source.to_string()
    }

    /// Whether it serves the chain of `network`: an error if it does not,
    /// or could not be asked.
    pub fn serves(&self, network: Network) -> Result<(), ChainError> {
        let source = self.source.clone();
        let profile = self.run(async move { source.profile().await })?;
        let wanted = profile_of(network);
        if profile == wanted {
            return Ok(());
        }
        Err(failed(format!(
            "{} serves {profile:?}, not the wallet's {wanted:?}",
            self.shown()
        )))
    }

    fn run<T: Send + 'static>(
        &self,
        call: impl Future<Output = anyhow::Result<T>> + Send + 'static,
    ) -> Result<T, ChainError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.runtime.spawn(async move {
            let _ = tx.send(call.await);
        });
        match rx.recv() {
            Ok(answer) => answer.map_err(|e| failed(format!("{e:#}"))),
            Err(_) => Err(failed("the chain source stopped".into())),
        }
    }

    fn hash_of(&self, height: u32) -> Result<BlockHash, ChainError> {
        let source = self.source.clone();
        self.run(async move { source.hash(height).await })
    }
}

fn failed(reason: String) -> ChainError {
    ChainError::Failed { reason }
}

fn block_hash(hash: &[u8]) -> Result<BlockHash, ChainError> {
    let bytes: [u8; 32] = hash
        .try_into()
        .map_err(|_| failed(format!("a block hash of {} bytes", hash.len())))?;
    Ok(BlockHash::from_byte_array(bytes))
}

/// The checkpoint profile of the chain of `network`.
pub fn profile_of(network: Network) -> ChainProfile {
    match network {
        Network::Bitcoin => ChainProfile::Core30Mainnet,
        Network::Signet => ChainProfile::Core30Signet,
        Network::Mutinynet => ChainProfile::Mutinynet,
        Network::Regtest => ChainProfile::Core30DefaultRegtest,
    }
}

/// Where a wallet of `network` reads Bitcoin unless told: Mutinynet's own
/// Esplora; none elsewhere, the user naming theirs (on regtest, the chain
/// is theirs alone).
pub fn default_source(network: Network) -> Option<&'static str> {
    match network {
        Network::Mutinynet => Some("esplora+https://mutinynet.com/api"),
        Network::Bitcoin | Network::Signet | Network::Regtest => None,
    }
}

impl ChainSource for Chain {
    fn height(&self) -> Result<u32, ChainError> {
        let source = self.source.clone();
        self.run(async move { Ok(source.tip().await?.height) })
    }

    fn hash(&self, height: u32) -> Result<Vec<u8>, ChainError> {
        Ok(self.hash_of(height)?.to_byte_array().to_vec())
    }

    fn time(&self, height: u32) -> Result<i64, ChainError> {
        let hash = self.hash_of(height)?;
        let source = self.source.clone();
        self.run(async move { Ok(source.header(&hash).await?.time.into()) })
    }

    fn header(&self, height: u32) -> Result<Vec<u8>, ChainError> {
        let hash = self.hash_of(height)?;
        let source = self.source.clone();
        self.run(async move { Ok(serialize(&source.header(&hash).await?)) })
    }

    /// None (no bytes) from Esplora: the wallet looks in blocks whole.
    fn filter(&self, hash: Vec<u8>) -> Result<Vec<u8>, ChainError> {
        let hash = block_hash(&hash)?;
        let source = self.source.clone();
        self.run(async move { Ok(source.filter(&hash).await?.unwrap_or_default()) })
    }

    fn block(&self, hash: Vec<u8>) -> Result<Vec<u8>, ChainError> {
        let hash = block_hash(&hash)?;
        let source = self.source.clone();
        self.run(async move { Ok(serialize(&source.block(&hash).await?)) })
    }

    fn broadcast(&self, tx: Vec<u8>) -> Result<(), ChainError> {
        let tx: Transaction =
            deserialize(&tx).map_err(|e| failed(format!("a transaction: {e}")))?;
        let source = self.source.clone();
        self.run(async move { source.broadcast(&tx).await.map(|_| ()) })
    }

    /// None: payments on their way show once in a block.
    fn unconfirmed(&self, _script: Vec<u8>) -> Result<Vec<u8>, ChainError> {
        Ok(Vec::new())
    }
}

//! Where her garbling is done, when it is not done here.
//!
//! An opening builds her instances twice over: the commitments of all of them
//! when the hub's terms arrive, and each the hub keeps again as she uploads
//! it, seconds of one core each. Where there are cores to spare, in a
//! browser's worker pool, say, whoever has them [`install`]s a [`Pool`], and
//! the driver hands it the jobs ([`GarbleSpec`]) instead of building in place;
//! where there is none, as on every native build, it builds as it did. A pool
//! that fails is built without, and logged.
//!
//! One pool is installed for the whole process: the opening and resuming
//! calls take no more parameters for it, and no opening can tell the pool it
//! used from the one beside it.

use std::sync::{Arc, PoisonError, RwLock};

use anyhow::Result;
use futures_util::future::BoxFuture;
pub use licash_contract::garbling::{GarbleSpec, Garbling};

/// The commitment and the hashlock of each instance, in order.
pub type Commitments = Vec<([u8; 32], [u8; 32])>;

/// Told how many instances are built so far, as each is: a count that only
/// grows, from 1 to the spec's instances. Called from wherever the pool is
/// told its work is done, as often as it likes.
pub type Progress<'a> = &'a (dyn Fn(u32) + Send + Sync);

/// Another worker's garbling: the spec's garbler built, and asked for what
/// the driver would have built itself.
pub trait Pool: Send + Sync {
    /// The commitment and hashlock of each of the spec's instances, in order,
    /// `built` told how many are as they are.
    fn commitments<'a>(
        &'a self,
        spec: &'a GarbleSpec,
        built: Progress<'a>,
    ) -> BoxFuture<'a, Result<Commitments>>;

    /// Instance `i` (from 1), as the hub keeps it.
    fn instance<'a>(&'a self, spec: &'a GarbleSpec, i: u32) -> BoxFuture<'a, Result<Vec<u8>>>;
}

static INSTALLED: RwLock<Option<Arc<dyn Pool>>> = RwLock::new(None);

/// Garble with `pool` from now on: the openings under way go on with it too.
pub fn install(pool: Arc<dyn Pool>) {
    *INSTALLED.write().unwrap_or_else(PoisonError::into_inner) = Some(pool);
}

/// The pool installed, if one is.
pub(super) fn installed() -> Option<Arc<dyn Pool>> {
    INSTALLED
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

#[cfg(test)]
mod tests {
    use futures_util::FutureExt as _;
    use licash_contract::garbling::GarbleSpec as Spec;

    use super::*;

    /// A pool that builds in place, as a worker's would elsewhere.
    struct Inline;

    impl Pool for Inline {
        fn commitments<'a>(
            &'a self,
            spec: &'a GarbleSpec,
            built: Progress<'a>,
        ) -> BoxFuture<'a, Result<Commitments>> {
            async move {
                let made = spec.prepare().commitments(1..spec.instances() + 1)?;
                built(spec.instances());
                Ok(made)
            }
            .boxed()
        }

        fn instance<'a>(&'a self, spec: &'a GarbleSpec, i: u32) -> BoxFuture<'a, Result<Vec<u8>>> {
            async move { spec.prepare().instance(i) }.boxed()
        }
    }

    /// No pool is installed unless one is, and the one installed is the one
    /// the driver finds.
    #[tokio::test]
    async fn a_pool_installed_is_found_and_builds_what_the_spec_says() {
        assert!(installed().is_none());
        install(Arc::new(Inline));
        let pool = installed().expect("installed");
        *INSTALLED.write().unwrap() = None;
        let spec = Spec::decode(&{
            let mut bytes = vec![7; 32];
            bytes.extend([4, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0]);
            bytes
        })
        .unwrap();
        let told = std::sync::Mutex::new(Vec::new());
        let built = |n| told.lock().unwrap().push(n);
        let pairs = pool.commitments(&spec, &built).await.unwrap();
        assert_eq!(*told.lock().unwrap(), [4]);
        assert_eq!(pairs.len(), 4);
        assert_eq!(pairs[1].0, spec.prepare().commitments(2..3).unwrap()[0].0);
        assert!(pool.instance(&spec, 0).await.is_err());
        assert!(installed().is_none());
    }
}

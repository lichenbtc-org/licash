//! The wallet worker's side: dedicated workers spawned from it, each
//! running this module's wasm ([`super::garble_run`] behind `garble-worker.js`),
//! and a [`pool::Pool`] of them for the contracts' driver.
//!
//! A worker that does not start (its script not found, blocked, or its wasm
//! failing) or stops is not asked again: it is dropped, the job fails with
//! why, and the next ask spawns another ([`health`]). [`ready`] starts one
//! before an opening begins, so that an opening that no worker could carry
//! fails at once, with why, and not after waiting on one that never answers.
//!
//! The workers are spawned when the first job asks and ended after
//! [`IDLE`] without one: each holds some 150 MB of wasm memory once it has
//! built an instance. At most [`MOST`] run, or as many as the device has
//! cores less the wallet's own, one at least.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use anyhow::{anyhow, bail, Result};
use futures_util::future::BoxFuture;
use js_sys::{Array, Object, Reflect, Uint8Array};
use licash_contracts::holder::pool::{self, Commitments, GarbleSpec, Progress};
use licash_wallet::timer;
use send_wrapper::SendWrapper;
use tokio::sync::{oneshot, watch, Semaphore};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{MessageEvent, WorkerGlobalScope};

use super::{
    health::{self, Health},
    pairs, runs, Request,
};

/// The most workers: each is a copy of the wallet's wasm and its builds.
const MOST: usize = 4;

/// How long the workers stay once nothing asks of them.
const IDLE: Duration = Duration::from_secs(60);

/// The script of a worker, beside the wallet worker's own.
const SCRIPT: &str = "garble-worker.js";

/// Garble with the workers from now on: the one call the wallet's worker
/// makes, once, before it opens a vault (or the page's script calls it by its
/// export's name). Nothing is spawned until a job asks.
#[wasm_bindgen::prelude::wasm_bindgen(js_name = garble_install)]
pub fn install() {
    let inner = Rc::new(Inner::default());
    POOL.with_borrow_mut(|pool| *pool = Some(Rc::clone(&inner)));
    pool::install(Arc::new(WorkerPool(SendWrapper::new(inner))));
}

thread_local! {
    static POOL: RefCell<Option<Rc<Inner>>> = const { RefCell::new(None) };
}

/// Every worker ended, and the jobs they were at failed: nothing is spawned
/// until a job asks again. What a restart of an opening's preparation does
/// once the driver that asked them is dropped, for the next to find none
/// still at work for it. Nothing where no pool is installed.
pub fn end() {
    if let Some(inner) = POOL.with_borrow(Clone::clone) {
        inner.end();
    }
}

/// [`ready`] for a script to ask (the browser tests' probe), which rejects
/// with why.
#[wasm_bindgen::prelude::wasm_bindgen(js_name = garble_ready)]
pub async fn garble_ready() -> Result<(), JsValue> {
    ready()
        .await
        .map_err(|e| JsValue::from_str(&format!("{e:#}")))
}

/// Whether a garbling worker starts, if the wallet garbles with workers: an
/// error saying why if none does, which an opening fails with before it
/// begins. A worker started stays for the jobs that follow.
pub async fn ready() -> Result<()> {
    let Some(inner) = POOL.with_borrow(Clone::clone) else {
        return Ok(());
    };
    inner.probe().await
}

struct WorkerPool(SendWrapper<Rc<Inner>>);

impl pool::Pool for WorkerPool {
    fn commitments<'a>(
        &'a self,
        spec: &'a GarbleSpec,
        built: Progress<'a>,
    ) -> BoxFuture<'a, Result<Commitments>> {
        let inner = Rc::clone(&self.0);
        let spec = spec.clone();
        Box::pin(SendWrapper::new(async move {
            // One instance to a request, which a free worker takes as it
            // frees ([`Inner::serve`]): each takes seconds, and what is told
            // of how far the garbling has come is as fine as that.
            let done = Rc::new(Cell::new(0u32));
            let jobs = runs(spec.instances(), spec.instances() as usize)
                .into_iter()
                .map(|run| {
                    let (inner, done) = (Rc::clone(&inner), Rc::clone(&done));
                    let (count, request) = (
                        run.end - run.start,
                        Request::Commitments(spec.clone(), run).encode(),
                    );
                    async move {
                        let pairs = pairs(&inner.ask(request).await?)?;
                        done.set(done.get() + count);
                        built(done.get());
                        Ok::<_, anyhow::Error>(pairs)
                    }
                });
            let built = futures_util::future::try_join_all(jobs).await?;
            Ok(built.into_iter().flatten().collect())
        }))
    }

    fn instance<'a>(&'a self, spec: &'a GarbleSpec, i: u32) -> BoxFuture<'a, Result<Vec<u8>>> {
        let inner = Rc::clone(&self.0);
        let request = Request::Instance(spec.clone(), i).encode();
        Box::pin(SendWrapper::new(async move { inner.ask(request).await }))
    }
}

type Waiting = Rc<RefCell<Option<oneshot::Sender<Result<Vec<u8>, String>>>>>;

/// One worker: busy with a request until its reply, or its failure, comes.
struct Slot {
    worker: web_sys::Worker,
    waiting: Waiting,
    busy: Cell<bool>,
    /// Whether the worker started, or why it did not.
    health: Rc<watch::Sender<Health>>,
    // The handlers the worker calls, kept as long as it lives.
    _handlers: Handlers,
}

type Handlers = (
    Closure<dyn FnMut(MessageEvent)>,
    Closure<dyn FnMut(JsValue)>,
);

#[derive(Default)]
struct Inner {
    slots: RefCell<Vec<Rc<Slot>>>,
    /// Requests asked and not answered, and how many were answered, for the
    /// look after [`IDLE`] to know nothing was asked meanwhile.
    asked: Cell<(usize, u64)>,
    /// One permit for each worker's request at a time.
    permits: RefCell<Option<Rc<Semaphore>>>,
}

impl Inner {
    /// How many workers: as the device's cores, less the wallet's, up to
    /// [`MOST`], and one at least.
    fn size(&self) -> usize {
        let scope: WorkerGlobalScope = js_sys::global().unchecked_into();
        let cores = scope.navigator().hardware_concurrency();
        let cores = if cores.is_finite() { cores as usize } else { 1 };
        cores.saturating_sub(1).clamp(1, MOST)
    }

    /// `request` served by a worker that is free, spawned if need be.
    async fn ask(self: &Rc<Self>, request: Vec<u8>) -> Result<Vec<u8>> {
        self.counted(self.serve(request)).await
    }

    /// A worker started, spawned if need be: the first of a run of jobs, so
    /// that what no worker can do is known before they are asked.
    async fn probe(self: &Rc<Self>) -> Result<()> {
        self.counted(async {
            let slot = self.free()?;
            self.started(&slot).await
        })
        .await
    }

    /// `work`, counted as asked, and the workers ended once none has been
    /// for [`IDLE`].
    async fn counted<T>(self: &Rc<Self>, work: impl std::future::Future<Output = T>) -> T {
        let (count, answered) = self.asked.get();
        self.asked.set((count + 1, answered));
        let answer = work.await;
        let (count, answered) = self.asked.get();
        self.asked.set((count - 1, answered + 1));
        if count == 1 {
            let this = Rc::clone(self);
            wasm_bindgen_futures::spawn_local(async move {
                timer::sleep(IDLE).await;
                if this.asked.get() == (0, answered + 1) {
                    this.end();
                }
            });
        }
        answer
    }

    async fn serve(&self, request: Vec<u8>) -> Result<Vec<u8>> {
        let size = self.size();
        let permits = Rc::clone(
            self.permits
                .borrow_mut()
                .get_or_insert_with(|| Rc::new(Semaphore::new(size))),
        );
        let _permit = permits.acquire().await?;
        let slot = self.free()?;
        slot.busy.set(true);
        if let Err(e) = self.started(&slot).await {
            slot.busy.set(false);
            return Err(e);
        }
        let (sender, receiver) = oneshot::channel();
        *slot.waiting.borrow_mut() = Some(sender);
        let sent = Uint8Array::from(request.as_slice());
        let transfer = Array::of1(&sent.buffer());
        if let Err(e) = slot.worker.post_message_with_transfer(&sent, &transfer) {
            slot.busy.set(false);
            bail!("a worker not reached: {e:?}");
        }
        let reply = receiver.await;
        slot.busy.set(false);
        // One that stopped is not asked again.
        if matches!(*slot.health.borrow(), Health::Failed(_)) {
            self.discard(&slot);
        }
        reply
            .map_err(|_| anyhow!("a garbling worker ended"))?
            .map_err(|e| anyhow!("a garbling worker failed: {e}"))
    }

    /// `slot`'s worker started: else it is dropped, and why said.
    async fn started(&self, slot: &Rc<Slot>) -> Result<()> {
        match health::started(slot.health.subscribe(), health::START).await {
            Ok(()) => Ok(()),
            Err(why) => {
                self.discard(slot);
                Err(anyhow!("a garbling worker did not start: {why}"))
            }
        }
    }

    /// `slot`'s worker ended and forgotten, its job failed if one waits.
    fn discard(&self, slot: &Rc<Slot>) {
        slot.worker.terminate();
        self.slots
            .borrow_mut()
            .retain(|other| !Rc::ptr_eq(other, slot));
        if let Some(sender) = slot.waiting.borrow_mut().take() {
            let _ = sender.send(Err("the worker was dropped".into()));
        }
    }

    /// A worker not busy: one the permit held says there is, spawned if the
    /// pool has none yet.
    fn free(&self) -> Result<Rc<Slot>> {
        let mut slots = self.slots.borrow_mut();
        let usable = |slot: &&Rc<Slot>| {
            !slot.busy.get() && !matches!(*slot.health.borrow(), Health::Failed(_))
        };
        if let Some(slot) = slots.iter().find(usable) {
            return Ok(Rc::clone(slot));
        }
        let slot = Rc::new(spawn()?);
        slots.push(Rc::clone(&slot));
        Ok(slot)
    }

    /// Every worker ended, and the pool as at its start.
    fn end(&self) {
        for slot in self.slots.borrow_mut().drain(..) {
            slot.worker.terminate();
            if let Some(sender) = slot.waiting.borrow_mut().take() {
                let _ = sender.send(Err("the pool ended".into()));
            }
        }
        *self.permits.borrow_mut() = None;
    }
}

/// A worker, told of the wasm module to start from.
fn spawn() -> Result<Slot> {
    let global = js_sys::global();
    let scope: WorkerGlobalScope = global.clone().unchecked_into();
    let wallet = scope.location().href();
    let beside = wallet.rsplit_once('/').map_or("", |(base, _)| base);
    let url = trusted(&global, &format!("{beside}/{SCRIPT}"));
    let options = Object::new();
    set(&options, "type", &"module".into())?;
    let constructor = Reflect::get(&global, &"Worker".into())
        .map_err(|e| anyhow!("no workers: {e:?}"))?
        .unchecked_into::<js_sys::Function>();
    let worker = Reflect::construct(&constructor, &Array::of2(&url, &options))
        .map_err(|e| anyhow!("a worker not started: {e:?}"))?
        .unchecked_into::<web_sys::Worker>();

    let waiting: Waiting = Rc::default();
    let (health, _) = watch::channel(Health::Starting);
    let health = Rc::new(health);
    let finish = |waiting: &Waiting, outcome: Result<Vec<u8>, String>| {
        if let Some(sender) = waiting.borrow_mut().take() {
            let _ = sender.send(outcome);
        }
    };
    let on_message = {
        let (waiting, health) = (Rc::clone(&waiting), Rc::clone(&health));
        Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            let data = event.data();
            let field = |name: &str| Reflect::get(&data, &name.into()).unwrap_or(JsValue::NULL);
            if field("ready").as_bool() == Some(true) {
                health.send_replace(Health::Ready);
                return;
            }
            let outcome = match field("error").as_string() {
                Some(error) => {
                    // Before it was ready, it is its start that failed.
                    health.send_if_modified(|now| {
                        let starting = *now == Health::Starting;
                        if starting {
                            *now = Health::Failed(error.clone());
                        }
                        starting
                    });
                    Err(error)
                }
                None => Ok(Uint8Array::new(&field("reply")).to_vec()),
            };
            finish(&waiting, outcome);
        })
    };
    let on_error = {
        let (waiting, health) = (Rc::clone(&waiting), Rc::clone(&health));
        Closure::<dyn FnMut(JsValue)>::new(move |event: JsValue| {
            // A script that could not be loaded is an event with no message.
            let message = Reflect::get(&event, &"message".into())
                .ok()
                .and_then(|m| m.as_string())
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| "its script could not be loaded or it stopped".into());
            health.send_replace(Health::Failed(message.clone()));
            finish(&waiting, Err(message));
        })
    };
    worker.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    worker.set_onerror(Some(on_error.as_ref().unchecked_ref()));
    // The wasm module the wallet runs, compiled: the worker starts from it,
    // downloading and compiling nothing.
    let start = Object::new();
    set(&start, "start", &true.into())?;
    set(&start, "module", &wasm_bindgen::module())?;
    worker
        .post_message(&start)
        .map_err(|e| anyhow!("a worker not reached: {e:?}"))?;
    Ok(Slot {
        worker,
        waiting,
        busy: Cell::new(false),
        health,
        _handlers: (on_message, on_error),
    })
}

fn set(object: &Object, key: &str, value: &JsValue) -> Result<()> {
    Reflect::set(object, &key.into(), value)
        .map(drop)
        .map_err(|e| anyhow!("{e:?}"))
}

/// `url` as the page's trusted types take a script's address, if it has
/// them: a policy named `licash`, which its content security policy lists
/// (the policy the page made is its own: a worker makes one of its own, once,
/// as no two of a name are made).
fn trusted(global: &JsValue, url: &str) -> JsValue {
    thread_local! {
        static POLICY: std::cell::OnceCell<Option<(JsValue, js_sys::Function)>> =
            const { std::cell::OnceCell::new() };
    }
    let make = || -> Option<(JsValue, js_sys::Function)> {
        let types = Reflect::get(global, &"trustedTypes".into())
            .ok()
            .filter(|types| !types.is_undefined())?;
        let rules = Object::new();
        let identity = Closure::<dyn Fn(String) -> String>::new(|s| s).into_js_value();
        set(&rules, "createScriptURL", &identity).ok()?;
        let create: js_sys::Function = Reflect::get(&types, &"createPolicy".into())
            .ok()?
            .dyn_into()
            .ok()?;
        let policy = create.call2(&types, &"licash".into(), &rules).ok()?;
        let script_url = Reflect::get(&policy, &"createScriptURL".into())
            .ok()?
            .dyn_into()
            .ok()?;
        Some((policy, script_url))
    };
    POLICY
        .with(|policy| policy.get_or_init(make).clone())
        .and_then(|(policy, script_url)| script_url.call1(&policy, &url.into()).ok())
        .unwrap_or_else(|| url.into())
}

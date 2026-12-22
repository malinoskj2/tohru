use super::{
    catalog::{self, Models, ModelsNotReady},
    config::{HighProfile, ProfileConfig},
    gpu::{TelemetryError, Usage},
    worker::{HighVoice, Pending, Plan, Running},
};
use crate::protocol::log;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

/// Time for the bar to consume a ready result and report the dragon visible.
const REVEAL_GRACE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Active {
    Low,
    High,
}

impl Active {
    pub fn name(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::High => "high",
        }
    }
}

/// A high profile that has reported ready; dropping it ends its worker.
pub(super) trait Loaded: Send {
    fn voice(&self) -> Arc<dyn HighVoice>;
}

/// A worker that is loading its models.
pub(super) trait Launch: Send {
    fn wait(self: Box<Self>, cancelled: &AtomicBool) -> Result<Box<dyn Loaded>, String>;
}

/// What the selector needs from the machine: GPU telemetry, the model catalog and the worker.
pub(super) trait Backend: Send {
    fn usage(&mut self) -> Result<Usage, TelemetryError>;
    fn resolve(
        &mut self,
        high: &HighProfile,
        root: Option<&Path>,
    ) -> Result<Models, ModelsNotReady>;
    fn launch(&mut self, high: &HighProfile, models: &Models) -> std::io::Result<Box<dyn Launch>>;
}

impl Loaded for Running {
    fn voice(&self) -> Arc<dyn HighVoice> {
        self.client.clone()
    }
}

impl Launch for Pending {
    fn wait(self: Box<Self>, cancelled: &AtomicBool) -> Result<Box<dyn Loaded>, String> {
        Self::wait(*self, cancelled).map(|running| Box::new(running) as Box<dyn Loaded>)
    }
}

pub(super) struct Machine {
    pub script: PathBuf,
}

impl Backend for Machine {
    fn usage(&mut self) -> Result<Usage, TelemetryError> {
        super::gpu::usage()
    }

    fn resolve(
        &mut self,
        high: &HighProfile,
        root: Option<&Path>,
    ) -> Result<Models, ModelsNotReady> {
        catalog::resolve(high, root)
    }

    fn launch(&mut self, high: &HighProfile, models: &Models) -> std::io::Result<Box<dyn Launch>> {
        let plan = Plan {
            high,
            models,
            script: &self.script,
        };
        super::worker::start(&plan).map(|pending| Box::new(pending) as Box<dyn Launch>)
    }
}

pub(super) enum Event {
    Presence(Presence),
    /// A voice turn began; the controller is about to show her.
    Wake,
    Prepare(u64),
    CancelPreparation(u64),
    Ready(u64, Box<dyn Loaded>),
    Failed(u64, String),
    Shutdown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Presence {
    Hidden,
    Visible,
    PreparedAlert,
}

/// Tells the desktop which profile now answers, and why.
pub(super) type Notify = Box<dyn FnMut(Active, &str) + Send>;

/// The loaded high profile that answers use, published by the selector thread.
pub(super) type Published = Arc<Mutex<Option<(u64, Arc<dyn HighVoice>)>>>;

/// When the worker now loading was started; `None` while none is.
pub(super) type Loading = Arc<Mutex<Option<Instant>>>;

enum Worker {
    Idle,
    Starting {
        id: u64,
        cancel: Arc<AtomicBool>,
        /// Someone is waiting for her, rather than an alert warming the voice up.
        foreground: bool,
    },
    Ready {
        id: u64,
        _loaded: Box<dyn Loaded>,
    },
    Stopping {
        id: u64,
        reload: bool,
    },
}

pub(super) struct Core<B: Backend> {
    config: ProfileConfig,
    high: HighProfile,
    backend: B,
    events: Sender<Event>,
    published: Published,
    loading: Loading,
    notify: Notify,
    worker: Worker,
    next_id: u64,
    visible: bool,
    unload_at: Option<Instant>,
    preparation: Option<u64>,
}

impl<B: Backend> Core<B> {
    pub(super) fn new(
        config: ProfileConfig,
        high: HighProfile,
        backend: B,
        events: Sender<Event>,
        published: Published,
        loading: Loading,
        notify: Notify,
    ) -> Self {
        Self {
            config,
            high,
            backend,
            events,
            published,
            loading,
            notify,
            worker: Worker::Idle,
            next_id: 1,
            visible: false,
            unload_at: None,
            preparation: None,
        }
    }

    pub(super) fn unload_at(&self) -> Option<Instant> {
        self.unload_at
    }

    fn current(&self) -> Option<u64> {
        match self.worker {
            Worker::Idle => None,
            Worker::Starting { id, .. }
            | Worker::Ready { id, .. }
            | Worker::Stopping { id, .. } => Some(id),
        }
    }

    fn publish(&self, voice: Option<(u64, Arc<dyn HighVoice>)>) {
        *self
            .published
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = voice;
    }

    fn mark_loading(&self, since: Option<Instant>) {
        *self
            .loading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = since;
    }

    /// Returns false once the selector has shut down.
    pub(super) fn handle(&mut self, event: Event) -> bool {
        match event {
            Event::Presence(presence) => self.presence(presence),
            Event::Wake => self.wake(),
            Event::Prepare(token) => self.prepare(token),
            Event::CancelPreparation(token) => {
                if self.preparation == Some(token) {
                    self.preparation = None;
                    if matches!(
                        self.worker,
                        Worker::Starting {
                            foreground: true,
                            ..
                        }
                    ) {
                        self.hold_for_reveal();
                    } else if !self.visible {
                        self.unload_at = Some(Instant::now() + self.config.unload_after);
                    }
                }
            }
            Event::Ready(id, loaded) => {
                if matches!(self.worker, Worker::Stopping { id: stopping, .. } if stopping == id) {
                    drop(loaded);
                    self.stopped(id);
                    return true;
                }
                if self.current() != Some(id) {
                    return true;
                }
                self.publish(Some((id, loaded.voice())));
                self.mark_loading(None);
                self.worker = Worker::Ready {
                    id,
                    _loaded: loaded,
                };
                log("voice profile: high loaded; new answers use it");
                (self.notify)(Active::High, "loaded");
                self.prepared(Some(id));
            }
            Event::Failed(id, reason) => {
                if self.stopped(id) || self.current() != Some(id) {
                    return true;
                }
                self.take_worker();
                self.prepared(None);
                log(&format!("voice profile: falling back to low; {reason}"));
                (self.notify)(Active::Low, &reason);
            }
            Event::Shutdown => {
                self.visible = false;
                self.unload_at = None;
                self.unload("the voice service stopped");
                return false;
            }
        }
        true
    }

    /// The hidden grace period ended at `now`.
    pub(super) fn expire(&mut self, now: Instant) {
        if !self.visible && self.unload_at.is_some_and(|at| now >= at) {
            self.unload_at = None;
            let seconds = self.config.unload_after.as_secs();
            self.unload(&format!("Tohru has been hidden for {seconds} s"));
        }
    }

    fn presence(&mut self, presence: Presence) {
        self.visible = presence != Presence::Hidden;
        self.unload_at = None;
        if self.visible {
            if presence == Presence::Visible {
                self.wake();
            }
            return;
        }
        match &mut self.worker {
            Worker::Starting { foreground, .. } => *foreground = false,
            Worker::Stopping { reload, .. } => *reload = false,
            _ => {}
        }
        if self.current().is_none() || self.preparation.is_some() {
            return;
        }
        if self.config.unload_after.is_zero() {
            self.unload("Tohru is hidden");
        } else {
            self.unload_at = Some(Instant::now() + self.config.unload_after);
        }
    }

    /// Loads ahead of the show that follows a wake, and still releases it after the grace if
    /// that show never comes.
    fn wake(&mut self) {
        match &mut self.worker {
            Worker::Starting { foreground, .. } => {
                *foreground = true;
                if self.preparation.is_none() {
                    self.hold_for_reveal();
                }
                return;
            }
            Worker::Stopping { reload, .. } => {
                *reload = true;
                return;
            }
            Worker::Ready { .. } => return,
            Worker::Idle => {}
        }
        self.consider(true);
        if !self.visible && self.current().is_some() {
            self.unload_at = Some(Instant::now() + self.config.unload_after);
        }
    }

    fn prepare(&mut self, token: u64) {
        self.preparation = Some(token);
        match &self.worker {
            Worker::Ready { id, .. } => self.prepared(Some(*id)),
            Worker::Starting { .. } => self.unload_at = None,
            Worker::Stopping { .. } => self.prepared(None),
            Worker::Idle => {
                self.consider(false);
                if self.current().is_none() {
                    self.prepared(None);
                } else {
                    self.unload_at = None;
                }
            }
        }
    }

    fn prepared(&mut self, worker: Option<u64>) {
        if let Some(token) = self.preparation.take() {
            if worker.is_some() {
                self.hold_for_reveal();
            }
            super::prepared(token, worker);
        }
    }

    fn hold_for_reveal(&mut self) {
        if !self.visible {
            self.unload_at = Some(Instant::now() + self.config.unload_after.max(REVEAL_GRACE));
        }
    }

    fn consider(&mut self, foreground: bool) {
        let threshold = self.config.threshold_percent;
        let usage = match self.backend.usage() {
            Ok(usage) => usage,
            Err(error) => {
                log(&format!(
                    "voice profile: staying on low; cannot read GPU memory use ({error})"
                ));
                return;
            }
        };
        let (percent, used, total) = (usage.percent(), usage.used_mib, usage.total_mib);
        if percent >= threshold as f64 {
            log(&format!(
                "voice profile: staying on low; GPU VRAM {percent:.0}% used ({used}/{total} MiB) is at or above {threshold}%"
            ));
            return;
        }
        let models = match self
            .backend
            .resolve(&self.high, self.config.model_root.as_deref())
        {
            Ok(models) => models,
            Err(error) => {
                let aliases = error.aliases();
                log(&format!(
                    "voice profile: staying on low; high-VRAM models not ready ({aliases}): {error}"
                ));
                (self.notify)(Active::Low, &format!("models not ready: {aliases}"));
                return;
            }
        };
        let budget = self
            .high
            .vram_mib
            .unwrap_or_else(|| catalog::estimate_vram_mib(&models, self.high.precision));
        let free = usage.free_mib;
        if free < budget {
            log(&format!(
                "voice profile: staying on low; {} needs {budget} MiB and {free} MiB of GPU VRAM is free",
                models.aliases()
            ));
            return;
        }
        let launch = match self.backend.launch(&self.high, &models) {
            Ok(launch) => launch,
            Err(error) => {
                log(&format!(
                    "voice profile: falling back to low; cannot start the worker: {error}"
                ));
                (self.notify)(Active::Low, &error.to_string());
                return;
            }
        };
        let id = self.next_id;
        self.next_id += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        log(&format!(
            "voice profile: GPU VRAM {percent:.0}% used ({used}/{total} MiB) is under {threshold}%; loading {} into about {budget} of {free} MiB free; answering with low until it is ready",
            models.aliases()
        ));
        self.worker = Worker::Starting {
            id,
            cancel: cancel.clone(),
            foreground,
        };
        self.mark_loading(Some(Instant::now()));
        let events = self.events.clone();
        thread::spawn(move || {
            let event = match launch.wait(&cancel) {
                Ok(loaded) => Event::Ready(id, loaded),
                Err(reason) => Event::Failed(id, reason),
            };
            let _ = events.send(event);
        });
    }

    fn take_worker(&mut self) -> Worker {
        self.publish(None);
        self.mark_loading(None);
        std::mem::replace(&mut self.worker, Worker::Idle)
    }

    /// True when a worker was loaded or loading.
    fn stop(&mut self) -> bool {
        if matches!(self.worker, Worker::Stopping { .. }) {
            return false;
        }
        match self.take_worker() {
            Worker::Idle | Worker::Stopping { .. } => false,
            Worker::Starting { id, cancel, .. } => {
                cancel.store(true, Ordering::Relaxed);
                self.worker = Worker::Stopping { id, reload: false };
                true
            }
            Worker::Ready { .. } => true,
        }
    }

    fn stopped(&mut self, id: u64) -> bool {
        let Worker::Stopping {
            id: stopping,
            reload,
        } = self.worker
        else {
            return false;
        };
        if id != stopping {
            return false;
        }
        self.worker = Worker::Idle;
        if reload {
            self.wake();
        }
        true
    }

    fn unload(&mut self, reason: &str) {
        if self.stop() {
            log(&format!(
                "voice profile: high unloaded and its GPU memory released ({reason}); using low"
            ));
            (self.notify)(Active::Low, reason);
        }
    }
}

/// Every decision runs on this one long-lived thread, which is also the thread that starts
/// the worker, so the parent-death signal only fires when the voice service itself exits.
pub(super) fn run<B: Backend>(mut core: Core<B>, events: Receiver<Event>) {
    loop {
        let next = match core.unload_at() {
            Some(at) => events.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match next {
            Ok(event) => {
                if !core.handle(event) {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => core.expire(Instant::now()),
            Err(RecvTimeoutError::Disconnected) => {
                core.handle(Event::Shutdown);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{
        catalog::{Model, tests::high},
        worker::HighError,
    };
    use serde_json::json;
    use std::{sync::mpsc, time::Duration};

    #[derive(Default)]
    struct Record {
        launched: usize,
        stopped: usize,
        notices: Vec<(Active, String)>,
    }

    struct Silent;

    impl HighVoice for Silent {
        fn transcribes(&self) -> bool {
            false
        }

        fn engine(&self) -> &str {
            "silent"
        }

        fn speak(
            &self,
            _: &str,
            _: crate::policy::SpeechTone,
            _: &dyn Fn() -> bool,
        ) -> Result<Option<(Vec<f32>, u32)>, HighError> {
            Ok(Some((vec![0.], 24000)))
        }

        fn transcribe(&self, _: &[f32], _: Instant) -> Result<Option<String>, HighError> {
            Ok(None)
        }
    }

    struct FakeLoaded(Arc<Mutex<Record>>);

    impl Loaded for FakeLoaded {
        fn voice(&self) -> Arc<dyn HighVoice> {
            Arc::new(Silent)
        }
    }

    impl Drop for FakeLoaded {
        fn drop(&mut self) {
            self.0.lock().unwrap().stopped += 1;
        }
    }

    struct FakeLaunch(Result<(), String>, Arc<Mutex<Record>>);

    impl Launch for FakeLaunch {
        fn wait(self: Box<Self>, _: &AtomicBool) -> Result<Box<dyn Loaded>, String> {
            let Self(outcome, record) = *self;
            outcome.map(|()| Box::new(FakeLoaded(record)) as Box<dyn Loaded>)
        }
    }

    fn vram(used_mib: u64, free_mib: u64) -> Usage {
        Usage {
            used_mib,
            free_mib,
            total_mib: 32000,
        }
    }

    struct Fake {
        usage: Option<Usage>,
        models: Result<(), ModelsNotReady>,
        outcome: Result<(), String>,
        record: Arc<Mutex<Record>>,
    }

    impl Backend for Fake {
        fn usage(&mut self) -> Result<Usage, TelemetryError> {
            self.usage.ok_or(TelemetryError::Missing)
        }

        fn resolve(
            &mut self,
            high: &HighProfile,
            _: Option<&Path>,
        ) -> Result<Models, ModelsNotReady> {
            match &self.models {
                Err(ModelsNotReady(problems)) => Err(ModelsNotReady(problems.clone())),
                Ok(()) => Ok(Models {
                    tts: Model {
                        alias: high.tts_model.clone(),
                        path: "/m/voice-tts".into(),
                        bytes: 4_520_159_586,
                    },
                    asr: None,
                }),
            }
        }

        fn launch(&mut self, _: &HighProfile, _: &Models) -> std::io::Result<Box<dyn Launch>> {
            self.record.lock().unwrap().launched += 1;
            Ok(Box::new(FakeLaunch(
                self.outcome.clone(),
                self.record.clone(),
            )))
        }
    }

    struct Harness {
        core: Core<Fake>,
        events: Receiver<Event>,
        published: Published,
        loading: Loading,
        record: Arc<Mutex<Record>>,
    }

    impl Harness {
        fn new(
            unload_after: u64,
            extra: serde_json::Value,
            backend: impl FnOnce(&mut Fake),
        ) -> Self {
            let record = Arc::new(Mutex::new(Record::default()));
            let mut fake = Fake {
                usage: Some(vram(2000, 30000)),
                models: Ok(()),
                outcome: Ok(()),
                record: record.clone(),
            };
            backend(&mut fake);
            let config = ProfileConfig {
                unload_after: Duration::from_secs(unload_after),
                ..ProfileConfig::default()
            };
            let (sender, events) = mpsc::channel();
            let published = Published::default();
            let loading = Loading::default();
            let notices = record.clone();
            let notify = Box::new(move |active, reason: &str| {
                notices
                    .lock()
                    .unwrap()
                    .notices
                    .push((active, reason.to_owned()))
            });
            let core = Core::new(
                config,
                high(extra),
                fake,
                sender,
                published.clone(),
                loading.clone(),
                notify,
            );
            Self {
                core,
                events,
                published,
                loading,
                record,
            }
        }

        /// Delivers what the waiter thread reported back.
        fn settle(&mut self) {
            let event = self.events.recv_timeout(Duration::from_secs(5)).unwrap();
            self.core.handle(event);
        }

        fn active(&self) -> Active {
            if self.published.lock().unwrap().is_some() {
                Active::High
            } else {
                Active::Low
            }
        }

        fn launched(&self) -> usize {
            self.record.lock().unwrap().launched
        }

        fn stopped(&self) -> usize {
            self.record.lock().unwrap().stopped
        }

        fn last_notice(&self) -> Option<(Active, String)> {
            self.record.lock().unwrap().notices.last().cloned()
        }
    }

    #[test]
    fn proactive_prepare_loads_once_and_waits_for_ready() {
        use crate::protocol::{capture, captured};
        capture();
        let mut harness = Harness::new(0, json!({}), |_| {});
        harness.core.handle(Event::Prepare(2));
        assert_eq!(harness.launched(), 1);
        assert!(captured().is_empty());
        assert_eq!(harness.active(), Active::Low);
        assert!(harness.core.unload_at().is_none());

        harness.settle();
        assert_eq!(
            captured(),
            [json!({"event":"alert_prepared","token":2,"worker":1})]
        );
        assert!(harness.core.unload_at().is_some());
        harness
            .core
            .handle(Event::Presence(Presence::PreparedAlert));
        assert_eq!(harness.published.lock().unwrap().as_ref().unwrap().0, 1);
        assert_eq!(harness.launched(), 1);
        assert!(harness.core.unload_at().is_none());

        harness.core.handle(Event::Presence(Presence::Hidden));
        assert_eq!(harness.active(), Active::Low);
        assert_eq!(harness.stopped(), 1, "the hidden dragon ends the worker");
    }

    #[test]
    fn proactive_prepare_falls_back_without_retrying_on_reveal() {
        use crate::protocol::{capture, captured};
        capture();
        let mut harness = Harness::new(0, json!({}), |fake| {
            fake.outcome = Err("the load failed".into());
        });
        harness.core.handle(Event::Prepare(3));
        harness.settle();
        assert_eq!(
            captured(),
            [json!({"event":"alert_prepared","token":3,"worker":null})]
        );
        harness
            .core
            .handle(Event::Presence(Presence::PreparedAlert));
        assert_eq!(harness.launched(), 1);
        assert_eq!(harness.active(), Active::Low);
        harness.core.backend.outcome = Ok(());
        harness.core.handle(Event::Wake);
        harness.settle();
        assert_eq!(harness.launched(), 2);
        assert_eq!(harness.active(), Active::High);
    }

    #[test]
    fn proactive_prepare_joins_a_worker_that_is_already_loading() {
        use crate::protocol::{capture, captured};
        capture();
        let mut harness = Harness::new(0, json!({}), |_| {});
        harness.core.handle(Event::Wake);
        harness.core.handle(Event::Prepare(5));
        assert!(captured().is_empty());
        assert!(harness.core.unload_at().is_none());
        harness.settle();
        assert_eq!(
            captured(),
            [json!({"event":"alert_prepared","token":5,"worker":1})]
        );
        assert_eq!(harness.launched(), 1);
    }

    #[test]
    fn proactive_prepare_without_free_vram_answers_at_once_and_a_later_wake_checks_again() {
        use crate::protocol::{capture, captured};
        capture();
        let mut harness = Harness::new(5, json!({}), |fake| fake.usage = Some(vram(2000, 7167)));
        harness.core.handle(Event::Prepare(6));
        assert_eq!(
            captured(),
            [json!({"event":"alert_prepared","token":6,"worker":null})]
        );
        assert_eq!(harness.launched(), 0);
        harness.core.backend.usage = Some(vram(2000, 7168));
        harness.core.handle(Event::Wake);
        harness.settle();
        assert_eq!((harness.launched(), harness.active()), (1, Active::High));
    }

    #[test]
    fn cancelling_a_warmup_drains_the_old_worker_before_an_interactive_restart() {
        use crate::protocol::{capture, captured};
        capture();
        let mut harness = Harness::new(0, json!({}), |_| {});
        harness.core.handle(Event::Prepare(6));
        harness.core.handle(Event::CancelPreparation(6));
        harness.core.expire(Instant::now());
        harness.core.handle(Event::Presence(Presence::Visible));
        assert_eq!(harness.launched(), 1);
        harness.settle();
        assert_eq!(harness.stopped(), 1);
        assert_eq!(harness.launched(), 2);
        harness.settle();
        assert_eq!(harness.active(), Active::High);
        assert!(captured().is_empty());
    }

    #[test]
    fn interactive_takeover_reuses_the_warming_worker() {
        let mut harness = Harness::new(0, json!({}), |_| {});
        harness.core.handle(Event::Prepare(17));
        harness.core.handle(Event::Wake);
        harness.core.handle(Event::CancelPreparation(17));
        harness.core.expire(Instant::now());
        harness.settle();
        harness.core.handle(Event::Presence(Presence::Visible));
        harness.core.handle(Event::Wake);
        assert_eq!(harness.active(), Active::High);
        assert_eq!(harness.launched(), 1);
        assert_eq!(harness.stopped(), 0);
    }

    #[test]
    fn a_failed_load_is_not_retried_until_she_is_wanted_again() {
        let mut harness = Harness::new(5, json!({}), |fake| {
            fake.outcome = Err("worker failed".into());
        });
        harness.core.handle(Event::Prepare(17));
        harness.core.handle(Event::Presence(Presence::Visible));
        harness.core.handle(Event::CancelPreparation(17));
        harness.settle();
        assert_eq!((harness.launched(), harness.active()), (1, Active::Low));
        harness.core.handle(Event::Wake);
        assert_eq!(harness.launched(), 2);
    }

    #[test]
    fn under_threshold_starts_a_worker_and_switches_when_loaded() {
        let mut harness = Harness::new(30, json!({}), |_| {});
        harness.core.handle(Event::Presence(Presence::Visible));
        assert_eq!(harness.launched(), 1);
        assert_eq!(
            harness.active(),
            Active::Low,
            "low answers while the high profile loads"
        );
        harness.core.handle(Event::Presence(Presence::Visible));
        assert_eq!(
            harness.launched(),
            1,
            "showing again never starts a second worker"
        );
        assert!(
            harness.loading.lock().unwrap().is_some(),
            "answers can see that a load is under way"
        );
        harness.settle();
        assert_eq!(harness.active(), Active::High);
        assert!(harness.loading.lock().unwrap().is_none());
        assert_eq!(harness.last_notice(), Some((Active::High, "loaded".into())));
    }

    #[test]
    fn at_or_over_threshold_unready_models_and_unreadable_vram_stay_low() {
        let mut busy = Harness::new(30, json!({}), |f| f.usage = Some(vram(16000, 16000)));
        busy.core.handle(Event::Presence(Presence::Visible));
        assert_eq!(busy.launched(), 0);

        let mut unready = Harness::new(30, json!({}), |f| {
            f.models = Err(ModelsNotReady(vec![(
                "voice-tts".into(),
                "readiness is missing".into(),
            )]))
        });
        unready.core.handle(Event::Presence(Presence::Visible));
        assert_eq!(
            unready.last_notice(),
            Some((Active::Low, "models not ready: voice-tts".into()))
        );

        let mut blind = Harness::new(30, json!({}), |f| f.usage = None);
        blind.core.handle(Event::Presence(Presence::Visible));
        assert_eq!((unready.launched(), blind.launched()), (0, 0));
    }

    #[test]
    fn models_load_only_when_their_vram_need_is_free() {
        for (extra, free, launched) in [
            (json!({}), 7168, 1),
            (json!({}), 7167, 0),
            (json!({"vram_mib":9000}), 8999, 0),
            (json!({"vram_mib":9000}), 9000, 1),
            (json!({"vram_mib":3000}), 3000, 1),
        ] {
            let mut harness = Harness::new(30, extra.clone(), |f| {
                f.usage = Some(vram(2000, free));
            });
            harness.core.handle(Event::Presence(Presence::Visible));
            assert_eq!(harness.launched(), launched, "{extra} with {free} MiB free");
        }
    }

    #[test]
    fn hidden_unloads_after_the_grace_and_ends_the_worker() {
        let mut harness = Harness::new(30, json!({}), |_| {});
        harness.core.handle(Event::Presence(Presence::Visible));
        harness.settle();
        harness.core.handle(Event::Presence(Presence::Hidden));
        let at = harness.core.unload_at().unwrap();
        assert!(at > Instant::now() + Duration::from_secs(29));
        harness.core.expire(at - Duration::from_secs(1));
        assert_eq!(harness.stopped(), 0);
        harness.core.handle(Event::Presence(Presence::Visible));
        assert!(
            harness.core.unload_at().is_none(),
            "coming back cancels the unload"
        );
        harness.core.expire(at + Duration::from_secs(1));
        assert_eq!(
            harness.stopped(),
            0,
            "an expired deadline that was cancelled is ignored"
        );
        harness.core.handle(Event::Presence(Presence::Hidden));
        harness
            .core
            .expire(Instant::now() + Duration::from_secs(31));
        assert_eq!((harness.stopped(), harness.active()), (1, Active::Low));
        assert_eq!(
            harness.last_notice(),
            Some((Active::Low, "Tohru has been hidden for 30 s".into()))
        );
        harness.core.handle(Event::Presence(Presence::Visible));
        assert_eq!(
            harness.launched(),
            2,
            "the next appearance checks VRAM and loads again"
        );
    }

    #[test]
    fn a_wake_while_hidden_loads_at_once_and_the_show_keeps_it() {
        let mut harness = Harness::new(30, json!({}), |_| {});
        harness.core.handle(Event::Wake);
        assert_eq!(harness.launched(), 1);
        assert!(
            harness.core.unload_at().is_some(),
            "a wake that is never shown still releases"
        );
        harness.core.handle(Event::Presence(Presence::Visible));
        assert!(harness.core.unload_at().is_none());
        harness.settle();
        harness.core.handle(Event::Wake);
        assert_eq!(harness.launched(), 1, "a loaded profile is kept");
        assert_eq!(harness.active(), Active::High);
    }

    #[test]
    fn zero_grace_unloads_at_once() {
        let mut harness = Harness::new(0, json!({}), |_| {});
        harness.core.handle(Event::Presence(Presence::Visible));
        harness.settle();
        harness.core.handle(Event::Presence(Presence::Hidden));
        assert_eq!(harness.stopped(), 1);
        assert!(harness.core.unload_at().is_none());
    }

    #[test]
    fn failed_load_falls_back_and_stale_failures_are_ignored() {
        let mut failing = Harness::new(30, json!({}), |f| {
            f.outcome = Err("the high-VRAM voice worker exited with exit status: 1".into())
        });
        failing.core.handle(Event::Presence(Presence::Visible));
        failing.settle();
        assert_eq!(failing.active(), Active::Low);
        assert!(failing.last_notice().unwrap().1.contains("exited"));

        let mut harness = Harness::new(30, json!({}), |_| {});
        harness.core.handle(Event::Presence(Presence::Visible));
        harness.settle();
        harness.core.handle(Event::Failed(
            99,
            "late failure from an older worker".into(),
        ));
        assert_eq!((harness.active(), harness.stopped()), (Active::High, 0));
        harness.core.handle(Event::Failed(
            1,
            "the high-VRAM voice worker failed: exited".into(),
        ));
        assert_eq!((harness.active(), harness.stopped()), (Active::Low, 1));
    }

    #[test]
    fn a_late_ready_after_unload_releases_at_once() {
        let mut harness = Harness::new(0, json!({}), |_| {});
        harness.core.handle(Event::Presence(Presence::Visible));
        harness.core.handle(Event::Presence(Presence::Hidden));
        assert!(harness.loading.lock().unwrap().is_none());
        harness.settle();
        assert_eq!((harness.active(), harness.stopped()), (Active::Low, 1));
    }

    #[test]
    fn shutdown_ends_the_worker_and_the_thread_never_blocks_callers() {
        let mut harness = Harness::new(30, json!({}), |_| {});
        harness.core.handle(Event::Presence(Presence::Visible));
        harness.settle();
        assert!(!harness.core.handle(Event::Shutdown));
        assert_eq!(harness.stopped(), 1);
        assert_eq!(
            harness.last_notice(),
            Some((Active::Low, "the voice service stopped".into()))
        );

        let harness = Harness::new(30, json!({}), |_| {});
        let (record, published) = (harness.record.clone(), harness.published.clone());
        let (sender, events) = mpsc::channel();
        let core = Core::new(
            ProfileConfig::default(),
            high(json!({})),
            harness.core.backend,
            sender.clone(),
            published,
            Loading::default(),
            Box::new(|_, _| {}),
        );
        let thread = thread::spawn(move || run(core, events));
        sender.send(Event::Presence(Presence::Visible)).unwrap();
        sender.send(Event::Shutdown).unwrap();
        thread.join().unwrap();
        assert_eq!(record.lock().unwrap().launched, 1);
    }
}

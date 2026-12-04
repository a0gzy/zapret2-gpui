//! Background core of the native GUI.
//!
//! Owns the connection to zapret2-svc (the engine always runs there), the
//! local diagnostics service and every long-running cycle that the WebView
//! frontend used to drive from JavaScript: auto-tune, the watchdog, the
//! block classifier, autostart and the graceful quit. The UI thread only
//! reads [`Snapshot`]s and starts operations; nothing here blocks a frame.

use std::io::ErrorKind;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::repaint::Repaint;
use parking_lot::{Mutex, RwLock};
use tokio::sync::Notify;

use crate::engine::block_classifier::orchestrate::{self, ClassifierTarget, SysProbe};
use crate::engine::block_classifier::{
    ClassifierSession, ClassifierStage, ClassifierTimeouts, Diagnosis,
};
use crate::engine::probes::{
    DiagnosticsReport, DiagnosticsService, ProbeStatus, StrategyProbeResult,
    StrategyScreenResult,
};
use crate::engine::{LogEntry, RecorderStatus, SupervisorState, SupervisorStatus, TgProxyStatus};
use crate::engine::doh_resolver::DohStatus;
use crate::platform::process::discover_strategies;
use crate::platform::settings;
use crate::svc_client::{ensure_svc_attached, SvcClient};

pub use super::tuning::{LogLevel, TuneKind, TunePhase, TuneState};

const LOG_LIMIT: usize = 500;
const POLL_FAST: Duration = Duration::from_secs(2);

pub(super) const BUSY_TEXT: &str = "Движок сейчас переключается, попробуйте через несколько секунд";
pub const ADMIN_TEXT: &str = "Для работы драйвера WinDivert нужны права администратора. Перезапустите приложение от имени администратора.";

/// What the GUI knows about the service right now.
#[derive(Clone, Debug)]
pub enum Link {
    /// The first status poll has not finished yet.
    Connecting,
    /// No service process: the engine is stopped.
    Offline,
    Online(SupervisorStatus),
    /// The endpoint exists but does not answer.
    Broken(String),
}

impl Link {
    pub fn status(&self) -> Option<&SupervisorStatus> {
        match self {
            Link::Online(status) => Some(status),
            _ => None,
        }
    }

    pub fn state(&self) -> SupervisorState {
        self.status().map_or(SupervisorState::Stopped, |s| s.state)
    }

    pub fn running(&self) -> bool {
        self.state() == SupervisorState::Running
    }

    pub fn active_strategy(&self) -> Option<&str> {
        self.status().and_then(|s| s.active_strategy.as_deref())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Success,
    Error,
}

#[derive(Clone, Debug)]
pub struct Notice {
    pub kind: NoticeKind,
    pub text: String,
}

/// Everything the UI renders from the background state, cheap to clone.
#[derive(Clone)]
pub struct Snapshot {
    pub link: Link,
    pub logs: Arc<Vec<LogEntry>>,
    pub tg: Option<Result<TgProxyStatus, String>>,
    pub report: DiagnosticsReport,
    pub probing: bool,
    pub watchdog: WatchdogView,
}

#[derive(Clone, Debug, Default)]
pub struct WatchdogView {
    /// Unix seconds of the last finished watchdog check.
    pub last_check: Option<u64>,
    pub escalating: bool,
    pub last_event: Option<String>,
}

pub struct Core {
    pub(super) ctx: Repaint,
    client: tokio::sync::Mutex<Option<Arc<SvcClient>>>,
    pub diag: Arc<DiagnosticsService>,
    snap: RwLock<Snapshot>,
    notices: Mutex<Vec<Notice>>,
    pub(super) probe_cycle: AtomicBool,
    pub(super) tune: Mutex<TuneState>,
    pub(super) tune_cancel: AtomicBool,
    pub tune_fast: AtomicBool,
    /// Auto-tune and generator: no quick screen, every variant gets the
    /// precise check.
    pub tune_deep: AtomicBool,
    /// Config generator: how many chains one run tries.
    pub gen_limit: std::sync::atomic::AtomicUsize,
    /// Config generator: leave out chains already tried on this machine.
    pub gen_skip_tried: AtomicBool,
    classifier_lock: tokio::sync::Mutex<()>,
    classifier_cancel: AtomicBool,
    classifier_stage: Mutex<Option<ClassifierStage>>,
    pub(super) classifier_open: AtomicBool,
    watch_logs: AtomicBool,
    watch_tg: AtomicBool,
    wake: Notify,
    quitting: AtomicBool,
    update: Mutex<UpdateView>,
}

impl Core {
    pub fn new(ctx: Repaint) -> Arc<Self> {
        Arc::new(Self {
            ctx,
            client: tokio::sync::Mutex::new(None),
            diag: Arc::new(DiagnosticsService::new()),
            snap: RwLock::new(Snapshot {
                link: Link::Connecting,
                logs: Arc::new(Vec::new()),
                tg: None,
                report: DiagnosticsReport::default(),
                probing: false,
                watchdog: WatchdogView::default(),
            }),
            notices: Mutex::new(Vec::new()),
            probe_cycle: AtomicBool::new(false),
            tune: Mutex::new(TuneState::default()),
            tune_cancel: AtomicBool::new(false),
            tune_fast: AtomicBool::new(true),
            tune_deep: AtomicBool::new(false),
            gen_limit: std::sync::atomic::AtomicUsize::new(100),
            gen_skip_tried: AtomicBool::new(true),
            classifier_lock: tokio::sync::Mutex::new(()),
            classifier_cancel: AtomicBool::new(false),
            classifier_stage: Mutex::new(None),
            classifier_open: AtomicBool::new(false),
            watch_logs: AtomicBool::new(false),
            watch_tg: AtomicBool::new(false),
            wake: Notify::new(),
            quitting: AtomicBool::new(false),
            update: Mutex::new(UpdateView::default()),
        })
    }

    // ------------------------------------------------------------------
    // UI-facing state
    // ------------------------------------------------------------------

    pub fn snapshot(&self) -> Snapshot {
        self.snap.read().clone()
    }

    pub fn take_notices(&self) -> Vec<Notice> {
        std::mem::take(&mut *self.notices.lock())
    }

    pub fn notify(&self, kind: NoticeKind, text: impl Into<String>) {
        self.notices.lock().push(Notice {
            kind,
            text: text.into(),
        });
        self.ctx.request_repaint();
    }

    pub fn classifier_stage(&self) -> Option<ClassifierStage> {
        *self.classifier_stage.lock()
    }

    pub fn set_classifier_open(&self, open: bool) {
        self.classifier_open.store(open, Ordering::SeqCst);
    }

    pub fn probe_cycle_running(&self) -> bool {
        self.probe_cycle.load(Ordering::SeqCst)
    }

    pub fn set_watch_logs(&self, on: bool) {
        if self.watch_logs.swap(on, Ordering::SeqCst) != on && on {
            self.wake.notify_one();
        }
    }

    pub fn set_watch_tg(&self, on: bool) {
        if self.watch_tg.swap(on, Ordering::SeqCst) != on && on {
            self.wake.notify_one();
        }
    }

    pub fn quitting(&self) -> bool {
        self.quitting.load(Ordering::SeqCst)
    }

    fn update_snap(&self, f: impl FnOnce(&mut Snapshot)) {
        f(&mut self.snap.write());
        self.ctx.request_repaint();
    }

    // ------------------------------------------------------------------
    // Service connection
    // ------------------------------------------------------------------

    /// Client to an already running service, without spawning one.
    async fn connected(&self) -> Option<Arc<SvcClient>> {
        if let Some(client) = self.client.lock().await.clone() {
            return Some(client);
        }
        let client = SvcClient::connect().await.ok()?;
        client.hello().await.ok()?;
        let client = Arc::new(client);
        *self.client.lock().await = Some(Arc::clone(&client));
        Some(client)
    }

    /// Client to the service, spawning it when it is not running.
    pub async fn attached(&self) -> Result<Arc<SvcClient>, String> {
        if let Some(client) = self.client.lock().await.clone() {
            return Ok(client);
        }
        let client = ensure_svc_attached(Duration::from_secs(10)).await?;
        *self.client.lock().await = Some(Arc::clone(&client));
        Ok(client)
    }

    async fn drop_client(&self) {
        *self.client.lock().await = None;
    }

    /// Fresh engine status straight from the service.
    pub async fn read_link(&self) -> Link {
        let existing = self.client.lock().await.clone();
        if let Some(client) = existing {
            match client.get_status().await {
                Ok(status) => return Link::Online(status),
                Err(_) => self.drop_client().await,
            }
        }
        let client = match SvcClient::connect().await {
            Ok(client) => client,
            Err(error) if error.kind() == ErrorKind::NotFound => return Link::Offline,
            Err(error) => return Link::Broken(error.to_string()),
        };
        match client.hello().await {
            Ok(reply) => {
                *self.client.lock().await = Some(Arc::new(client));
                Link::Online(reply.status)
            }
            Err(error) => Link::Broken(error.to_string()),
        }
    }

    async fn engine_state(&self) -> (SupervisorState, Option<String>) {
        let link = self.read_link().await;
        (link.state(), link.active_strategy().map(str::to_owned))
    }

    // ------------------------------------------------------------------
    // Engine control
    // ------------------------------------------------------------------

    pub async fn start(&self, strategy: Option<String>) -> Result<(), String> {
        if let Some(problem) = engine_files_problem() {
            return Err(problem);
        }
        let client = self.attached().await?;
        let result = client.start(strategy, None).await;
        self.wake.notify_one();
        result.map_err(humanize_error)
    }

    /// Starts the engine with explicit arguments, carried by an installed
    /// strategy id that picks the engine binary (winws2 for zapret2 ids).
    pub async fn start_with_args(&self, carrier: String, args: Vec<String>) -> Result<(), String> {
        if let Some(problem) = engine_files_problem() {
            return Err(problem);
        }
        let client = self.attached().await?;
        let result = client.start(Some(carrier), Some(args)).await;
        self.wake.notify_one();
        result.map_err(humanize_error)
    }

    pub async fn stop(&self) -> Result<(), String> {
        let result = match self.connected().await {
            Some(client) => client.stop().await,
            None => Ok(()),
        };
        self.wake.notify_one();
        result.map_err(humanize_error)
    }

    /// Re-applies settings that are consumed at engine start. Leaves a
    /// one-off custom-args run alone: restarting it would silently switch
    /// it to another strategy. Returns whether a restart happened.
    pub async fn restart_if_running(&self) -> Result<bool, String> {
        let link = self.read_link().await;
        let Some(status) = link.status() else {
            return Ok(false);
        };
        if status.state != SupervisorState::Running || status.active_custom_args {
            return Ok(false);
        }
        if self.probe_cycle_running() {
            return Ok(false);
        }
        self.start(status.active_strategy.clone()).await?;
        Ok(true)
    }

    pub async fn clear_logs(&self) -> Result<(), String> {
        if let Some(client) = self.connected().await {
            client.clear_logs().await?;
        }
        self.update_snap(|s| s.logs = Arc::new(Vec::new()));
        Ok(())
    }

    pub async fn all_logs(&self) -> Vec<LogEntry> {
        match self.connected().await {
            Some(client) => client.get_logs(LOG_LIMIT).await.unwrap_or_default(),
            None => Vec::new(),
        }
    }

    // ------------------------------------------------------------------
    // Telegram bridge (always lives in the service)
    // ------------------------------------------------------------------

    pub async fn tg_start(&self) -> Result<(), String> {
        let client = self.attached().await?;
        let result = client.tgproxy_start().await;
        self.wake.notify_one();
        result
    }

    pub async fn tg_stop(&self) -> Result<(), String> {
        let result = match self.connected().await {
            Some(client) => client.tgproxy_stop().await,
            None => Ok(()),
        };
        self.wake.notify_one();
        result
    }

    pub async fn tg_set_config(&self, port: u16, secret: String) -> Result<(), String> {
        let result = self.attached().await?.tgproxy_set_config(port, secret).await;
        self.wake.notify_one();
        result
    }

    pub async fn tg_regenerate(&self) -> Result<String, String> {
        let result = self.attached().await?.tgproxy_regenerate_secret().await;
        self.wake.notify_one();
        result
    }

    pub async fn tg_set_mode(&self, mode: String) -> Result<(), String> {
        let result = self.attached().await?.tgproxy_set_mode(mode).await;
        self.wake.notify_one();
        result
    }

    pub async fn tg_set_lan(&self, enabled: bool) -> Result<(), String> {
        let result = self.attached().await?.tgproxy_set_lan(enabled).await;
        self.wake.notify_one();
        result
    }

    pub async fn tg_test(&self) -> Result<u64, String> {
        let client = self.attached().await?;
        client
            .tgproxy_test_connection()
            .await
            .map(|rtt| rtt.as_millis() as u64)
    }

    // ------------------------------------------------------------------
    // Address recorder (lives in the service; used by the gpui window)
    // ------------------------------------------------------------------

    /// State of the recording. A service that is not running has none:
    /// asking must not start it.
    #[allow(dead_code)]
    pub async fn recorder_status(&self) -> Result<RecorderStatus, String> {
        match self.connected().await {
            Some(client) => client.recorder_status().await.map_err(recorder_error),
            None => Ok(RecorderStatus::default()),
        }
    }

    #[allow(dead_code)]
    pub async fn recorder_start(&self, paths: Vec<String>) -> Result<RecorderStatus, String> {
        let client = self.attached().await?;
        client.recorder_start(paths).await.map_err(recorder_error)
    }

    #[allow(dead_code)]
    pub async fn recorder_stop(&self) -> Result<RecorderStatus, String> {
        match self.connected().await {
            Some(client) => client.recorder_stop().await.map_err(recorder_error),
            None => Ok(RecorderStatus::default()),
        }
    }

    // ------------------------------------------------------------------
    // DoH forwarder for selected services (lives in the service)
    // ------------------------------------------------------------------

    /// State of the forwarder. A service that is not running has none:
    /// asking must not start it.
    #[allow(dead_code)]
    pub async fn doh_status(&self) -> Result<DohStatus, String> {
        match self.connected().await {
            Some(client) => client.doh_status().await.map_err(doh_error),
            None => Ok(DohStatus::default()),
        }
    }

    /// Starts the forwarder, or restarts it with the saved set list.
    #[allow(dead_code)]
    pub async fn doh_start(&self) -> Result<DohStatus, String> {
        let client = self.attached().await?;
        client.doh_start().await.map_err(doh_error)
    }

    #[allow(dead_code)]
    pub async fn doh_stop(&self) -> Result<DohStatus, String> {
        match self.connected().await {
            Some(client) => client.doh_stop().await.map_err(doh_error),
            None => Ok(DohStatus::default()),
        }
    }

    /// Resolves `name` over DoH through its set; the result is in
    /// `last_test`.
    #[allow(dead_code)]
    pub async fn doh_test(&self, name: String) -> Result<DohStatus, String> {
        let client = self.attached().await?;
        client.doh_test(name, None).await.map_err(doh_error)
    }

    // ------------------------------------------------------------------
    // Probes
    // ------------------------------------------------------------------

    /// Probes every service; deep mode adds the YouTube body check.
    pub async fn refresh_probes(&self, deep: bool) -> DiagnosticsReport {
        self.update_snap(|s| s.probing = true);
        let report = if deep {
            self.diag.run_probes_now_deep().await
        } else {
            self.diag.run_probes_now().await
        };
        self.update_snap(|s| {
            s.report = report.clone();
            s.probing = false;
        });
        report
    }

    // ------------------------------------------------------------------
    // Watchdog
    // ------------------------------------------------------------------

    /// Periodically re-checks YouTube and Discord through the running
    /// strategy; two bad checks in a row escalate to a headless auto-tune
    /// that switches to a strictly better strategy.
    async fn run_watchdog(self: Arc<Self>) {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let mut failures = 0u32;
        let mut last_strategy: Option<String> = None;
        let mut next_check = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_secs(20)).await;
            if self.quitting() {
                return;
            }
            let prefs = settings::load_settings();
            if !prefs.watchdog_enabled {
                failures = 0;
                continue;
            }
            let link = self.snap.read().link.clone();
            let active = link.active_strategy().map(str::to_owned);
            if active != last_strategy {
                last_strategy = active.clone();
                failures = 0;
            }
            if Instant::now() < next_check {
                continue;
            }
            let interval = Duration::from_secs(prefs.watchdog_interval_minutes.clamp(5, 120) * 60);
            next_check = Instant::now() + interval;
            if !link.running() || self.cycle_blocked() {
                continue;
            }
            let report = self.refresh_probes(true).await;
            self.update_snap(|s| s.watchdog.last_check = Some(now_epoch()));
            if !self.read_link().await.running() || self.cycle_blocked() {
                continue;
            }
            if report.youtube.status == ProbeStatus::Checking
                || report.discord.status == ProbeStatus::Checking
            {
                continue;
            }
            let bad = degraded_services(&report);
            if bad.is_empty() {
                failures = 0;
                continue;
            }
            failures += 1;
            if failures < 2 {
                // Confirm quickly instead of waiting a full interval.
                next_check = Instant::now() + Duration::from_secs(60);
                continue;
            }
            failures = 0;
            self.escalate(&report, &bad, active).await;
        }
    }

    fn cycle_blocked(&self) -> bool {
        self.probe_cycle_running()
            || self.tune.lock().open
            || self.classifier_open.load(Ordering::SeqCst)
    }

    async fn escalate(&self, trigger: &DiagnosticsReport, bad: &[&str], trigger_id: Option<String>) {
        if self.probe_cycle.swap(true, Ordering::SeqCst) {
            return;
        }
        self.update_snap(|s| s.watchdog.escalating = true);
        let outcome = self.escalate_inner(trigger, bad, trigger_id).await;
        self.probe_cycle.store(false, Ordering::SeqCst);
        self.update_snap(|s| {
            s.watchdog.escalating = false;
            if let Some(text) = &outcome {
                s.watchdog.last_event = Some(text.clone());
            }
        });
        if let Some(text) = outcome {
            self.notify(NoticeKind::Info, text);
        }
    }

    async fn escalate_inner(
        &self,
        trigger: &DiagnosticsReport,
        bad: &[&str],
        trigger_id: Option<String>,
    ) -> Option<String> {
        let (was_running, original, _) = self.cycle_origin().await?;
        let cancelled = || self.tune.lock().open || self.classifier_open.load(Ordering::SeqCst);
        let mut results = Vec::new();
        let mut last_started = None;
        for id in &super::tuning::candidates() {
            if cancelled() || self.quitting() {
                break;
            }
            last_started = Some((*id).to_owned());
            let res = self.probe_strategy(id).await;
            let fatal = fatal_probe_error(res.error.as_deref()).is_some();
            results.push(res);
            if fatal {
                break;
            }
        }
        let names = strategy_names();
        let name_of = |id: &str| names.iter().find(|(i, _)| i == id).map_or(id.to_owned(), |(_, n)| n.clone());
        if last_started.is_some()
            && !self
                .restore_after_cycle(was_running, original.clone(), last_started.clone(), false)
                .await
        {
            let from = original.as_deref().map(name_of).unwrap_or_default();
            let to = last_started.as_deref().map(name_of).unwrap_or_default();
            return Some(format!(
                "Сторож не смог вернуть стратегию: хотел вернуть {from}, но сейчас работает {to}. Переключите стратегию вручную."
            ));
        }
        if !settings::load_settings().watchdog_enabled || cancelled() {
            return None;
        }
        let (state, current) = self.engine_state().await;
        if state != SupervisorState::Running || current != trigger_id {
            return None;
        }
        let winner = pick_watchdog_winner(&results)?;
        let current_score = results
            .iter()
            .find(|r| Some(&r.strategy_id) == current.as_ref() && r.engine_running)
            .map_or_else(|| yt_disc_report_score(trigger), yt_disc_score);
        if Some(&winner.strategy_id) == current.as_ref() || yt_disc_score(&winner) <= current_score {
            return None;
        }
        self.start(Some(winner.strategy_id.clone())).await.ok()?;
        let (_, now_active) = self.engine_state().await;
        if now_active.as_deref() != Some(winner.strategy_id.as_str()) {
            return None;
        }
        let services = bad.join(", ");
        Some(match current.as_deref() {
            Some(from) => format!(
                "Сторож переключил стратегию. Просадка: {services}. С {} на {}.",
                name_of(from),
                winner.strategy_name
            ),
            None => format!(
                "Сторож переключил стратегию. Просадка: {services}. Теперь {}.",
                winner.strategy_name
            ),
        })
    }

    // ------------------------------------------------------------------
    // Block classifier
    // ------------------------------------------------------------------

    pub fn cancel_classifier(&self) {
        self.classifier_cancel.store(true, Ordering::SeqCst);
    }

    /// Classifies why a target does not open, on the raw provider path:
    /// the engine is stopped for the whole cycle and restored afterwards.
    /// A dead-man record is persisted first so an interrupted cycle is
    /// recovered on the next launch.
    pub async fn classify(
        &self,
        target: String,
        target_name: Option<String>,
    ) -> Result<Option<Diagnosis>, String> {
        let _guard = self
            .classifier_lock
            .try_lock()
            .map_err(|_| "Сейчас идёт другая проверка. Дождитесь её окончания.".to_owned())?;
        if self.probe_cycle.swap(true, Ordering::SeqCst) {
            return Err("Сейчас идёт другая проверка. Дождитесь её окончания.".to_owned());
        }
        let result = self.classify_inner(&target, target_name).await;
        self.probe_cycle.store(false, Ordering::SeqCst);
        *self.classifier_stage.lock() = None;
        result
    }

    async fn classify_inner(
        &self,
        target: &str,
        target_name: Option<String>,
    ) -> Result<Option<Diagnosis>, String> {
        let ct = resolve_classifier_target(target, target_name).await?;
        self.classifier_cancel.store(false, Ordering::SeqCst);
        let link = self.read_link().await;
        let (was_running, strategy_id) = match link.state() {
            SupervisorState::Running => {
                let status = link.status().expect("running link carries a status");
                (
                    true,
                    if status.active_custom_args {
                        None
                    } else {
                        status.active_strategy.clone()
                    },
                )
            }
            SupervisorState::Stopped | SupervisorState::Error => (false, None),
            _ => {
                return Err(
                    "Движок сейчас включается или выключается — подождите несколько секунд и попробуйте снова"
                        .to_owned(),
                )
            }
        };

        settings::update_settings(|s| {
            s.classifier_session = Some(ClassifierSession {
                started_epoch: now_epoch(),
                was_engine_running: was_running,
                strategy_id: strategy_id.clone(),
                target: ct.host.clone(),
            });
        })?;

        if was_running {
            if let Err(error) = self.stop().await {
                let _ = settings::update_settings(|s| s.classifier_session = None);
                return Err(format!("Не удалось остановить обход для проверки: {error}"));
            }
            tokio::time::sleep(Duration::from_millis(700)).await;
        }

        let ctx = self.ctx.clone();
        let stage = &self.classifier_stage;
        let progress = move |next: ClassifierStage| {
            *stage.lock() = Some(next);
            ctx.request_repaint();
        };
        let outcome = orchestrate::run_classification(
            self.diag.as_ref(),
            &ct,
            &ClassifierTimeouts::default(),
            &progress,
            &self.classifier_cancel,
        )
        .await;

        let mut engine_back = !was_running;
        if was_running {
            engine_back = self.start(strategy_id).await.is_ok() || self.read_link().await.running();
        }
        if !engine_back {
            return Err(
                "Проверка завершена, но обход не удалось включить обратно. Включите его вручную на главном экране — при следующем запуске приложение попробует вернуть его само."
                    .to_owned(),
            );
        }
        let _ = settings::update_settings(|s| s.classifier_session = None);
        Ok(outcome.ok())
    }

    /// Dead-man recovery: a classification interrupted mid-way may have
    /// left the engine stopped; start it again on the recorded strategy.
    async fn restore_classifier_session(&self) {
        let Some(session) = settings::load_settings().classifier_session else {
            return;
        };
        let mut engine_back = !session.was_engine_running;
        if session.was_engine_running {
            engine_back = self.read_link().await.running()
                || self.start(session.strategy_id.clone()).await.is_ok();
        }
        if !engine_back {
            return;
        }
        let _ = settings::update_settings(|s| s.classifier_session = None);
        if session.was_engine_running {
            let text = match session.strategy_id.as_deref() {
                Some(id) => format!(
                    "Прошлая проверка причины блокировки была прервана. Обход возвращён на стратегию «{}».",
                    strategy_name(id).unwrap_or_else(|| id.to_owned())
                ),
                None => "Прошлая проверка причины блокировки была прервана. Обход возвращён на сохранённую стратегию.".to_owned(),
            };
            self.notify(NoticeKind::Info, text);
        }
    }

    // ------------------------------------------------------------------
    // Lifecycle
    // ------------------------------------------------------------------

    /// Starts the background loops. `autostart` mirrors the logon task:
    /// the bypass is switched on with the last used strategy.
    /// `background` = false (screenshot tour) keeps only the status poller:
    /// no probes, watchdog, bridge autostart or recovery.
    pub fn launch(self: &Arc<Self>, handle: &tokio::runtime::Handle, autostart: bool, background: bool) {
        handle.spawn(Arc::clone(self).poll_loop());
        if !background {
            return;
        }
        handle.spawn(Arc::clone(self).run_watchdog());
        handle.spawn(Arc::clone(self).maintenance_loop());

        let core = Arc::clone(self);
        handle.spawn(async move {
            let link = core.read_link().await;
            core.update_snap(|s| s.link = link.clone());
            core.restore_classifier_session().await;

            if autostart {
                tokio::time::sleep(Duration::from_secs(2)).await;
                if !core.read_link().await.running() {
                    if let Err(error) = core.start(None).await {
                        core.notify(
                            NoticeKind::Error,
                            format!("Не удалось включить обход при входе в Windows: {error}"),
                        );
                    }
                }
            }

            // The bridge lives in the service; bring it back when the user
            // left it enabled.
            if settings::load_settings().tgproxy_enabled {
                if let Ok(client) = core.attached().await {
                    let running = client.tgproxy_get_status().await.is_ok_and(|status| {
                        matches!(
                            status.state,
                            SupervisorState::Running | SupervisorState::Starting
                        )
                    });
                    if !running {
                        let _ = client.tgproxy_start().await;
                    }
                }
            }
            core.wake.notify_one();
        });

        let core = Arc::clone(self);
        handle.spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            core.refresh_probes(false).await;
        });
    }

    async fn poll_loop(self: Arc<Self>) {
        let mut last_state = SupervisorState::Stopped;
        let mut last_logs: Option<Vec<LogEntry>> = None;
        loop {
            if self.quitting() {
                return;
            }
            let link = self.read_link().await;
            let state = link.state();
            let became_running =
                state == SupervisorState::Running && last_state != SupervisorState::Running;
            last_state = state;
            self.update_snap(|s| s.link = link.clone());

            if self.watch_logs.load(Ordering::SeqCst) {
                let logs = match link {
                    Link::Online(_) => self.all_logs().await,
                    _ => Vec::new(),
                };
                if last_logs.as_ref() != Some(&logs) {
                    last_logs = Some(logs.clone());
                    self.update_snap(|s| s.logs = Arc::new(logs));
                }
            } else {
                last_logs = None;
            }

            if self.watch_tg.load(Ordering::SeqCst) {
                let tg = match self.connected().await {
                    Some(client) => Some(client.tgproxy_get_status().await),
                    None => None,
                };
                self.update_snap(|s| s.tg = tg);
            }

            if became_running && !self.probe_cycle_running() {
                let core = Arc::clone(&self);
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    if !core.probe_cycle_running() {
                        core.refresh_probes(false).await;
                    }
                });
            }

            tokio::select! {
                _ = tokio::time::sleep(POLL_FAST) => {}
                _ = self.wake.notified() => {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
            }
        }
    }

    /// Low-frequency upkeep the WebView frontend scheduled with timers:
    /// the daily smart-hosts refresh and a periodic light probe.
    async fn maintenance_loop(self: Arc<Self>) {
        tokio::time::sleep(Duration::from_secs(30)).await;
        let mut last_hosts: Option<Instant> = None;
        let mut last_update_check: Option<Instant> = None;
        loop {
            if self.quitting() {
                return;
            }
            if last_hosts.is_none_or(|t| t.elapsed() >= Duration::from_secs(6 * 3600)) {
                last_hosts = Some(Instant::now());
                crate::platform::smart_hosts::maybe_refresh_smart_hosts().await;
            }
            if last_update_check.is_none_or(|t| t.elapsed() >= Duration::from_secs(6 * 3600))
                && settings::load_settings().auto_update_enabled
            {
                last_update_check = Some(Instant::now());
                self.check_updates(false).await;
            }
            if self.snap.read().link.running() && !self.probe_cycle_running() {
                self.refresh_probes(false).await;
            }
            tokio::time::sleep(Duration::from_secs(300)).await;
        }
    }

    /// Full shutdown for the explicit Quit: stops the bridge and engine in
    /// the service, waits for the service to exit, sweeps leftovers and
    /// stops the WinDivert driver. Closing the window only hides it.
    pub async fn shutdown(&self) {
        self.quitting.store(true, Ordering::SeqCst);
        self.tune_cancel.store(true, Ordering::SeqCst);
        self.classifier_cancel.store(true, Ordering::SeqCst);
        let graceful = async {
            let client = match self.client.lock().await.clone() {
                Some(client) => Some(client),
                None => SvcClient::connect().await.ok().map(Arc::new),
            };
            if let Some(client) = client {
                let _ = client.shutdown().await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(4), graceful).await;

        let deadline = Instant::now() + Duration::from_secs(6);
        let mut gone = false;
        while Instant::now() < deadline {
            if !crate::svc_client::svc_is_alive().await {
                gone = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        if !gone {
            let _ = tokio::task::spawn_blocking(|| {
                crate::platform::process::kill_stray_svc_processes(None);
                crate::platform::process::kill_stray_winws2_processes(None);
            })
            .await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        crate::platform::process::cleanup_windivert_driver().await;
        let _ = tokio::task::spawn_blocking(|| {
            crate::platform::process::kill_stray_winws2_processes(None);
            crate::platform::process::kill_stray_svc_processes(None);
        })
        .await;
    }
}

// ----------------------------------------------------------------------
// Helpers
// ----------------------------------------------------------------------

/// Why the engine cannot start from this install, if its files are missing.
pub fn engine_files_problem() -> Option<String> {
    match crate::platform::process::resolve_binaries() {
        Ok(_) => None,
        Err(_) => {
            let dir = std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|p| p.display().to_string()))
                .unwrap_or_default();
            Some(format!(
                "Не найдены файлы движка (bin\\winws2.exe, WinDivert) рядом с программой в {dir}. Скачайте полный архив или однофайловую сборку из релиза."
            ))
        }
    }
}

pub fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Turns machine error codes from the service into text a user can act on.
pub fn humanize_error(error: String) -> String {
    if error.contains("ADMIN_REQUIRED") {
        ADMIN_TEXT.to_owned()
    } else if error.contains("zapret2-svc.exe not found") {
        "Не найден zapret2-svc.exe рядом с приложением. Переустановите программу.".to_owned()
    } else {
        error
    }
}

/// The address recorder answers in the service's own words; the common
/// cases are explained, the rest is shown as it is.
#[allow(dead_code)]
#[allow(dead_code)]
fn doh_error(error: String) -> String {
    if error.contains("bad command") {
        "Запущенная служба старой версии и не умеет DoH для сервисов. Закройте программу через «Выход» и запустите снова.".to_owned()
    } else {
        error
    }
}

fn recorder_error(error: String) -> String {
    if error.contains("bad command") {
        "Запущенная служба старой версии и не умеет записывать соединения. Закройте программу через «Выход» и запустите снова.".to_owned()
    } else if error.contains("already running") {
        "Запись уже идёт.".to_owned()
    } else if error.contains("administrator rights") {
        "Для записи соединений служба должна работать с правами администратора.".to_owned()
    } else if error.contains("Windows only") {
        "Запись соединений работает только в Windows.".to_owned()
    } else {
        format!("Запись соединений: {error}")
    }
}

pub(super) fn fatal_probe_error(error: Option<&str>) -> Option<String> {
    let error = error?;
    if error.contains("ADMIN_REQUIRED") {
        Some(ADMIN_TEXT.to_owned())
    } else if error.contains("SVC_UNREACHABLE") || error.contains("zapret2-svc.exe not found") {
        Some(humanize_error(error.to_owned()))
    } else {
        None
    }
}

fn strategy_names() -> Vec<(String, String)> {
    discover_strategies()
        .unwrap_or_default()
        .into_iter()
        .map(|s| (s.id, s.name))
        .collect()
}

pub(super) fn strategy_name(id: &str) -> Option<String> {
    strategy_names()
        .into_iter()
        .find(|(i, _)| i == id)
        .map(|(_, name)| name)
}

pub(super) fn score_of(status: ProbeStatus) -> u32 {
    match status {
        ProbeStatus::Operational => 2,
        ProbeStatus::Degraded => 1,
        _ => 0,
    }
}

fn yt_disc_score(result: &StrategyProbeResult) -> u32 {
    score_of(result.youtube_status) + score_of(result.discord_status)
}

fn yt_disc_report_score(report: &DiagnosticsReport) -> u32 {
    score_of(report.youtube.status) + score_of(report.discord.status)
}

fn degraded_services(report: &DiagnosticsReport) -> Vec<&'static str> {
    let bad = |s: ProbeStatus| matches!(s, ProbeStatus::Degraded | ProbeStatus::Blocked);
    let mut out = Vec::new();
    if bad(report.youtube.status) {
        out.push("YouTube");
    }
    if bad(report.discord.status) {
        out.push("Discord");
    }
    out
}

fn pick_watchdog_winner(results: &[StrategyProbeResult]) -> Option<StrategyProbeResult> {
    let mut usable: Vec<&StrategyProbeResult> = results
        .iter()
        .filter(|r| r.engine_running && yt_disc_score(r) > 0)
        .collect();
    usable.sort_by(|a, b| {
        yt_disc_score(b).cmp(&yt_disc_score(a)).then_with(|| {
            a.average_ping_ms
                .unwrap_or(u64::MAX)
                .cmp(&b.average_ping_ms.unwrap_or(u64::MAX))
        })
    });
    usable.first().map(|r| (*r).clone())
}

pub(super) fn probe_error(id: &str, name: &str, error: &str) -> StrategyProbeResult {
    StrategyProbeResult {
        strategy_id: id.to_owned(),
        strategy_name: name.to_owned(),
        youtube_status: ProbeStatus::Blocked,
        youtube_ms: None,
        discord_status: ProbeStatus::Blocked,
        discord_ms: None,
        voice_status: ProbeStatus::Blocked,
        voice_ms: None,
        score: 0,
        average_ping_ms: None,
        engine_running: false,
        error: Some(error.to_owned()),
        custom_status: None,
        custom_ms: None,
    }
}

pub(super) fn screen_error(id: &str, name: &str, error: &str) -> StrategyScreenResult {
    StrategyScreenResult {
        strategy_id: id.to_owned(),
        strategy_name: name.to_owned(),
        youtube_status: ProbeStatus::Blocked,
        youtube_ms: None,
        engine_running: false,
        error: Some(error.to_owned()),
        custom_status: None,
    }
}

/// Validates a classifier target. Known ids map to fixed endpoints; any
/// other input is a user domain or IP and gets the same SSRF guard as
/// custom probes before a single packet is sent.
async fn resolve_classifier_target(
    target: &str,
    target_name: Option<String>,
) -> Result<ClassifierTarget, String> {
    let known = |host: &str, name: &str, probe: SysProbe| ClassifierTarget {
        host: host.to_owned(),
        name: target_name.clone().unwrap_or_else(|| name.to_owned()),
        port: 443,
        literal_ip: None,
        sys_probe: Some(probe),
    };
    match target {
        "youtube" => return Ok(known("www.youtube.com", "YouTube", SysProbe::Youtube)),
        "discord" => return Ok(known("discord.com", "Discord", SysProbe::Discord)),
        "discord_voice" => {
            return Ok(known("discord.media", "Discord Voice", SysProbe::DiscordVoice))
        }
        "telegram" => return Ok(known("web.telegram.org", "Telegram", SysProbe::Telegram)),
        "twitter" => return Ok(known("x.com", "X (Twitter)", SysProbe::Twitter)),
        _ => {}
    }

    let clean = target.trim();
    if clean.is_empty() {
        return Err("Укажите домен для проверки".to_owned());
    }
    if clean.starts_with("http://") {
        return Err("HTTP запрещён для произвольных проверок — используйте HTTPS".to_owned());
    }
    let url = if clean.starts_with("https://") {
        clean.to_owned()
    } else {
        format!("https://{}", clean.split('/').next().unwrap_or(clean))
    };
    let parsed = match reqwest::Url::parse(&url) {
        Ok(u) if u.scheme() == "https" => u,
        _ => return Err("Некорректный адрес — разрешён только HTTPS".to_owned()),
    };
    let host = parsed.host_str().unwrap_or_default().to_owned();
    if host.is_empty() {
        return Err("Не указан хост цели".to_owned());
    }
    let port = parsed.port_or_known_default().unwrap_or(443);

    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        if !crate::engine::probes::is_public_ip(&ip) {
            return Err("Приватные и локальные IP запрещены для проверок".to_owned());
        }
        return Ok(ClassifierTarget {
            host: host.clone(),
            name: target_name.unwrap_or(host),
            port,
            literal_ip: Some(ip),
            sys_probe: None,
        });
    }

    let lower = host.to_lowercase();
    if lower == "localhost"
        || [".localhost", ".local", ".internal", ".invalid"]
            .iter()
            .any(|suffix| lower.ends_with(suffix))
    {
        return Err("Локальные хосты запрещены для проверок".to_owned());
    }
    if host.len() > 253 || host.split('.').any(|label| label.len() > 63) {
        return Err("Некорректное имя хоста цели".to_owned());
    }
    match tokio::time::timeout(
        Duration::from_millis(2000),
        tokio::net::lookup_host(format!("{host}:{port}")),
    )
    .await
    {
        Ok(Ok(addrs)) => {
            let mut any = false;
            for addr in addrs {
                any = true;
                if !crate::engine::probes::is_public_ip(&addr.ip()) {
                    return Err("Хост резолвится в приватный IP — проверка запрещена".to_owned());
                }
            }
            if !any {
                return Err("Хост не резолвится в IP-адреса".to_owned());
            }
        }
        _ => return Err("Ошибка DNS при проверке цели".to_owned()),
    }

    let sys_url = if port == 443 {
        format!("https://{host}/")
    } else {
        format!("https://{host}:{port}/")
    };
    Ok(ClassifierTarget {
        host: host.clone(),
        name: target_name.unwrap_or(host),
        port,
        literal_ip: None,
        sys_probe: Some(SysProbe::Custom { url: sys_url }),
    })
}

// ----------------------------------------------------------------------
// Self-update from GitHub releases
// ----------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UpdateStage {
    #[default]
    Idle,
    Checking,
    Downloading(u8),
    Installing,
}

#[derive(Clone, Debug, Default)]
pub struct UpdateView {
    pub info: Option<crate::platform::updater::UpdateInfo>,
    pub stage: UpdateStage,
    pub error: Option<String>,
}

impl UpdateView {
    pub fn available(&self) -> bool {
        self.info.as_ref().is_some_and(|i| i.update_available)
    }
}

/// Strips the updater's machine prefixes ("NETWORK: ...") for the UI.
fn humanize_update_error(error: String) -> String {
    if error.starts_with("NETWORK:") {
        return "Не удалось связаться с GitHub. Проверьте интернет или включите обход и попробуйте ещё раз.".to_owned();
    }
    match error.split_once(": ") {
        Some((code, rest)) if code.chars().all(|c| c.is_ascii_uppercase() || c == '_') => rest.to_owned(),
        _ => error,
    }
}

impl Core {
    pub fn update_view(&self) -> UpdateView {
        self.update.lock().clone()
    }

    /// Asks GitHub for the latest release. A background check only
    /// announces a new version; a manual one also reports errors.
    pub async fn check_updates(&self, manual: bool) {
        {
            let mut view = self.update.lock();
            if matches!(view.stage, UpdateStage::Downloading(_) | UpdateStage::Installing) {
                return;
            }
            view.stage = UpdateStage::Checking;
            view.error = None;
        }
        self.ctx.request_repaint();
        let result = crate::platform::updater::check_for_updates().await;
        let mut announce = None;
        {
            let mut view = self.update.lock();
            view.stage = UpdateStage::Idle;
            match result {
                Ok(info) => {
                    let was_known = view.info.as_ref().map(|i| i.latest_version.clone());
                    if info.update_available && was_known.as_deref() != Some(info.latest_version.as_str()) {
                        announce = Some(info.latest_version.clone());
                    }
                    view.info = Some(info);
                }
                Err(error) if manual => view.error = Some(humanize_update_error(error)),
                Err(_) => {}
            }
        }
        if let Some(version) = announce {
            self.notify(
                NoticeKind::Info,
                format!("Доступна новая версия {version}. Обновить можно в настройках."),
            );
        }
        self.ctx.request_repaint();
    }

    /// Stops the bypass, downloads the release zip (SHA256-checked) and
    /// hands over to the update helper, which swaps the install folder and
    /// starts the new version. On success this process exits.
    pub async fn install_update(&self) {
        let result = self.install_update_inner().await;
        let mut view = self.update.lock();
        view.stage = UpdateStage::Idle;
        if let Err(error) = result {
            view.error = Some(humanize_update_error(error));
        }
        drop(view);
        self.ctx.request_repaint();
    }

    async fn install_update_inner(&self) -> Result<(), String> {
        {
            let mut view = self.update.lock();
            view.error = None;
            view.stage = UpdateStage::Downloading(0);
        }
        if self.probe_cycle_running() {
            return Err("Сейчас идёт проверка или автоподбор. Дождитесь окончания.".to_owned());
        }
        let ctx = self.ctx.clone();
        let progress = |p: crate::platform::updater::UpdateProgress| {
            self.update.lock().stage = UpdateStage::Downloading(p.percent);
            ctx.request_repaint();
        };
        crate::platform::updater::download_update(progress).await?;

        self.update.lock().stage = UpdateStage::Installing;
        self.ctx.request_repaint();
        if self.read_link().await.state() != SupervisorState::Stopped {
            self.stop().await?;
            for _ in 0..40 {
                if self.read_link().await.state() == SupervisorState::Stopped {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        let state = self.read_link().await.state();
        let result = tokio::task::spawn_blocking(move || {
            crate::platform::updater::install_update(state, &[])
        })
        .await
        .map_err(|e| format!("Установка прервалась: {e}"))?;
        // install_update exits the process on success; reaching here means
        // it refused before touching anything.
        result
    }
}

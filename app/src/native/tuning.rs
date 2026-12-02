//! Strategy auto-tune and the config generator.
//!
//! Both cycles restart the engine on every candidate and measure real
//! services through it, so connections drop while they run; the state
//! the cycle found is restored at the end, also on cancel.
//!
//! Stability rules (results used to differ from run to run):
//! - candidates are ranked by a fixed priority (zapret2 first, zapret1
//!   only when enabled), never by a single noisy latency sample;
//! - finalists are measured in two rounds and keep the WORSE status of
//!   each service, so one lucky sample cannot win;
//! - latency only breaks ties in coarse 250 ms buckets.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::engine::probes::{ProbeMetric, ProbeStatus, StrategyProbeResult, StrategyScreenResult};
use crate::engine::SupervisorState;
use crate::platform::process::discover_strategies;
use crate::platform::settings;

use super::backend::{
    engine_files_problem, fatal_probe_error, probe_error, score_of, screen_error, strategy_name,
    Core, NoticeKind, BUSY_TEXT,
};

/// zapret2 (winws2) candidates in priority order: proven presets first,
/// the imported kinlay0 collection after them, the circular
/// orchestrators last.
pub const ZAPRET2_CANDIDATES: &[&str] = &[
    "zapret2-ru-ultimate",
    "yt4k",
    "discord-light",
    "tspu-max",
    "extsplit",
    "firstbyte",
    "syndata",
    "ipfrag",
    "kinlay0-double-fake",
    "kinlay0-double-fake-alt",
    "kinlay0-double-fake-alt2",
    "kinlay0-single-fake",
    "kinlay0-single-fake-alt",
    "kinlay0-hostfakesplit-ts",
    "kinlay0-hostfakesplit-ts-alt",
    "kinlay0-exp5",
    "kinlay0-exp",
    "kinlay0-alt14",
    "kinlay0-alt15",
    "kinlay0-alt16",
    "kinlay0-simple-fake-alt3",
    "kinlay0-simple-fake-alt4",
    "kinlay0-fake-tls-auto-alt4",
    "kinlay0-fake-tls-auto-alt5",
    "kinlay0-fake-tls-auto-alt6",
    "kinlay0-legacy10",
    "kinlay0-legacy11",
    "kinlay0-exp1",
    "kinlay0-exp2",
    "kinlay0-exp3",
    "kinlay0-exp4",
    "kinlay0-experimental-ts",
    "kinlay0-circular",
    "kinlay0-circular1",
];

/// zapret1 (winws, Flowseal) presets: only with the setting on.
pub const ZAPRET1_CANDIDATES: &[&str] = &[
    "flowseal-alt",
    "flowseal-alt11",
    "flowseal-fake-tls-auto",
    "flowseal-general",
];

const FINALIST_LIMIT: usize = 8;
const FINAL_ROUNDS: usize = 2;
const LATENCY_BUCKET_MS: u64 = 250;
/// The generator launches variants through this winws2 preset id with
/// replaced arguments, so the engine is always winws2.
const GENERATOR_CARRIER: &str = "zapret2-ru-ultimate";

/// Installed candidates in priority order for the current settings.
pub fn candidates() -> Vec<String> {
    let installed: Vec<String> = discover_strategies()
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.id)
        .collect();
    let include_z1 = settings::load_settings().autotune_include_zapret1;
    ZAPRET2_CANDIDATES
        .iter()
        .chain(ZAPRET1_CANDIDATES.iter().filter(|_| include_z1))
        .filter(|id| installed.iter().any(|i| i == *id))
        .map(|id| (*id).to_owned())
        .collect()
}

/// zapret1 = the Flowseal presets on the winws engine.
pub fn is_zapret1(id: &str) -> bool {
    ZAPRET1_CANDIDATES.contains(&id)
}

fn custom_target() -> Option<String> {
    let target = settings::load_settings().autotune_custom_target;
    let target = target.trim();
    (!target.is_empty()).then(|| target.to_owned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TuneKind {
    /// Pick the best of the installed strategies.
    #[default]
    Pick,
    /// Generate new zapret2 configs from desync building blocks.
    Generate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TunePhase {
    #[default]
    Screen,
    Final,
    Search,
    Verify,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Good,
    Bad,
}

#[derive(Clone, Debug)]
pub struct LogLine {
    pub secs: u64,
    pub level: LogLevel,
    pub text: String,
}

/// A generated config: what the UI saves as a custom profile.
#[derive(Clone, Debug)]
pub struct GeneratedConfig {
    pub id: String,
    pub label: String,
    pub args: Vec<String>,
}

/// Live state of an auto-tune or generator run, rendered by the dialog.
#[derive(Clone, Debug, Default)]
pub struct TuneState {
    pub open: bool,
    pub running: bool,
    pub kind: TuneKind,
    pub phase: TunePhase,
    pub index: usize,
    pub total: usize,
    pub current: String,
    pub screened: Vec<StrategyScreenResult>,
    pub results: Vec<StrategyProbeResult>,
    pub error: Option<String>,
    pub log: Vec<LogLine>,
    pub custom_target: Option<String>,
    pub generated: Vec<GeneratedConfig>,
    pub cancelled: bool,
    priority: HashMap<String, usize>,
    started: Option<Instant>,
}

impl TuneState {
    /// Maximum score of a full probe: 2 per service.
    pub fn max_score(&self) -> u32 {
        if self.custom_target.is_some() {
            8
        } else {
            6
        }
    }

    /// Results ranked best first: score, coarse latency, fixed priority.
    pub fn ranked(&self) -> Vec<StrategyProbeResult> {
        let mut sorted = self.results.clone();
        let priority = |id: &str| self.priority.get(id).copied().unwrap_or(usize::MAX);
        let bucket = |r: &StrategyProbeResult| r.average_ping_ms.map_or(u64::MAX, |ms| ms / LATENCY_BUCKET_MS);
        sorted.sort_by(|a, b| {
            b.engine_running
                .cmp(&a.engine_running)
                .then(b.score.cmp(&a.score))
                .then(bucket(a).cmp(&bucket(b)))
                .then(priority(&a.strategy_id).cmp(&priority(&b.strategy_id)))
        });
        sorted
    }

    pub fn winner(&self) -> Option<StrategyProbeResult> {
        self.ranked()
            .into_iter()
            .next()
            .filter(|r| r.score > 0 && r.engine_running && r.error.is_none())
    }

    /// Offer the block classifier only after an honest failure: something
    /// was really measured through a running engine and nothing won.
    pub fn offer_classifier(&self) -> bool {
        if self.running || self.kind != TuneKind::Pick || self.winner().is_some() {
            return false;
        }
        let measured = |running: bool, error: &Option<String>| running && error.is_none();
        if self.results.is_empty() {
            self.screened.iter().any(|r| measured(r.engine_running, &r.error))
        } else {
            self.results.iter().any(|r| measured(r.engine_running, &r.error))
        }
    }

    pub fn generated_args(&self, id: &str) -> Option<&GeneratedConfig> {
        self.generated.iter().find(|g| g.id == id)
    }
}

/// What to launch for one measurement.
pub(super) enum Launch {
    Strategy(String),
    Args(Vec<String>),
}

fn worse(a: ProbeStatus, b: ProbeStatus) -> ProbeStatus {
    if score_of(a) <= score_of(b) {
        a
    } else {
        b
    }
}

fn avg(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some((x + y) / 2),
        (x, None) => x,
        (None, y) => y,
    }
}

fn status_word(status: ProbeStatus) -> &'static str {
    match status {
        ProbeStatus::Operational => "работает",
        ProbeStatus::Degraded => "медленно",
        ProbeStatus::Blocked => "недоступен",
        ProbeStatus::Checking => "нет ответа",
    }
}

fn ok(status: ProbeStatus) -> bool {
    matches!(status, ProbeStatus::Operational | ProbeStatus::Degraded)
}

fn describe(r: &StrategyProbeResult, custom: Option<&str>, max: u32) -> String {
    if let Some(error) = &r.error {
        return format!("{}: {}", r.strategy_name, error);
    }
    let ms = |v: Option<u64>| v.map_or_else(String::new, |ms| format!(" {ms} мс"));
    let mut text = format!(
        "{}: YouTube {}{}, Discord {}{}, голос {}",
        r.strategy_name,
        status_word(r.youtube_status),
        ms(r.youtube_ms),
        status_word(r.discord_status),
        ms(r.discord_ms),
        status_word(r.voice_status),
    );
    if let (Some(name), Some(status)) = (custom, r.custom_status) {
        text.push_str(&format!(", {name} {}{}", status_word(status), ms(r.custom_ms)));
    }
    text.push_str(&format!(" — {}/{max}", r.score));
    text
}

impl Core {
    // ------------------------------------------------------------------
    // Shared state helpers
    // ------------------------------------------------------------------

    pub fn tune_state(&self) -> TuneState {
        self.tune.lock().clone()
    }

    pub fn set_tune_open(&self, open: bool) {
        self.tune.lock().open = open;
    }

    pub fn cancel_autotune(&self) {
        self.tune_cancel.store(true, Ordering::SeqCst);
        self.ctx.request_repaint();
    }

    fn tune_log(&self, level: LogLevel, text: impl Into<String>) {
        let mut tune = self.tune.lock();
        let secs = tune.started.map_or(0, |s| s.elapsed().as_secs());
        tune.log.push(LogLine {
            secs,
            level,
            text: text.into(),
        });
        if tune.log.len() > 400 {
            tune.log.remove(0);
        }
        drop(tune);
        self.ctx.request_repaint();
    }

    fn tune_progress(&self, phase: TunePhase, index: usize, total: usize, label: &str) {
        let mut tune = self.tune.lock();
        tune.phase = phase;
        tune.index = index;
        tune.total = total;
        tune.current = label.to_owned();
        drop(tune);
        self.ctx.request_repaint();
    }

    fn tune_cancelled(&self) -> bool {
        self.tune_cancel.load(Ordering::SeqCst) || self.quitting()
    }

    // ------------------------------------------------------------------
    // Measurements
    // ------------------------------------------------------------------

    /// Starts the engine and waits until it is Running (up to ~6 s), then
    /// lets WinDivert settle for a second before measuring.
    async fn launch_for_probe(&self, launch: &Launch) -> Result<bool, String> {
        match launch {
            Launch::Strategy(id) => self.start(Some(id.clone())).await?,
            Launch::Args(args) => {
                self.start_with_args(GENERATOR_CARRIER.to_owned(), args.clone())
                    .await?
            }
        }
        let mut running = false;
        for _ in 0..12 {
            if self.read_link().await.running() {
                running = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if running {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Ok(running)
    }

    /// A measurement counts only when the engine was up at both ends.
    async fn engine_held(&self, was_running: bool) -> (bool, Option<String>) {
        let still = self.read_link().await.running();
        let engine_running = was_running && still;
        let error = if engine_running {
            None
        } else if !was_running {
            Some("движок не запустился".to_owned())
        } else {
            Some("движок остановился во время проверки".to_owned())
        };
        (engine_running, error)
    }

    async fn probe_custom(&self, target: Option<&str>) -> Option<ProbeMetric> {
        match target {
            Some(target) => Some(self.diag.probe_custom(target).await),
            None => None,
        }
    }

    /// Cheap screen: YouTube (light) and the custom target.
    async fn screen(&self, id: &str, name: &str, launch: &Launch, custom: Option<&str>) -> StrategyScreenResult {
        let running = match self.launch_for_probe(launch).await {
            Ok(running) => running,
            Err(error) => return screen_error(id, name, &error),
        };
        let (yt, custom) = tokio::join!(self.diag.probe_youtube(), self.probe_custom(custom));
        let (engine_running, error) = self.engine_held(running).await;
        StrategyScreenResult {
            strategy_id: id.to_owned(),
            strategy_name: name.to_owned(),
            youtube_status: yt.status,
            youtube_ms: yt.latency_ms,
            engine_running,
            error,
            custom_status: custom.map(|m| m.status),
        }
    }

    /// One full measurement: YouTube (deep), Discord, voice, custom target.
    async fn probe_once(&self, id: &str, name: &str, launch: &Launch, custom: Option<&str>) -> StrategyProbeResult {
        let running = match self.launch_for_probe(launch).await {
            Ok(running) => running,
            Err(error) => return probe_error(id, name, &error),
        };
        let (yt, disc, voice, custom) = tokio::join!(
            self.diag.probe_youtube_deep(),
            self.diag.probe_discord(),
            self.diag.probe_discord_voice(),
            self.probe_custom(custom)
        );
        let custom_status = custom.as_ref().map(|m| m.status);
        let custom_ms = custom.as_ref().and_then(|m| m.latency_ms);
        let score = score_of(yt.status)
            + score_of(disc.status)
            + score_of(voice.status)
            + custom_status.map_or(0, score_of);
        let latencies: Vec<u64> = [yt.latency_ms, disc.latency_ms, voice.latency_ms, custom_ms]
            .into_iter()
            .flatten()
            .collect();
        let average_ping_ms =
            (!latencies.is_empty()).then(|| latencies.iter().sum::<u64>() / latencies.len() as u64);
        let (engine_running, error) = self.engine_held(running).await;
        StrategyProbeResult {
            strategy_id: id.to_owned(),
            strategy_name: name.to_owned(),
            youtube_status: yt.status,
            youtube_ms: yt.latency_ms,
            discord_status: disc.status,
            discord_ms: disc.latency_ms,
            voice_status: voice.status,
            voice_ms: voice.latency_ms,
            score,
            average_ping_ms,
            engine_running,
            error,
            custom_status,
            custom_ms,
        }
    }

    /// Several full rounds merged pessimistically: every service keeps its
    /// worse status, latencies are averaged, the engine must hold in all.
    async fn probe_rounds(
        &self,
        id: &str,
        name: &str,
        launch: &Launch,
        custom: Option<&str>,
        rounds: usize,
    ) -> StrategyProbeResult {
        let mut merged = self.probe_once(id, name, launch, custom).await;
        for _ in 1..rounds {
            if merged.error.is_some() || !merged.engine_running || merged.score == 0 || self.tune_cancelled() {
                break;
            }
            // Re-measure through the running engine; a restart is not
            // needed for the same arguments.
            tokio::time::sleep(Duration::from_millis(800)).await;
            let again = self.measure_running(id, name, custom).await;
            merged = merge(merged, again);
        }
        merged
    }

    /// Measures through the engine that is already running.
    async fn measure_running(&self, id: &str, name: &str, custom: Option<&str>) -> StrategyProbeResult {
        let was = self.read_link().await.running();
        let (yt, disc, voice, custom) = tokio::join!(
            self.diag.probe_youtube_deep(),
            self.diag.probe_discord(),
            self.diag.probe_discord_voice(),
            self.probe_custom(custom)
        );
        let custom_status = custom.as_ref().map(|m| m.status);
        let custom_ms = custom.as_ref().and_then(|m| m.latency_ms);
        let score = score_of(yt.status)
            + score_of(disc.status)
            + score_of(voice.status)
            + custom_status.map_or(0, score_of);
        let (engine_running, error) = self.engine_held(was).await;
        StrategyProbeResult {
            strategy_id: id.to_owned(),
            strategy_name: name.to_owned(),
            youtube_status: yt.status,
            youtube_ms: yt.latency_ms,
            discord_status: disc.status,
            discord_ms: disc.latency_ms,
            voice_status: voice.status,
            voice_ms: voice.latency_ms,
            score,
            average_ping_ms: None,
            engine_running,
            error,
            custom_status,
            custom_ms,
        }
    }

    /// Full single-round probe of an installed strategy (the watchdog).
    pub(super) async fn probe_strategy(&self, strategy_id: &str) -> StrategyProbeResult {
        let Some(name) = strategy_name(strategy_id) else {
            return probe_error(strategy_id, strategy_id, &format!("Стратегия {strategy_id} не найдена"));
        };
        self.probe_once(strategy_id, &name, &Launch::Strategy(strategy_id.to_owned()), None)
            .await
    }

    // ------------------------------------------------------------------
    // Cycle bookkeeping
    // ------------------------------------------------------------------

    /// Waits out Starting/Stopping (up to ~5 s) and returns the state the
    /// cycle has to restore, or None when the engine is stuck mid-change.
    pub(super) async fn cycle_origin(&self) -> Option<(bool, Option<String>, bool)> {
        let mut link = self.read_link().await;
        for _ in 0..10 {
            if !matches!(link.state(), SupervisorState::Starting | SupervisorState::Stopping) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            link = self.read_link().await;
        }
        if matches!(link.state(), SupervisorState::Starting | SupervisorState::Stopping) {
            return None;
        }
        let custom_args = link.status().is_some_and(|s| s.active_custom_args);
        Some((
            link.running(),
            link.active_strategy().map(str::to_owned),
            custom_args,
        ))
    }

    /// Puts the engine back the way a cycle found it, without overriding
    /// what the user did by hand meanwhile. False when the original
    /// strategy could not be started again.
    pub(super) async fn restore_after_cycle(
        &self,
        was_running: bool,
        original: Option<String>,
        last_started: Option<String>,
        generated: bool,
    ) -> bool {
        let link = self.read_link().await;
        let state = link.state();
        let current = link.active_strategy().map(str::to_owned);
        let ours = if generated {
            link.status().is_some_and(|s| s.active_custom_args)
        } else {
            current == last_started
        };
        if was_running {
            let Some(original) = original else {
                return true;
            };
            let on_original = !generated && current.as_deref() == Some(original.as_str());
            if state == SupervisorState::Running && ours && !on_original {
                for attempt in 0..2 {
                    if self.start(Some(original.clone())).await.is_ok() {
                        return true;
                    }
                    if attempt == 0 {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                }
                return false;
            }
        } else if state == SupervisorState::Running && ours {
            let _ = self.stop().await;
            let _ = settings::update_settings(|s| s.last_strategy_id = original);
        } else if matches!(state, SupervisorState::Stopped | SupervisorState::Stopping) {
            let _ = settings::update_settings(|s| s.last_strategy_id = original);
        }
        true
    }

    fn begin_cycle(self: &Arc<Self>, kind: TuneKind) -> bool {
        if self.tune.lock().running {
            self.set_tune_open(true);
            return false;
        }
        if self.probe_cycle.swap(true, Ordering::SeqCst) {
            self.notify(NoticeKind::Error, BUSY_TEXT);
            return false;
        }
        self.tune_cancel.store(false, Ordering::SeqCst);
        *self.tune.lock() = TuneState {
            open: true,
            running: true,
            kind,
            custom_target: custom_target(),
            started: Some(Instant::now()),
            ..TuneState::default()
        };
        true
    }

    fn end_cycle(&self) {
        let cancelled = self.tune_cancel.load(Ordering::SeqCst);
        {
            let mut tune = self.tune.lock();
            tune.running = false;
            tune.cancelled = cancelled;
        }
        self.probe_cycle.store(false, Ordering::SeqCst);
        self.ctx.request_repaint();
    }

    // ------------------------------------------------------------------
    // Auto-tune: pick the best installed strategy
    // ------------------------------------------------------------------

    pub fn start_autotune(self: &Arc<Self>, handle: &tokio::runtime::Handle) {
        if !self.begin_cycle(TuneKind::Pick) {
            return;
        }
        let core = Arc::clone(self);
        handle.spawn(async move {
            core.run_autotune().await;
            core.end_cycle();
        });
    }

    async fn run_autotune(&self) {
        if let Some(problem) = engine_files_problem() {
            self.tune.lock().error = Some(problem);
            return;
        }
        let Some((was_running, original, _)) = self.cycle_origin().await else {
            self.tune.lock().error = Some(BUSY_TEXT.to_owned());
            return;
        };
        let list = candidates();
        let custom = custom_target();
        {
            let mut tune = self.tune.lock();
            tune.priority = list.iter().enumerate().map(|(i, id)| (id.clone(), i)).collect();
        }
        let z1 = list.iter().filter(|id| is_zapret1(id)).count();
        self.tune_log(
            LogLevel::Info,
            format!(
                "Кандидатов: {} (zapret2: {}, zapret1: {}){}",
                list.len(),
                list.len() - z1,
                z1,
                custom
                    .as_deref()
                    .map_or_else(String::new, |c| format!(". Свой сайт: {c}"))
            ),
        );
        if list.is_empty() {
            self.tune.lock().error = Some("Нет установленных стратегий для проверки".to_owned());
            return;
        }

        let names: HashMap<String, String> = discover_strategies()
            .unwrap_or_default()
            .into_iter()
            .map(|s| (s.id, s.name))
            .collect();
        let name_of = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.to_owned());
        let mut last_started = None;
        let mut aborted = false;

        self.tune_log(LogLevel::Info, "Шаг 1: быстрая проверка YouTube на каждой стратегии");
        for (i, id) in list.iter().enumerate() {
            if self.tune_cancelled() {
                break;
            }
            let name = name_of(id);
            self.tune_progress(TunePhase::Screen, i + 1, list.len(), &name);
            last_started = Some(id.clone());
            let res = self
                .screen(id, &name, &Launch::Strategy(id.clone()), custom.as_deref())
                .await;
            let fatal = fatal_probe_error(res.error.as_deref());
            let viable = viable(&res);
            let line = match &res.error {
                Some(error) => format!("{name}: {error}"),
                None => {
                    let ms = res.youtube_ms.map_or_else(String::new, |ms| format!(" {ms} мс"));
                    let custom_part = match (&custom, res.custom_status) {
                        (Some(c), Some(s)) => format!(", {c} {}", status_word(s)),
                        _ => String::new(),
                    };
                    format!("{name}: YouTube {}{ms}{custom_part}", status_word(res.youtube_status))
                }
            };
            self.tune_log(if viable { LogLevel::Good } else { LogLevel::Bad }, line);
            self.tune.lock().screened.push(res);
            if let Some(message) = fatal {
                self.tune.lock().error = Some(message);
                aborted = true;
                break;
            }
        }

        // Finalists in fixed priority order: a noisy latency sample must
        // not reshuffle who gets the precise check.
        let finalists: Vec<String> = if aborted || self.tune_cancelled() {
            Vec::new()
        } else {
            let screened = self.tune.lock().screened.clone();
            list.iter()
                .filter(|id| screened.iter().any(|r| &r.strategy_id == *id && viable(r)))
                .take(FINALIST_LIMIT)
                .cloned()
                .collect()
        };
        if !aborted && !self.tune_cancelled() {
            if finalists.is_empty() {
                self.tune_log(LogLevel::Bad, "Ни одна стратегия не прошла быструю проверку");
            } else {
                self.tune_log(
                    LogLevel::Info,
                    format!("Шаг 2: точная проверка {} лучших, по {FINAL_ROUNDS} замера", finalists.len()),
                );
            }
        }
        let max = if custom.is_some() { 8 } else { 6 };
        for (i, id) in finalists.iter().enumerate() {
            if self.tune_cancelled() {
                break;
            }
            let name = name_of(id);
            self.tune_progress(TunePhase::Final, i + 1, finalists.len(), &name);
            last_started = Some(id.clone());
            let res = self
                .probe_rounds(id, &name, &Launch::Strategy(id.clone()), custom.as_deref(), FINAL_ROUNDS)
                .await;
            let fatal = fatal_probe_error(res.error.as_deref());
            let perfect = res.score == max && res.engine_running;
            self.tune_log(
                if perfect {
                    LogLevel::Good
                } else if res.score > 0 && res.engine_running {
                    LogLevel::Info
                } else {
                    LogLevel::Bad
                },
                describe(&res, custom.as_deref(), max),
            );
            self.tune.lock().results.push(res);
            if let Some(message) = fatal {
                self.tune.lock().error = Some(message);
                break;
            }
            if perfect && self.tune_fast.load(Ordering::SeqCst) {
                self.tune_log(LogLevel::Good, "Идеальный результат — дальше не проверяем");
                break;
            }
        }

        if self.tune_cancelled() {
            self.tune_log(LogLevel::Info, "Проверка отменена");
        }
        if last_started.is_some() {
            self.tune_log(LogLevel::Info, "Возвращаем исходное состояние обхода");
            if !self.restore_after_cycle(was_running, original, last_started, false).await {
                self.notify(NoticeKind::Error, "Не удалось вернуть исходную стратегию после автоподбора");
            }
        }
        let winner = self.tune.lock().winner();
        match winner {
            Some(w) => self.tune_log(LogLevel::Good, format!("Лучшая: {} ({}/{max})", w.strategy_name, w.score)),
            None if !self.tune_cancelled() => self.tune_log(LogLevel::Bad, "Подходящей стратегии не нашлось"),
            None => {}
        }
    }

    // ------------------------------------------------------------------
    // Config generator
    // ------------------------------------------------------------------

    pub fn start_generator(self: &Arc<Self>, handle: &tokio::runtime::Handle) {
        if !self.begin_cycle(TuneKind::Generate) {
            return;
        }
        let core = Arc::clone(self);
        handle.spawn(async move {
            core.run_generator().await;
            core.end_cycle();
        });
    }

    async fn run_generator(&self) {
        if let Some(problem) = engine_files_problem() {
            self.tune.lock().error = Some(problem);
            return;
        }
        let binaries = match crate::platform::process::resolve_binaries() {
            Ok(b) => b,
            Err(error) => {
                self.tune.lock().error = Some(error.to_string());
                return;
            }
        };
        let lists_dir = binaries
            .lists_dir
            .clone()
            .unwrap_or_else(|| binaries.bin_dir.join("../lists"));
        let Some((was_running, original, _)) = self.cycle_origin().await else {
            self.tune.lock().error = Some(BUSY_TEXT.to_owned());
            return;
        };
        let custom = custom_target();
        let max = if custom.is_some() { 8 } else { 6 };
        let mut tested: Vec<Variant> = Vec::new();
        let mut started_any = false;

        // Stage 1: every technique with the default fooling and repeats.
        let stage1: Vec<Variant> = Technique::ALL
            .iter()
            .map(|t| Variant {
                technique: *t,
                fooling: Fooling::ALL[0],
                repeats: 6,
            })
            .collect();
        self.tune_log(
            LogLevel::Info,
            format!(
                "Шаг 1: {} техник обхода с обманом по TCP timestamp{}",
                stage1.len(),
                custom.as_deref().map_or_else(String::new, |c| format!(". Свой сайт: {c}"))
            ),
        );
        let total_estimate = stage1.len() + 6 + 1;
        for v in stage1 {
            if self.tune_cancelled() {
                break;
            }
            started_any = true;
            self.test_variant(&v, tested.len() + 1, total_estimate, &binaries.bin_dir, &lists_dir, custom.as_deref(), max)
                .await;
            tested.push(v);
        }

        // Stage 2: the two best techniques with the other fooling methods.
        let best_techniques: Vec<Technique> = {
            let ranked = self.tune.lock().ranked();
            let mut picked: Vec<Technique> = Vec::new();
            for r in ranked.iter().filter(|r| r.score > 0 && r.engine_running) {
                if let Some(v) = tested.iter().find(|v| v.id() == r.strategy_id) {
                    if !picked.contains(&v.technique) {
                        picked.push(v.technique);
                    }
                }
                if picked.len() == 2 {
                    break;
                }
            }
            picked
        };
        if !self.tune_cancelled() && !best_techniques.is_empty() {
            self.tune_log(LogLevel::Info, "Шаг 2: другие способы обмана DPI для лучших техник");
            for technique in &best_techniques {
                for fooling in &Fooling::ALL[1..] {
                    if self.tune_cancelled() {
                        break;
                    }
                    let v = Variant {
                        technique: *technique,
                        fooling: *fooling,
                        repeats: 6,
                    };
                    self.test_variant(&v, tested.len() + 1, total_estimate, &binaries.bin_dir, &lists_dir, custom.as_deref(), max)
                        .await;
                    tested.push(v);
                }
            }
        }

        // Stage 3: the best variant with more fake repeats.
        let best = self.tune.lock().winner();
        if let (false, Some(best)) = (self.tune_cancelled(), best) {
            if let Some(v) = tested.iter().find(|v| v.id() == best.strategy_id).copied() {
                if best.score < max {
                    self.tune_log(LogLevel::Info, "Шаг 3: лучший вариант с большим числом фейков");
                    let v = Variant { repeats: 11, ..v };
                    self.test_variant(&v, tested.len() + 1, total_estimate, &binaries.bin_dir, &lists_dir, custom.as_deref(), max)
                        .await;
                    tested.push(v);
                }
            }
        }

        // Verify: the top three get a second round, merged pessimistically.
        if !self.tune_cancelled() {
            let top: Vec<StrategyProbeResult> = self
                .tune
                .lock()
                .ranked()
                .into_iter()
                .filter(|r| r.score > 0 && r.engine_running)
                .take(3)
                .collect();
            if !top.is_empty() {
                self.tune_log(LogLevel::Info, "Проверка: второй замер лучших вариантов");
            }
            for (i, first) in top.iter().enumerate() {
                if self.tune_cancelled() {
                    break;
                }
                let Some(args) = self
                    .tune
                    .lock()
                    .generated_args(&first.strategy_id)
                    .map(|g| g.args.clone())
                else {
                    continue;
                };
                self.tune_progress(TunePhase::Verify, i + 1, top.len(), &first.strategy_name);
                let again = self
                    .probe_once(&first.strategy_id, &first.strategy_name, &Launch::Args(args), custom.as_deref())
                    .await;
                let merged = merge(first.clone(), again);
                self.tune_log(LogLevel::Info, describe(&merged, custom.as_deref(), max));
                let mut tune = self.tune.lock();
                if let Some(slot) = tune.results.iter_mut().find(|r| r.strategy_id == merged.strategy_id) {
                    *slot = merged;
                }
            }
        }

        if self.tune_cancelled() {
            self.tune_log(LogLevel::Info, "Подбор отменён");
        }
        if started_any {
            self.tune_log(LogLevel::Info, "Возвращаем исходное состояние обхода");
            if !self.restore_after_cycle(was_running, original, None, true).await {
                self.notify(NoticeKind::Error, "Не удалось вернуть исходную стратегию после подбора");
            }
        }
        let winner = self.tune.lock().winner();
        match winner {
            Some(w) => self.tune_log(
                LogLevel::Good,
                format!("Лучший конфиг: {} ({}/{max}). Сохраните его кнопкой ниже.", w.strategy_name, w.score),
            ),
            None if !self.tune_cancelled() => {
                self.tune_log(LogLevel::Bad, "Рабочего конфига не нашлось")
            }
            None => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn test_variant(
        &self,
        v: &Variant,
        index: usize,
        total: usize,
        bin_dir: &Path,
        lists_dir: &Path,
        custom: Option<&str>,
        max: u32,
    ) {
        let label = v.label();
        let args = v.build_args(bin_dir, lists_dir);
        let id = v.id();
        {
            let mut tune = self.tune.lock();
            let order = tune.priority.len();
            tune.priority.insert(id.clone(), order);
            tune.generated.push(GeneratedConfig {
                id: id.clone(),
                label: label.clone(),
                args: args.clone(),
            });
        }
        self.tune_progress(TunePhase::Search, index, total.max(index), &label);
        let res = self.probe_once(&id, &label, &Launch::Args(args), custom).await;
        let level = if res.score == max && res.engine_running {
            LogLevel::Good
        } else if res.score > 0 && res.engine_running {
            LogLevel::Info
        } else {
            LogLevel::Bad
        };
        self.tune_log(level, describe(&res, custom, max));
        self.tune.lock().results.push(res);
    }
}

fn viable(r: &StrategyScreenResult) -> bool {
    r.engine_running && r.error.is_none() && ok(r.youtube_status) && r.custom_status.is_none_or(ok)
}

fn merge(a: StrategyProbeResult, b: StrategyProbeResult) -> StrategyProbeResult {
    let youtube_status = worse(a.youtube_status, b.youtube_status);
    let discord_status = worse(a.discord_status, b.discord_status);
    let voice_status = worse(a.voice_status, b.voice_status);
    let custom_status = match (a.custom_status, b.custom_status) {
        (Some(x), Some(y)) => Some(worse(x, y)),
        (x, y) => x.or(y),
    };
    let youtube_ms = avg(a.youtube_ms, b.youtube_ms);
    let discord_ms = avg(a.discord_ms, b.discord_ms);
    let voice_ms = avg(a.voice_ms, b.voice_ms);
    let custom_ms = avg(a.custom_ms, b.custom_ms);
    let score = score_of(youtube_status)
        + score_of(discord_status)
        + score_of(voice_status)
        + custom_status.map_or(0, score_of);
    let latencies: Vec<u64> = [youtube_ms, discord_ms, voice_ms, custom_ms]
        .into_iter()
        .flatten()
        .collect();
    StrategyProbeResult {
        strategy_id: a.strategy_id,
        strategy_name: a.strategy_name,
        youtube_status,
        youtube_ms,
        discord_status,
        discord_ms,
        voice_status,
        voice_ms,
        score,
        average_ping_ms: (!latencies.is_empty()).then(|| latencies.iter().sum::<u64>() / latencies.len() as u64),
        engine_running: a.engine_running && b.engine_running,
        error: a.error.or(b.error),
        custom_status,
        custom_ms,
    }
}

// ----------------------------------------------------------------------
// Generated configs
// ----------------------------------------------------------------------

/// How the real ClientHello is cut after the fake packets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Technique {
    SplitSeqovl,
    Split,
    Disorder,
    FakedSplit,
    FakedDisorder,
    HostFakeSplit,
}

impl Technique {
    const ALL: [Technique; 6] = [
        Technique::SplitSeqovl,
        Technique::Split,
        Technique::Disorder,
        Technique::FakedSplit,
        Technique::FakedDisorder,
        Technique::HostFakeSplit,
    ];

    fn key(self) -> &'static str {
        match self {
            Technique::SplitSeqovl => "seqovl",
            Technique::Split => "split",
            Technique::Disorder => "disorder",
            Technique::FakedSplit => "fakedsplit",
            Technique::FakedDisorder => "fakeddisorder",
            Technique::HostFakeSplit => "hostfakesplit",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Technique::SplitSeqovl => "multisplit + seqovl",
            Technique::Split => "multisplit",
            Technique::Disorder => "multidisorder",
            Technique::FakedSplit => "fakedsplit",
            Technique::FakedDisorder => "fakeddisorder",
            Technique::HostFakeSplit => "hostfakesplit",
        }
    }

    /// The `--lua-desync` that cuts the real packet. `blob` is the fake
    /// payload, `seqovl` the overlap that suits the target group.
    fn cut(self, blob: &str, seqovl: u32, fool: &str) -> String {
        match self {
            Technique::SplitSeqovl => {
                format!("--lua-desync=multisplit:pos=2:seqovl={seqovl}:seqovl_pattern={blob}")
            }
            Technique::Split => "--lua-desync=multisplit:pos=2".to_owned(),
            Technique::Disorder => "--lua-desync=multidisorder:pos=2,midsld".to_owned(),
            Technique::FakedSplit => format!("--lua-desync=fakedsplit:pos=1:{fool}"),
            Technique::FakedDisorder => format!("--lua-desync=fakeddisorder:pos=1:{fool}"),
            Technique::HostFakeSplit => format!("--lua-desync=hostfakesplit:midhost=midsld:{fool}"),
        }
    }
}

/// How the fake packets are made invisible to the real server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fooling {
    Timestamp,
    Md5,
    BadSum,
    AutoTtl,
}

impl Fooling {
    const ALL: [Fooling; 4] = [Fooling::Timestamp, Fooling::Md5, Fooling::BadSum, Fooling::AutoTtl];

    fn arg(self) -> &'static str {
        match self {
            Fooling::Timestamp => "tcp_ts=-600000",
            Fooling::Md5 => "tcp_md5",
            Fooling::BadSum => "badsum",
            Fooling::AutoTtl => "ip_autottl=-2,3-20",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Fooling::Timestamp => "ts",
            Fooling::Md5 => "md5",
            Fooling::BadSum => "badsum",
            Fooling::AutoTtl => "ttl",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Fooling::Timestamp => "timestamp",
            Fooling::Md5 => "md5",
            Fooling::BadSum => "badsum",
            Fooling::AutoTtl => "autottl",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Variant {
    technique: Technique,
    fooling: Fooling,
    repeats: u32,
}

impl Variant {
    fn id(&self) -> String {
        format!("gen-{}-{}-r{}", self.technique.key(), self.fooling.key(), self.repeats)
    }

    fn label(&self) -> String {
        format!(
            "{} · {} · фейков {}",
            self.technique.label(),
            self.fooling.label(),
            self.repeats
        )
    }

    /// Full winws2 command line in the layout of zapret2 РФ Ultimate:
    /// fixed QUIC and Discord voice sections, and the generated TCP chain
    /// for YouTube, Discord, blocked sites and the IP-set fallback.
    fn build_args(&self, bin_dir: &Path, lists_dir: &Path) -> Vec<String> {
        let l = |file: &str| {
            if bin_dir.join("lists").join(file).is_file() {
                format!("lists/{file}")
            } else {
                lists_dir.join(file).to_string_lossy().replace('\\', "/")
            }
        };
        let fool = self.fooling.arg();
        let r = self.repeats;
        let chain = |blob: &str, seqovl: u32| {
            vec![
                format!("--lua-desync=fake:blob={blob}:repeats={r}:{fool}"),
                self.technique.cut(blob, seqovl, fool),
            ]
        };
        let mut args: Vec<String> = vec![
            "--wf-tcp-out=80,443,2053,2083,2087,2096,8443".into(),
            "--wf-udp-out=443,19294-19344,50000-65535".into(),
            "--lua-init=@zapret-lib.lua".into(),
            "--lua-init=@zapret-antidpi.lua".into(),
            "--blob=quic_google:@quic_initial_www_google_com.bin".into(),
            "--blob=discord_udp:@ACTIVE_DISCORD_UDP.bin".into(),
            "--blob=tls_google:@tls_clienthello_www_google_com.bin".into(),
            "--blob=tls_max_ru:@tls_clienthello_max_ru.bin".into(),
            // YouTube QUIC
            "--new=quic_youtube".into(),
            "--filter-udp=443".into(),
            format!("--hostlist={}", l("list-general.txt")),
            format!("--hostlist={}", l("list-general-user.txt")),
            format!("--hostlist-exclude={}", l("list-exclude.txt")),
            "--payload=quic_initial".into(),
            "--lua-desync=fake:blob=quic_google:repeats=11".into(),
            // Discord voice
            "--new=discord_voice".into(),
            "--filter-udp=19294-19344,50000-65535".into(),
            "--payload=all".into(),
            "--out-range=n1-n4".into(),
            "--lua-desync=fake:blob=discord_udp:repeats=6".into(),
            // Discord TCP
            "--new=discord_media".into(),
            "--filter-tcp=443,2053,2083,2087,2096,8443".into(),
            format!(
                "--hostlist-domains={}",
                crate::engine::supervisor::Supervisor::DISCORD_MEDIA_DOMAINS
            ),
            "--payload=tls_client_hello".into(),
            "--out-range=n1-n4".into(),
        ];
        args.extend(chain("tls_google", 681));
        args.extend([
            "--new=youtube".into(),
            "--filter-tcp=443".into(),
            format!("--hostlist={}", l("list-google.txt")),
            "--payload=tls_client_hello".into(),
            "--out-range=n1-n4".into(),
        ]);
        args.extend(chain("tls_google", 681));
        args.extend([
            "--new=general_https".into(),
            "--filter-tcp=443".into(),
            format!("--hostlist={}", l("list-general.txt")),
            format!("--hostlist={}", l("list-general-user.txt")),
            format!("--hostlist-exclude={}", l("list-exclude.txt")),
            "--payload=tls_client_hello".into(),
            "--out-range=n1-n4".into(),
        ]);
        args.extend(chain("tls_max_ru", 664));
        args.extend([
            "--new=ipset_fallback".into(),
            "--filter-tcp=443,8443".into(),
            format!("--ipset={}", l("ipset-all.txt")),
            format!("--hostlist-exclude={}", l("list-exclude.txt")),
            "--payload=tls_client_hello".into(),
            "--out-range=n1-n4".into(),
        ]);
        args.extend(chain("tls_max_ru", 664));
        args
    }
}

impl Core {
    /// Screenshot tour only: fills the auto-tune window with sample data
    /// so its layout can be reviewed without touching the engine.
    pub fn show_demo_tune(&self) {
        let sample = |id: &str, name: &str, yt: ProbeStatus, disc: ProbeStatus, score: u32, ms: u64| StrategyProbeResult {
            strategy_id: id.to_owned(),
            strategy_name: name.to_owned(),
            youtube_status: yt,
            youtube_ms: Some(ms),
            discord_status: disc,
            discord_ms: Some(ms + 40),
            voice_status: ProbeStatus::Operational,
            voice_ms: Some(ms + 10),
            score,
            average_ping_ms: Some(ms + 20),
            engine_running: true,
            error: None,
            custom_status: None,
            custom_ms: None,
        };
        let mut state = TuneState {
            open: true,
            kind: TuneKind::Pick,
            results: vec![
                sample("zapret2-ru-ultimate", "zapret2 РФ Ultimate (пример)", ProbeStatus::Operational, ProbeStatus::Operational, 6, 140),
                sample("tspu-max", "tspu-max (пример)", ProbeStatus::Operational, ProbeStatus::Degraded, 5, 210),
                sample("flowseal-alt", "Flowseal ALT (пример)", ProbeStatus::Degraded, ProbeStatus::Operational, 5, 180),
            ],
            ..TuneState::default()
        };
        let lines = [
            (LogLevel::Info, "Кандидатов: 38 (zapret2: 34, zapret1: 4)"),
            (LogLevel::Info, "Шаг 1: быстрая проверка YouTube на каждой стратегии"),
            (LogLevel::Good, "zapret2 РФ Ultimate: YouTube работает 132 мс"),
            (LogLevel::Bad, "yt4k: YouTube недоступен"),
            (LogLevel::Good, "tspu-max: YouTube работает 205 мс"),
            (LogLevel::Info, "Шаг 2: точная проверка 8 лучших, по 2 замера"),
            (LogLevel::Good, "zapret2 РФ Ultimate: YouTube работает 140 мс, Discord работает 180 мс, голос работает — 6/6"),
            (LogLevel::Good, "Лучшая: zapret2 РФ Ultimate (6/6)"),
        ];
        for (i, (level, text)) in lines.iter().enumerate() {
            state.log.push(LogLine {
                secs: i as u64 * 9,
                level: *level,
                text: (*text).to_owned(),
            });
        }
        *self.tune.lock() = state;
    }
}

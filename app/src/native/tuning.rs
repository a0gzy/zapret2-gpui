//! Strategy auto-tune and the config generator.
//!
//! The generator takes its candidates from [`super::strategy_grid`] (the
//! blockcheck2 parameter lists) and goes through the same two steps as
//! auto-tune: a quick check of every chain, then the precise check of the
//! best ones.
//!
//! Both cycles restart the engine on every candidate and measure real
//! services through it, so connections drop while they run; the state
//! the cycle found is restored at the end, also on cancel.
//!
//! Every measurement opens its own connections (see
//! `DiagnosticsService::probe_client`): a reused one would report the
//! candidate it was opened under, not the one being measured.
//!
//! Stability rules (results used to differ from run to run):
//! - candidates are ranked by a fixed priority (zapret2 first, zapret1
//!   only when enabled), never by a single noisy latency sample;
//! - finalists are measured in two rounds and keep the WORSE status of
//!   each service, so one lucky sample cannot win;
//! - latency only breaks ties in coarse 250 ms buckets.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::engine::probes::{ProbeMetric, ProbeStatus, StrategyProbeResult, StrategyScreenResult};
use crate::engine::SupervisorState;
use crate::platform::process::discover_strategies;
use crate::platform::settings;

use super::backend::{
    engine_files_problem, fatal_probe_error, now_epoch, probe_error, score_of, screen_error,
    strategy_name, Core, NoticeKind, BUSY_TEXT,
};
use super::strategy_grid::History;
use super::site_groups::SiteGroups;
use super::strategy_mix::{self, Recipe, Slot};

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
/// A site that opens without any bypass: tells "no internet" apart from
/// "this chain does not work" before results go into the history.
const BASELINE_TARGET: &str = "ya.ru";

/// Installed candidates in priority order for the current settings.
pub fn candidates() -> Vec<String> {
    let installed: Vec<String> = discover_strategies()
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.id)
        .collect();
    let include_z1 = settings::load_settings().autotune_include_zapret1;
    // The Flowseal zapret2 collection goes right after the proven
    // presets, before kinlay0: it is the most used set of the two.
    let flowseal: Vec<String> = crate::engine::flowseal2::catalog()
        .into_iter()
        .filter(|s| s.parsed.is_ok())
        .map(|s| s.id)
        .collect();
    let mut out: Vec<String> = Vec::new();
    for id in ZAPRET2_CANDIDATES
        .iter()
        .chain(ZAPRET1_CANDIDATES.iter().filter(|_| include_z1))
        .filter(|id| installed.iter().any(|i| i == *id))
    {
        if id.starts_with("kinlay0-") && !out.iter().any(|o| o.starts_with(crate::engine::flowseal2::ID_PREFIX)) {
            out.extend(flowseal.iter().filter(|f| installed.contains(f)).cloned());
        }
        out.push((*id).to_owned());
    }
    if !out.iter().any(|o| o.starts_with(crate::engine::flowseal2::ID_PREFIX)) {
        out.extend(flowseal.iter().filter(|f| installed.contains(f)).cloned());
    }
    out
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
    /// The run skips the quick screen: every variant gets the precise
    /// check straight away.
    pub deep: bool,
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

    /// True between a cancel request and the end of the run.
    pub fn tune_cancel_requested(&self) -> bool {
        self.tune_cancel.load(Ordering::SeqCst)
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
    pub(super) async fn launch_for_probe(&self, launch: &Launch) -> Result<bool, String> {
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
            deep: self.tune_deep.load(Ordering::SeqCst),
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
        // With the precise check for everyone there is no screen: every
        // strategy is a finalist.
        let deep = self.tune.lock().deep;

        if deep {
            self.tune_log(
                LogLevel::Info,
                format!("Точная проверка каждой стратегии, по {FINAL_ROUNDS} замера, без быстрого отсева"),
            );
        } else {
            self.tune_log(LogLevel::Info, "Шаг 1: быстрая проверка YouTube на каждой стратегии");
        }
        for (i, id) in list.iter().enumerate() {
            if deep || self.tune_cancelled() {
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
        } else if deep {
            list.clone()
        } else {
            let screened = self.tune.lock().screened.clone();
            list.iter()
                .filter(|id| screened.iter().any(|r| &r.strategy_id == *id && viable(r)))
                .take(FINALIST_LIMIT)
                .cloned()
                .collect()
        };
        if !deep && !aborted && !self.tune_cancelled() {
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

    /// Builds a config group by group.
    ///
    /// A working config is a mix: YouTube, the other blocked sites and
    /// Discord each get their own chain (see [`strategy_mix`]; the voice
    /// section is not searched). The run starts from the flagship's chains, or
    /// from the best chain each group has in the history, then goes
    /// through the groups one at a time: every candidate of a group is
    /// put into the config while the other groups keep their current
    /// chain, and is measured on that group's own service. The best
    /// chain stays. At the end the best combinations get the full check.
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
        let bin_dir = binaries.bin_dir.clone();
        let lists_dir = binaries
            .lists_dir
            .clone()
            .unwrap_or_else(|| bin_dir.join("../lists"));
        let Some((was_running, original, _)) = self.cycle_origin().await else {
            self.tune.lock().error = Some(BUSY_TEXT.to_owned());
            return;
        };
        let custom = custom_target();
        // The user's own site joins the general profile of the config,
        // otherwise no chain would apply to it.
        let extra: Vec<String> = custom.as_deref().and_then(domain_of).into_iter().collect();
        let max = if custom.is_some() { 8 } else { 6 };
        let limit = self.gen_limit.load(Ordering::SeqCst).clamp(10, 500);
        let skip_tried = self.gen_skip_tried.load(Ordering::SeqCst);
        let deep = self.tune.lock().deep;
        let mut history = History::load();
        let mut groups = SiteGroups::load();

        // With no connection at all every chain would fail and be
        // remembered as tried, so such a run leaves the history alone.
        let record = ok(self.diag.probe_custom(BASELINE_TARGET).await.status);
        if !record {
            self.tune_log(
                LogLevel::Bad,
                format!("{BASELINE_TARGET} не открылся: похоже, нет интернета. Результаты этого прогона не попадут в историю."),
            );
        }

        // Starting point.
        let mut recipe = Recipe::baseline();
        let mut resumed = Vec::new();
        for slot in Slot::SEARCHED {
            let best = history
                .best(&strategy_mix::key(slot, &Vec::new()))
                .map(|text| text.split(' ').map(str::to_owned).collect::<Vec<_>>())
                .filter(|chain| !chain.is_empty() && strategy_mix::available(chain, &bin_dir));
            if let Some(chain) = best {
                if chain != *recipe.get(slot) {
                    resumed.push(slot.label());
                }
                recipe.set(slot, chain);
            }
        }

        // What each group tries in this run.
        let mut plans: Vec<(Slot, Vec<strategy_mix::Chain>, usize)> = Vec::new();
        for slot in Slot::SEARCHED {
            let all: Vec<strategy_mix::Chain> = strategy_mix::candidates(slot)
                .into_iter()
                .filter(|chain| strategy_mix::available(chain, &bin_dir))
                .collect();
            let fresh: Vec<strategy_mix::Chain> = all
                .iter()
                .filter(|chain| {
                    !skip_tried || !history.tried.contains_key(&strategy_mix::key(slot, chain))
                })
                .filter(|chain| *chain != recipe.get(slot))
                .take(strategy_mix::budget(slot, limit))
                .cloned()
                .collect();
            let skipped = all.len().saturating_sub(fresh.len());
            plans.push((slot, fresh, skipped));
        }
        // The user's groups that asked for a search of their own: each is
        // measured on its first domain, with the chains of the general
        // profile as candidates. The history key is the measured domain.
        let group_budget = (limit / 5).clamp(4, 40);
        let mut group_plans: Vec<(String, String, String, Vec<strategy_mix::Chain>)> = Vec::new();
        for group in groups.groups.iter().filter(|g| g.tune && g.active()) {
            let Some(domain) = group.check_domain() else { continue };
            let current = group.chain.clone().unwrap_or_else(|| recipe.general.clone());
            let list: Vec<strategy_mix::Chain> = strategy_mix::candidates(Slot::General)
                .into_iter()
                .filter(|chain| strategy_mix::available(chain, &bin_dir) && *chain != current)
                .filter(|chain| !skip_tried || !history.tried.contains_key(&group_key(domain, chain)))
                .take(group_budget)
                .collect();
            group_plans.push((group.id.clone(), group.name.clone(), domain.to_owned(), list));
        }
        let total: usize = plans.iter().map(|(_, list, _)| list.len() + 1).sum::<usize>()
            + group_plans.iter().map(|(_, _, _, list)| list.len() + 1).sum::<usize>();
        self.tune_log(
            LogLevel::Info,
            format!(
                "Конфиг собирается по группам: YouTube, сайты, Discord. Вариантов в этом прогоне: {total}{}{}{}",
                if deep {
                    ". Каждый вариант проверяется точно, в два замера"
                } else {
                    ""
                },
                if resumed.is_empty() {
                    String::new()
                } else {
                    format!(". Продолжаем от лучших из прошлых прогонов: {}", resumed.join(", "))
                },
                custom
                    .as_deref()
                    .map_or_else(String::new, |c| format!(". Свой сайт: {c}"))
            ),
        );

        self.tune_log(
            LogLevel::Info,
            "Голос Discord не подбирается: проверить голосовой UDP программе нечем, в конфиге остаётся секция флагмана.",
        );

        let mut tops: HashMap<Slot, Vec<strategy_mix::Chain>> = HashMap::new();
        let mut done = 0usize;
        let mut started_any = false;
        let mut aborted = false;
        let mut engine_worked = false;
        let mut engine_failed: Vec<String> = Vec::new();

        'groups: for (slot, list, skipped) in plans {
            if self.tune_cancelled() {
                break;
            }
            self.tune_log(
                LogLevel::Info,
                format!(
                    "Группа «{}»: вариантов {}{}",
                    slot.label(),
                    list.len(),
                    if skip_tried && skipped > 0 {
                        format!(", уже испробованных пропущено {skipped}")
                    } else {
                        String::new()
                    }
                ),
            );
            // The current chain goes first: it is the mark to beat.
            let current = recipe.get(slot).clone();
            let mut passed: Vec<(strategy_mix::Chain, u64, usize)> = Vec::new();
            for (order, chain) in std::iter::once(current).chain(list).enumerate() {
                if self.tune_cancelled() {
                    break 'groups;
                }
                let mut trial = recipe.clone();
                trial.set(slot, chain.clone());
                let label = format!("{}: {}", slot.label(), strategy_mix::label(&chain));
                done += 1;
                self.tune_progress(TunePhase::Screen, done, total.max(done), &label);
                started_any = true;
                let args = trial.build(&bin_dir, &lists_dir, &extra, &groups);
                let measure = self.measure_slot(Target::Slot(slot), args, custom.as_deref(), deep).await;
                let fatal = fatal_probe_error(measure.error.as_deref());
                let good = measure.engine_running && measure.error.is_none() && ok(measure.status);
                let line = match &measure.error {
                    Some(error) => format!("{label}: {error}"),
                    None => format!(
                        "{label}: {}{}",
                        status_word(measure.status),
                        measure.ms.map_or_else(String::new, |ms| format!(" {ms} мс"))
                    ),
                };
                self.tune_log(if good { LogLevel::Good } else { LogLevel::Bad }, line);
                self.tune.lock().screened.push(StrategyScreenResult {
                    strategy_id: trial.id(),
                    strategy_name: label,
                    youtube_status: measure.status,
                    youtube_ms: measure.ms,
                    engine_running: measure.engine_running,
                    error: measure.error.clone(),
                    custom_status: None,
                });
                if let Some(message) = fatal {
                    self.tune.lock().error = Some(message);
                    aborted = true;
                    break 'groups;
                }
                let key = strategy_mix::key(slot, &chain);
                if measure.engine_running && measure.error.is_none() {
                    engine_worked = true;
                    if record {
                        history.record(key, now_epoch(), good, measure.ms.filter(|_| good));
                        let _ = history.save();
                    }
                } else {
                    engine_failed.push(key);
                }
                if good {
                    passed.push((chain, measure.ms.unwrap_or(u64::MAX), order));
                }
            }
            // Coarse latency buckets: a noisy sample must not beat a
            // more widely used chain that is just as fast.
            passed.sort_by_key(|(_, ms, order)| (ms / LATENCY_BUCKET_MS, *order));
            match passed.first() {
                Some((best, ms, _)) => {
                    self.tune_log(
                        LogLevel::Good,
                        format!(
                            "Лучшее для группы «{}»: {} ({ms} мс)",
                            slot.label(),
                            strategy_mix::label(best)
                        ),
                    );
                    recipe.set(slot, best.clone());
                }
                None => self.tune_log(
                    LogLevel::Bad,
                    format!(
                        "Для группы «{}» ни один вариант не прошёл, остаётся прежняя цепочка",
                        slot.label()
                    ),
                ),
            }
            tops.insert(slot, passed.into_iter().take(2).map(|(chain, _, _)| chain).collect());
        }
        // The user's groups, with the built-in profiles already settled.
        'user: for (id, name, domain, list) in group_plans {
            if aborted || self.tune_cancelled() {
                break;
            }
            self.tune_log(
                LogLevel::Info,
                format!("Группа «{name}»: вариантов {}, проверка по {domain}", list.len()),
            );
            let current = groups
                .groups
                .iter()
                .find(|g| g.id == id)
                .and_then(|g| g.chain.clone())
                .unwrap_or_else(|| recipe.general.clone());
            let mut passed: Vec<(strategy_mix::Chain, u64, usize)> = Vec::new();
            for (order, chain) in std::iter::once(current).chain(list).enumerate() {
                if self.tune_cancelled() {
                    break 'user;
                }
                let mut trial_groups = groups.clone();
                if let Some(group) = trial_groups.get_mut(&id) {
                    group.chain = Some(chain.clone());
                }
                let label = format!("{name}: {}", strategy_mix::label(&chain));
                done += 1;
                self.tune_progress(TunePhase::Screen, done, total.max(done), &label);
                started_any = true;
                let args = recipe.build(&bin_dir, &lists_dir, &extra, &trial_groups);
                let measure = self.measure_slot(Target::Site(&domain), args, None, deep).await;
                let fatal = fatal_probe_error(measure.error.as_deref());
                let good = measure.engine_running && measure.error.is_none() && ok(measure.status);
                let line = match &measure.error {
                    Some(error) => format!("{label}: {error}"),
                    None => format!(
                        "{label}: {}{}",
                        status_word(measure.status),
                        measure.ms.map_or_else(String::new, |ms| format!(" {ms} мс"))
                    ),
                };
                self.tune_log(if good { LogLevel::Good } else { LogLevel::Bad }, line);
                self.tune.lock().screened.push(StrategyScreenResult {
                    strategy_id: format!("{}-{id}-{order}", recipe.id()),
                    strategy_name: label,
                    youtube_status: measure.status,
                    youtube_ms: measure.ms,
                    engine_running: measure.engine_running,
                    error: measure.error.clone(),
                    custom_status: None,
                });
                if let Some(message) = fatal {
                    self.tune.lock().error = Some(message);
                    aborted = true;
                    break 'user;
                }
                if measure.engine_running && measure.error.is_none() {
                    engine_worked = true;
                    if record {
                        history.record(group_key(&domain, &chain), now_epoch(), good, measure.ms.filter(|_| good));
                        let _ = history.save();
                    }
                }
                if good {
                    passed.push((chain, measure.ms.unwrap_or(u64::MAX), order));
                }
            }
            passed.sort_by_key(|(_, ms, order)| (ms / LATENCY_BUCKET_MS, *order));
            match passed.into_iter().next() {
                Some((best, ms, _)) => {
                    self.tune_log(
                        LogLevel::Good,
                        format!("Лучшее для группы «{name}»: {} ({ms} мс)", strategy_mix::label(&best)),
                    );
                    if let Some(group) = groups.get_mut(&id) {
                        group.chain = Some(best);
                        group.last_ms = Some(ms);
                    }
                    if let Err(error) = groups.save() {
                        self.tune_log(LogLevel::Bad, format!("Не удалось сохранить группу «{name}»: {error}"));
                    }
                }
                None => self.tune_log(
                    LogLevel::Bad,
                    format!("Для группы «{name}» ни один вариант не прошёл, цепочка не изменена"),
                ),
            }
        }
        // A chain the engine refuses to start with is tried as well, but
        // only when the engine did start with other chains: otherwise the
        // fault is not in the chains.
        if record && engine_worked && !aborted {
            for key in engine_failed {
                history.record(key, now_epoch(), false, None);
            }
            let _ = history.save();
        }

        // The full check of the best combinations.
        let mut finals: Vec<Recipe> = Vec::new();
        if !aborted && !self.tune_cancelled() {
            let pick = |slot: Slot| -> Vec<strategy_mix::Chain> {
                match tops.get(&slot) {
                    Some(list) if !list.is_empty() => list.clone(),
                    _ => vec![recipe.get(slot).clone()],
                }
            };
            for youtube in pick(Slot::Youtube) {
                for general in pick(Slot::General) {
                    let mut combo = recipe.clone();
                    combo.youtube = youtube.clone();
                    combo.general = general;
                    if !finals.contains(&combo) {
                        finals.push(combo);
                    }
                }
            }
            finals.truncate(4);
            self.tune_log(
                LogLevel::Info,
                format!(
                    "Шаг 2: точная проверка {} сочетаний лучших цепочек, по {FINAL_ROUNDS} замера",
                    finals.len()
                ),
            );
        }
        for (i, combo) in finals.iter().enumerate() {
            if self.tune_cancelled() {
                break;
            }
            let id = combo.id();
            let label = combo.label();
            let args = combo.build(&bin_dir, &lists_dir, &extra, &groups);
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
            self.tune_progress(TunePhase::Final, i + 1, finals.len(), &label);
            started_any = true;
            let res = self
                .probe_rounds(&id, &label, &Launch::Args(args), custom.as_deref(), FINAL_ROUNDS)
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
                format!("Лучший конфиг: {} ({}/{max}). Сохраните его кнопкой.", w.strategy_name, w.score),
            ),
            None if !self.tune_cancelled() && !aborted => {
                self.tune_log(LogLevel::Bad, "Рабочего конфига в этом прогоне не нашлось")
            }
            None => {}
        }
    }

    /// Starts the engine with a trial config and measures the service of
    /// one group through it. `deep` is the precise check: YouTube with
    /// the body download, and a second measurement through the same
    /// engine; the worse status of the two stays.
    async fn measure_slot(
        &self,
        target: Target<'_>,
        args: Vec<String>,
        custom: Option<&str>,
        deep: bool,
    ) -> SlotMeasure {
        let running = match self.launch_for_probe(&Launch::Args(args)).await {
            Ok(running) => running,
            Err(error) => {
                return SlotMeasure {
                    status: ProbeStatus::Blocked,
                    ms: None,
                    engine_running: false,
                    error: Some(error),
                }
            }
        };
        let (mut status, mut ms) = self.check_target(target, custom, deep).await;
        if deep && ok(status) && !self.tune_cancelled() {
            tokio::time::sleep(Duration::from_millis(800)).await;
            let (again, again_ms) = self.check_target(target, custom, deep).await;
            status = worse(status, again);
            ms = avg(ms, again_ms);
        }
        let (engine_running, error) = self.engine_held(running).await;
        SlotMeasure {
            status,
            ms,
            engine_running,
            error,
        }
    }

    /// One measurement of a group's service through the running engine.
    async fn check_target(&self, target: Target<'_>, custom: Option<&str>, deep: bool) -> (ProbeStatus, Option<u64>) {
        match target {
            // A user's group: its own domain.
            Target::Site(domain) => {
                let m = self.diag.probe_custom(domain).await;
                (m.status, m.latency_ms)
            }
            Target::Slot(Slot::Youtube) => {
                let m = if deep {
                    self.diag.probe_youtube_deep().await
                } else {
                    self.diag.probe_youtube().await
                };
                (m.status, m.latency_ms)
            }
            Target::Slot(Slot::Discord) => {
                let m = self.diag.probe_discord().await;
                (m.status, m.latency_ms)
            }
            Target::Slot(Slot::Voice) => {
                let m = self.diag.probe_discord_voice().await;
                (m.status, m.latency_ms)
            }
            // A site from the general profile, and the user's own one.
            Target::Slot(Slot::General) => {
                let (site, own) = tokio::join!(self.diag.probe_twitter(), self.probe_custom(custom));
                match own {
                    Some(own) => (worse(site.status, own.status), avg(site.latency_ms, own.latency_ms)),
                    None => (site.status, site.latency_ms),
                }
            }
        }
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

/// What a quick check measures: a built-in group or a user's domain.
#[derive(Clone, Copy)]
enum Target<'a> {
    Slot(Slot),
    Site(&'a str),
}

/// History key of a chain tried for a user's group, by the domain it
/// was measured on.
fn group_key(domain: &str, chain: &strategy_mix::Chain) -> String {
    format!("u:{domain}:{}", chain.join(" "))
}

/// Builds the config to run right now, without a search: the best chains
/// the history knows (the flagship's where it knows none) plus the user's
/// site groups. Returns the engine arguments and a short description.
#[allow(dead_code)] // gpui window only
pub fn compose_config(groups: &SiteGroups) -> Result<(Vec<String>, String), String> {
    let binaries = crate::platform::process::resolve_binaries().map_err(|e| e.to_string())?;
    let bin_dir = binaries.bin_dir.clone();
    let lists_dir = binaries
        .lists_dir
        .clone()
        .unwrap_or_else(|| bin_dir.join("../lists"));
    let recipe = Recipe::from_history(&History::load(), &bin_dir);
    let extra: Vec<String> = custom_target().as_deref().and_then(domain_of).into_iter().collect();
    Ok((recipe.build(&bin_dir, &lists_dir, &extra, groups), recipe.label()))
}

/// Result of the quick check of one group.
struct SlotMeasure {
    status: ProbeStatus,
    ms: Option<u64>,
    engine_running: bool,
    error: Option<String>,
}

/// Host name out of what the user typed as their own site ("https://"
/// and a path are tolerated). None when it is not a plain domain: the
/// value goes into an engine argument.
fn domain_of(target: &str) -> Option<String> {
    let target = target.trim().to_lowercase();
    let target = target
        .strip_prefix("https://")
        .or_else(|| target.strip_prefix("http://"))
        .unwrap_or(&target);
    let host = target.split(['/', ':', '?']).next().unwrap_or("");
    let valid = host.contains('.')
        && host.len() <= 253
        && host
            .split('.')
            .all(|label| !label.is_empty() && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    valid.then(|| host.to_owned())
}

#[cfg(test)]
mod generator_tests {
    use super::domain_of;

    #[test]
    fn own_site_is_reduced_to_a_domain() {
        assert_eq!(domain_of(" https://RuTracker.org/forum/ ").as_deref(), Some("rutracker.org"));
        assert_eq!(domain_of("example.com:8443").as_deref(), Some("example.com"));
        assert_eq!(domain_of("sub.example.co.uk").as_deref(), Some("sub.example.co.uk"));
        for bad in ["", "localhost", "exa mple.com", "a..b", "x.com,--new", "bad_host.com"] {
            assert_eq!(domain_of(bad), None, "accepted: {bad}");
        }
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

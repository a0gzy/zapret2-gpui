//! Config test: runs the chosen strategies one by one and checks a list
//! of addresses through each, the way Flowseal's `utils/test zapret.ps1`
//! does, plus the full-download check of ByeByeDPI's site test.
//!
//! Two kinds, as in Flowseal's script:
//! - standard: for every address HTTP/1.1, TLS 1.2 only and TLS 1.3 only
//!   requests (any HTTP answer counts, as `curl -I`), a TCP ping, and the
//!   ByeByeDPI check: the body is read to its declared length (up to
//!   1 MiB), so a connection cut in the middle counts as a failure;
//! - DPI: the "TCP 16-20" checker of hyperion-cs/dpi-checkers. A small
//!   request goes through, then a 64 KiB upload hangs: the pattern of a
//!   censor that cuts connections to foreign hosting after ~16-20 KB.
//!
//! Address sets are editable lists (`configs/test_targets.json`) with
//! built-in ones: Flowseal's targets.txt and ByeByeDPI's domain sets.
//! A set can be copied into the user hostlist with one button.
//!
//! Like auto-tune, the run restarts the engine on every strategy and
//! restores the state it found at the end, also on cancel. Every request
//! opens its own connection (no pool): a reused connection would report
//! the previous strategy.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use crate::platform::process::discover_strategies;

use super::backend::{engine_files_problem, Core, NoticeKind, BUSY_TEXT};
use super::tuning::Launch;

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
const PARALLEL: usize = 12;
const MAX_TARGETS: usize = 150;
const BODY_LIMIT: u64 = 1024 * 1024;
const DPI_UPLOAD: usize = 64 * 1024;
/// How long one "any IP list" request lasts; renewed before each
/// strategy, so it only has to cover one measurement.
const IPSET_ANY_SECS: u64 = 300;
const DPI_SUITE_URL: &str = "https://hyperion-cs.github.io/dpi-checkers/ru/tcp-16-20/suite.v2.json";
static DPI_SUITE_FALLBACK: &str = include_str!("../../../strategies/imported/dpi-checkers/suite.v2.json");

// ----------------------------------------------------------------------
// Address sets
// ----------------------------------------------------------------------

/// One editable set of addresses.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TargetList {
    pub id: String,
    pub name: String,
    pub items: Vec<String>,
    pub active: bool,
    #[serde(default)]
    pub builtin: bool,
    /// A built-in set the user changed: no longer refreshed from the
    /// program's copy.
    #[serde(default)]
    pub modified: bool,
    /// A built-in set the user removed: stays hidden.
    #[serde(default)]
    pub deleted: bool,
}

struct Builtin {
    id: &'static str,
    name: &'static str,
    active: bool,
    items: fn() -> Vec<String>,
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

fn flowseal_targets() -> Vec<String> {
    crate::engine::flowseal2::BUNDLED_TARGETS
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

/// Built-in sets. The domain sets follow ByeByeDPI's site-check lists
/// (proxytest_*.sites), Flowseal's is its utils/targets.txt.
const BUILTINS: &[Builtin] = &[
    Builtin { id: "flowseal", name: "Flowseal: основные", active: true, items: flowseal_targets },
    Builtin {
        id: "youtube",
        name: "YouTube",
        active: true,
        items: || {
            words(
                "youtu.be youtube.com i.ytimg.com i9.ytimg.com yt3.ggpht.com yt4.ggpht.com \
                 googleapis.com jnn-pa.googleapis.com googleusercontent.com signaler-pa.youtube.com \
                 youtubei.googleapis.com manifest.googlevideo.com yt3.googleusercontent.com",
            )
        },
    },
    Builtin {
        id: "googlevideo",
        name: "Видеосерверы YouTube",
        active: false,
        items: || {
            words(
                "rr1---sn-4axm-n8vs.googlevideo.com rr1---sn-gvnuxaxjvh-o8ge.googlevideo.com \
                 rr1---sn-ug5onuxaxjvh-p3ul.googlevideo.com rr1---sn-ug5onuxaxjvh-n8v6.googlevideo.com \
                 rr4---sn-q4flrnsl.googlevideo.com rr10---sn-gvnuxaxjvh-304z.googlevideo.com \
                 rr14---sn-n8v7kn7r.googlevideo.com rr16---sn-axq7sn76.googlevideo.com \
                 rr1---sn-8ph2xajvh-5xge.googlevideo.com rr1---sn-gvnuxaxjvh-5gie.googlevideo.com \
                 rr12---sn-gvnuxaxjvh-bvwz.googlevideo.com rr5---sn-n8v7knez.googlevideo.com \
                 rr1---sn-u5uuxaxjvhg0-ocje.googlevideo.com rr2---sn-q4fl6ndl.googlevideo.com \
                 rr5---sn-gvnuxaxjvh-n8vk.googlevideo.com rr4---sn-jvhnu5g-c35d.googlevideo.com \
                 rr1---sn-q4fl6n6y.googlevideo.com rr2---sn-hgn7ynek.googlevideo.com \
                 rr1---sn-xguxaxjvh-gufl.googlevideo.com",
            )
        },
    },
    Builtin {
        id: "discord",
        name: "Discord",
        active: true,
        items: || {
            words(
                "dis.gd discord.co discord.gg discord.app discord.com discord.dev discord.new \
                 discord.gift discord.gifts discord.media discord.store discord.design discordapp.com \
                 discordcdn.com discordsez.com discordsays.com discordmerch.com discordpartygames.com \
                 discordactivities.com stable.dl2.discordapp.net \
                 discord-attachments-uploads-prd.storage.googleapis.com",
            )
        },
    },
    Builtin {
        id: "telegram",
        name: "Telegram",
        active: false,
        items: || {
            words(
                "telegram.org core.telegram.org web.telegram.org webk.telegram.org my.telegram.org \
                 translations.telegram.org instantview.telegram.org blog.telegram.org \
                 comments.telegram.org verify.telegram.org login.telegram.org auth.telegram.org \
                 api.telegram.org promo.telegram.org desktop.telegram.org macos.telegram.org \
                 ios.telegram.org android.telegram.org reactions.telegram.org claims.telegram.org \
                 x.telegram.org help.telegram.org docs.telegram.org schema.telegram.org \
                 dev.telegram.org contest.telegram.org premium.telegram.org settings.telegram.org \
                 qr.telegram.org stickers.telegram.org emoji.telegram.org themes.telegram.org \
                 donate.telegram.org fragment.telegram.org ton.telegram.org wallet.telegram.org \
                 pay.telegram.org telegram.me telegram.dog telegra.ph telesco.pe web.telegram.me \
                 zws1.web.telegram.org zws2.web.telegram.org zws1.web.telegram.me zws2.web.telegram.me \
                 venus.web.telegram.org pluto.web.telegram.org aurora.web.telegram.org \
                 vesta.web.telegram.org voice.telegram.org cdn.telegram.org",
            )
        },
    },
    Builtin {
        id: "social",
        name: "Соцсети",
        active: false,
        items: || {
            words(
                "snapchat.com snap.com linkedin.com facebook.com fb.com fb.me fbcdn.net messenger.com \
                 meta.com instagram.com static.cdninstagram.com proton.me medium.com x.com \
                 twitter.com soundcloud.com",
            )
        },
    },
    Builtin {
        id: "cloudflare",
        name: "Cloudflare",
        active: false,
        items: || words("cloudflare.net cloudflare.com cloudflarecn.net cloudflare-ech.com"),
    },
    Builtin {
        id: "general",
        name: "Торренты и прочее",
        active: false,
        items: || words("rutracker.org nyaa.si rutor.org nnmclub.to speedtest.net ookla.com"),
    },
];

fn store_path() -> PathBuf {
    crate::platform::settings::config_dir().join("test_targets.json")
}

/// Loads the sets, refreshing untouched built-in ones from the program
/// (ByeByeDPI's sync rule) and adding new built-ins.
pub fn load_lists() -> Vec<TargetList> {
    let mut lists: Vec<TargetList> = std::fs::read_to_string(store_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    for b in BUILTINS {
        match lists.iter_mut().find(|l| l.id == b.id) {
            Some(l) if l.builtin && !l.modified && !l.deleted => {
                l.items = (b.items)();
                l.name = b.name.to_owned();
            }
            Some(_) => {}
            None => lists.push(TargetList {
                id: b.id.to_owned(),
                name: b.name.to_owned(),
                items: (b.items)(),
                active: b.active,
                builtin: true,
                modified: false,
                deleted: false,
            }),
        }
    }
    lists.retain(|l| !l.builtin || BUILTINS.iter().any(|b| b.id == l.id));
    lists
}

pub fn save_lists(lists: &[TargetList]) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(lists).map_err(|e| e.to_string())?;
    crate::platform::settings::atomic_write(&store_path(), &text).map_err(|e| e.to_string())
}

/// Parses a typed set: one address per line or separated by spaces.
pub fn parse_items(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Flowseal's `Name = "url"` keeps its name.
        if line.contains('=') && line.contains('"') {
            out.push(line.to_owned());
        } else {
            out.extend(line.split_whitespace().map(str::to_owned));
        }
    }
    out
}

/// One address to check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub name: String,
    /// None for ping-only targets.
    pub url: Option<String>,
    pub host: String,
}

fn valid_host(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b':' || b == b'_')
}

/// `Name = "https://x"`, `PING:1.1.1.1`, `https://x/y`, `example.com`.
pub fn parse_target(item: &str) -> Option<Target> {
    let item = item.trim();
    let (name, value) = match item.split_once('=') {
        Some((n, v)) if v.trim().starts_with('"') => (Some(n.trim().to_owned()), v.trim().trim_matches('"').trim().to_owned()),
        _ => (None, item.to_owned()),
    };
    if let Some(ip) = value.strip_prefix("PING:") {
        let ip = ip.trim();
        return valid_host(ip).then(|| Target { name: name.unwrap_or_else(|| ip.to_owned()), url: None, host: ip.to_owned() });
    }
    let url = if value.starts_with("http://") || value.starts_with("https://") {
        value.clone()
    } else {
        format!("https://{value}")
    };
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?.to_ascii_lowercase();
    let host_only = host.rsplit_once(':').map_or(host.as_str(), |(h, p)| if p.bytes().all(|b| b.is_ascii_digit()) { h } else { host.as_str() });
    if !valid_host(host_only) {
        return None;
    }
    Some(Target { name: name.unwrap_or_else(|| host_only.to_owned()), url: Some(url), host: host_only.to_owned() })
}

/// Active sets flattened, without duplicate hosts.
pub fn active_targets(lists: &[TargetList]) -> Vec<Target> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for list in lists.iter().filter(|l| l.active && !l.deleted) {
        for item in &list.items {
            if let Some(t) = parse_target(item) {
                let key = t.url.clone().unwrap_or_else(|| format!("ping:{}", t.host));
                if seen.insert(key) {
                    out.push(t);
                }
            }
        }
    }
    out.truncate(MAX_TARGETS);
    out
}

/// Copies a set's domains into the user hostlist (list-general-user.txt).
/// Returns (added, already there or not a domain).
pub fn add_to_user_hostlist(list: &TargetList) -> (usize, usize) {
    let mut added = 0;
    let mut skipped = 0;
    for item in &list.items {
        let Some(t) = parse_target(item) else {
            skipped += 1;
            continue;
        };
        if t.url.is_none() || t.host.parse::<std::net::IpAddr>().is_ok() {
            skipped += 1;
            continue;
        }
        match crate::platform::lists::add_domain_to_list("list-general-user.txt", &t.host) {
            Ok(_) => added += 1,
            Err(_) => skipped += 1,
        }
    }
    (added, skipped)
}

// ----------------------------------------------------------------------
// Results
// ----------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    Ok,
    /// Certificate problem: a substituted answer (DNS or MITM).
    Ssl,
    Dns,
    Fail,
    /// The server does not speak this TLS version.
    Unsup,
    Skipped,
}

impl Check {
    pub fn word(self) -> &'static str {
        match self {
            Check::Ok => "OK",
            Check::Ssl => "SSL",
            Check::Dns => "DNS",
            Check::Fail => "ERR",
            Check::Unsup => "UNSUP",
            Check::Skipped => "—",
        }
    }
}

#[derive(Clone, Debug)]
pub struct TargetResult {
    pub name: String,
    pub ping_only: bool,
    /// Only the whole-page check ran (the ByeByeDPI-style test).
    pub page_only: bool,
    pub http: Check,
    pub tls12: Check,
    pub tls13: Check,
    pub body: Check,
    pub ping_ms: Option<u64>,
}

impl TargetResult {
    fn checks(&self) -> [Check; 4] {
        [self.http, self.tls12, self.tls13, self.body]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DpiStatus {
    Ok,
    /// The small request passed and the 64 KiB upload hung.
    LikelyBlocked,
    Fail,
}

#[derive(Clone, Debug)]
pub struct DpiResult {
    pub id: String,
    pub provider: String,
    pub country: String,
    pub host: String,
    pub lines: Vec<(&'static str, DpiStatus)>,
}

#[derive(Clone, Debug)]
pub struct ConfigResult {
    pub id: String,
    pub name: String,
    /// The run without the bypass.
    pub baseline: bool,
    pub error: Option<String>,
    pub targets: Vec<TargetResult>,
    pub dpi: Vec<DpiResult>,
    pub ok: u32,
    pub total: u32,
    pub ping_ok: u32,
    pub avg_ping_ms: Option<u64>,
    pub blocked_hint: u32,
}

impl ConfigResult {
    fn new(id: &str, name: &str, baseline: bool) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            baseline,
            error: None,
            targets: Vec::new(),
            dpi: Vec::new(),
            ok: 0,
            total: 0,
            ping_ok: 0,
            avg_ping_ms: None,
            blocked_hint: 0,
        }
    }

    fn tally(&mut self) {
        let mut ok = 0;
        let mut total = 0;
        let mut pings = Vec::new();
        for t in &self.targets {
            for c in t.checks() {
                if matches!(c, Check::Skipped | Check::Unsup) {
                    continue;
                }
                total += 1;
                if c == Check::Ok {
                    ok += 1;
                }
            }
            if t.ping_only {
                total += 1;
                if t.ping_ms.is_some() {
                    ok += 1;
                }
            }
            if let Some(ms) = t.ping_ms {
                pings.push(ms);
            }
        }
        for d in &self.dpi {
            for (_, s) in &d.lines {
                total += 1;
                match s {
                    DpiStatus::Ok => ok += 1,
                    DpiStatus::LikelyBlocked => self.blocked_hint += 1,
                    DpiStatus::Fail => {}
                }
            }
        }
        self.ok = ok;
        self.total = total;
        self.ping_ok = pings.len() as u32;
        self.avg_ping_ms = (!pings.is_empty()).then(|| pings.iter().sum::<u64>() / pings.len() as u64);
    }

    pub fn percent(&self) -> u32 {
        if self.total == 0 {
            0
        } else {
            self.ok * 100 / self.total
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TestKind {
    #[default]
    Standard,
    Dpi,
    /// ByeByeDPI's site check: every domain opened once, the page must
    /// arrive whole.
    Domains,
}

#[derive(Clone, Debug, Default)]
pub struct TestState {
    pub running: bool,
    pub kind: TestKind,
    pub index: usize,
    pub total: usize,
    pub current: String,
    pub results: Vec<ConfigResult>,
    pub log: Vec<String>,
    pub error: Option<String>,
    pub report: Option<PathBuf>,
    pub cancelled: bool,
    pub targets: usize,
    started: Option<Instant>,
}

impl TestState {
    /// Results best first (the baseline stays where it is: first).
    pub fn ranked(&self) -> Vec<ConfigResult> {
        let mut out = self.results.clone();
        out.sort_by(|a, b| {
            b.baseline
                .cmp(&a.baseline)
                .then(a.error.is_some().cmp(&b.error.is_some()))
                .then(b.ok.cmp(&a.ok))
                .then(a.blocked_hint.cmp(&b.blocked_hint))
                .then(a.avg_ping_ms.unwrap_or(u64::MAX).cmp(&b.avg_ping_ms.unwrap_or(u64::MAX)))
        });
        out
    }

    pub fn best(&self) -> Option<ConfigResult> {
        self.ranked().into_iter().find(|r| !r.baseline && r.error.is_none() && r.ok > 0)
    }

    pub fn elapsed(&self) -> u64 {
        self.started.map_or(0, |s| s.elapsed().as_secs())
    }
}

static STATE: LazyLock<Mutex<TestState>> = LazyLock::new(|| Mutex::new(TestState::default()));
static CANCEL: AtomicBool = AtomicBool::new(false);

// ----------------------------------------------------------------------
// Checks
// ----------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Http11,
    Tls12,
    Tls13,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Mode::Http11 => "HTTP",
            Mode::Tls12 => "TLS1.2",
            Mode::Tls13 => "TLS1.3",
        }
    }
}

fn client(mode: Option<Mode>, timeout: Duration, follow: bool) -> reqwest::Client {
    use reqwest::tls::Version;
    let mut b = reqwest::Client::builder()
        .timeout(timeout)
        .connect_timeout(timeout.min(Duration::from_secs(3)))
        .pool_max_idle_per_host(0)
        .user_agent(UA)
        .redirect(if follow { reqwest::redirect::Policy::limited(5) } else { reqwest::redirect::Policy::none() });
    b = match mode {
        Some(Mode::Http11) => b.http1_only(),
        Some(Mode::Tls12) => b.min_tls_version(Version::TLS_1_2).max_tls_version(Version::TLS_1_2),
        Some(Mode::Tls13) => b.min_tls_version(Version::TLS_1_3).max_tls_version(Version::TLS_1_3),
        None => b,
    };
    b.build().unwrap_or_default()
}

fn error_text(e: &reqwest::Error) -> String {
    let mut text = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        text.push_str(" | ");
        text.push_str(&s.to_string());
        source = s.source();
    }
    text.to_ascii_lowercase()
}

fn classify(e: &reqwest::Error) -> Check {
    let text = error_text(e);
    if text.contains("certificate") || text.contains("unknownissuer") || text.contains("notvalidforname") {
        Check::Ssl
    } else if text.contains("dns error") || text.contains("failed to lookup") || text.contains("no such host") {
        Check::Dns
    } else if text.contains("protocolversion") || text.contains("protocol version") || text.contains("peerincompatible") {
        Check::Unsup
    } else {
        Check::Fail
    }
}

/// `curl -I` equivalent: any HTTP answer counts.
async fn head_check(url: &str, mode: Mode) -> Check {
    match client(Some(mode), Duration::from_secs(5), false).head(url).send().await {
        Ok(_) => Check::Ok,
        Err(e) => classify(&e),
    }
}

/// ByeByeDPI: read the body to its declared length (up to 1 MiB).
async fn body_check(url: &str) -> Check {
    let resp = match client(None, Duration::from_secs(7), true).get(url).header("Connection", "close").send().await {
        Ok(r) => r,
        Err(e) => return classify(&e),
    };
    let declared = resp.content_length().unwrap_or(0);
    let limit = if declared > 0 { declared.min(BODY_LIMIT) } else { BODY_LIMIT };
    let mut resp = resp;
    let mut got: u64 = 0;
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                got += chunk.len() as u64;
                if got >= limit {
                    break;
                }
            }
            Ok(None) => break,
            Err(_) => return Check::Fail,
        }
    }
    if declared == 0 || got >= limit {
        Check::Ok
    } else {
        Check::Fail
    }
}

/// TCP connect time to port 443 (honest about what it is: not ICMP).
async fn tcp_ping(host: &str) -> Option<u64> {
    let started = Instant::now();
    let addrs = tokio::time::timeout(Duration::from_secs(2), tokio::net::lookup_host((host, 443)))
        .await
        .ok()?
        .ok()?;
    let addr = addrs.into_iter().next()?;
    let started_connect = Instant::now();
    let stream = tokio::time::timeout(Duration::from_millis(1500), tokio::net::TcpStream::connect(addr))
        .await
        .ok()?
        .ok()?;
    drop(stream);
    let _ = started;
    Some(started_connect.elapsed().as_millis() as u64)
}

/// ByeByeDPI's check of one site: a GET whose body must arrive to its
/// declared length. No HEAD probes and no ping: one page, pass or fail.
async fn check_page(t: Target) -> TargetResult {
    let url = t.url.clone().unwrap_or_else(|| format!("https://{}", t.host));
    TargetResult {
        name: t.name,
        ping_only: false,
        page_only: true,
        http: Check::Skipped,
        tls12: Check::Skipped,
        tls13: Check::Skipped,
        body: body_check(&url).await,
        ping_ms: None,
    }
}

async fn check_target(t: Target, body: bool) -> TargetResult {
    let mut r = TargetResult {
        name: t.name.clone(),
        ping_only: t.url.is_none(),
        page_only: false,
        http: Check::Skipped,
        tls12: Check::Skipped,
        tls13: Check::Skipped,
        body: Check::Skipped,
        ping_ms: None,
    };
    if let Some(url) = &t.url {
        let (http, tls12, tls13) = tokio::join!(
            head_check(url, Mode::Http11),
            head_check(url, Mode::Tls12),
            head_check(url, Mode::Tls13)
        );
        r.http = http;
        r.tls12 = tls12;
        r.tls13 = tls13;
        if body {
            r.body = body_check(url).await;
        }
    }
    r.ping_ms = tcp_ping(&t.host).await;
    r
}

#[derive(Clone, Debug, Deserialize)]
struct SuiteEntry {
    id: String,
    #[serde(default)]
    provider: String,
    #[serde(default)]
    country: String,
    host: String,
}

async fn dpi_suite() -> (Vec<SuiteEntry>, bool) {
    let fetched = async {
        let resp = client(None, Duration::from_secs(6), true).get(DPI_SUITE_URL).send().await.ok()?;
        let bytes = resp.bytes().await.ok()?;
        serde_json::from_slice::<Vec<SuiteEntry>>(&bytes).ok()
    }
    .await;
    match fetched {
        Some(list) if !list.is_empty() => (list, true),
        _ => (serde_json::from_str(DPI_SUITE_FALLBACK).unwrap_or_default(), false),
    }
}

async fn dpi_line(host: &str, mode: Mode) -> DpiStatus {
    let url = format!("https://{host}/");
    if head_check(&url, mode).await != Check::Ok {
        return DpiStatus::Fail;
    }
    let mut payload = vec![0u8; DPI_UPLOAD];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut payload);
    let result = client(Some(mode), Duration::from_secs(5), false)
        .post(&url)
        .header("Range", format!("bytes=0-{}", DPI_UPLOAD - 1))
        .body(payload)
        .send()
        .await;
    match result {
        Ok(_) => DpiStatus::Ok,
        Err(e) if e.is_timeout() => DpiStatus::LikelyBlocked,
        Err(_) => DpiStatus::Fail,
    }
}

async fn dpi_entry(e: SuiteEntry) -> DpiResult {
    let mut lines = Vec::new();
    for mode in [Mode::Http11, Mode::Tls12, Mode::Tls13] {
        lines.push((mode.label(), dpi_line(&e.host, mode).await));
    }
    DpiResult { id: e.id, provider: e.provider, country: e.country, host: e.host, lines }
}

// ----------------------------------------------------------------------
// The run
// ----------------------------------------------------------------------

/// What the window asks for.
#[derive(Clone, Debug)]
pub struct TestRequest {
    pub kind: TestKind,
    pub strategies: Vec<String>,
    pub baseline: bool,
    pub body_check: bool,
}

fn log(core: &Core, text: impl Into<String>) {
    let mut st = STATE.lock();
    let secs = st.elapsed();
    st.log.push(format!("[{:>3}s] {}", secs, text.into()));
    if st.log.len() > 300 {
        st.log.remove(0);
    }
    drop(st);
    core.ctx.request_repaint();
}

impl Core {
    pub fn config_test_state(&self) -> TestState {
        STATE.lock().clone()
    }

    pub fn cancel_config_test(&self) {
        CANCEL.store(true, Ordering::SeqCst);
        self.ctx.request_repaint();
    }

    fn config_test_cancelled(&self) -> bool {
        CANCEL.load(Ordering::SeqCst) || self.quitting()
    }

    pub fn start_config_test(self: &Arc<Self>, handle: &tokio::runtime::Handle, request: TestRequest) {
        if STATE.lock().running {
            return;
        }
        if self.tune.lock().running || self.probe_cycle.swap(true, Ordering::SeqCst) {
            self.notify(NoticeKind::Error, BUSY_TEXT);
            return;
        }
        CANCEL.store(false, Ordering::SeqCst);
        *STATE.lock() = TestState {
            running: true,
            kind: request.kind,
            started: Some(Instant::now()),
            ..TestState::default()
        };
        let core = Arc::clone(self);
        handle.spawn(async move {
            core.run_config_test(request).await;
            {
                let mut st = STATE.lock();
                st.running = false;
                st.cancelled = CANCEL.load(Ordering::SeqCst);
            }
            core.probe_cycle.store(false, Ordering::SeqCst);
            core.ctx.request_repaint();
        });
    }

    async fn measure_config(&self, result: &mut ConfigResult, request: &TestRequest, targets: &[Target], suite: &[SuiteEntry]) {
        let sem = Arc::new(Semaphore::new(PARALLEL));
        match request.kind {
            TestKind::Standard | TestKind::Domains => {
                let mut set = tokio::task::JoinSet::new();
                for (i, t) in targets.iter().cloned().enumerate() {
                    let sem = sem.clone();
                    let body = request.body_check;
                    let pages = request.kind == TestKind::Domains;
                    set.spawn(async move {
                        let _permit = sem.acquire_owned().await;
                        (i, if pages { check_page(t).await } else { check_target(t, body).await })
                    });
                }
                let mut out: Vec<Option<TargetResult>> = vec![None; targets.len()];
                while let Some(joined) = set.join_next().await {
                    if let Ok((i, r)) = joined {
                        out[i] = Some(r);
                    }
                    if self.config_test_cancelled() {
                        set.abort_all();
                        break;
                    }
                }
                result.targets = out.into_iter().flatten().collect();
            }
            TestKind::Dpi => {
                let mut set = tokio::task::JoinSet::new();
                for (i, e) in suite.iter().cloned().enumerate() {
                    let sem = sem.clone();
                    set.spawn(async move {
                        let _permit = sem.acquire_owned().await;
                        (i, dpi_entry(e).await)
                    });
                }
                let mut out: Vec<Option<DpiResult>> = vec![None; suite.len()];
                while let Some(joined) = set.join_next().await {
                    if let Ok((i, r)) = joined {
                        out[i] = Some(r);
                    }
                    if self.config_test_cancelled() {
                        set.abort_all();
                        break;
                    }
                }
                result.dpi = out.into_iter().flatten().collect();
            }
        }
        result.tally();
    }

    async fn run_config_test(&self, request: TestRequest) {
        if let Some(problem) = engine_files_problem() {
            STATE.lock().error = Some(problem);
            return;
        }
        let Some((was_running, original, _)) = self.cycle_origin().await else {
            STATE.lock().error = Some(BUSY_TEXT.to_owned());
            return;
        };
        let names: HashMap<String, String> = discover_strategies()
            .unwrap_or_default()
            .into_iter()
            .map(|s| (s.id, s.name))
            .collect();
        let ids: Vec<String> = request.strategies.iter().filter(|id| names.contains_key(*id)).cloned().collect();
        if ids.is_empty() {
            STATE.lock().error = Some("Не выбрано ни одной стратегии".into());
            return;
        }

        let mut targets = active_targets(&load_lists());
        if request.kind == TestKind::Domains {
            // Pages only: ping-only entries have nothing to download.
            targets.retain(|t| t.url.is_some());
        }
        let (suite, fresh) = match request.kind {
            TestKind::Dpi => dpi_suite().await,
            TestKind::Standard | TestKind::Domains => (Vec::new(), true),
        };
        match request.kind {
            TestKind::Standard => {
                if targets.is_empty() {
                    STATE.lock().error = Some("Не выбрано ни одного набора адресов".into());
                    return;
                }
                STATE.lock().targets = targets.len();
                log(self, format!("Стандартный тест: {} стратегий, {} адресов", ids.len(), targets.len()));
            }
            TestKind::Domains => {
                if targets.is_empty() {
                    STATE.lock().error = Some("Не выбрано ни одного набора доменов".into());
                    return;
                }
                STATE.lock().targets = targets.len();
                log(self, format!("Проверка доменов (как в ByeByeDPI): {} стратегий, {} доменов", ids.len(), targets.len()));
            }
            TestKind::Dpi => {
                STATE.lock().targets = suite.len();
                log(
                    self,
                    format!(
                        "DPI-чекер TCP 16-20: {} стратегий, {} хостов{}. IP-список на время теста — «любой», как в тесте Flowseal",
                        ids.len(),
                        suite.len(),
                        if fresh { "" } else { " (список с сайта не загрузился, взята копия из программы)" }
                    ),
                );
            }
        }

        let total = ids.len() + usize::from(request.baseline);
        STATE.lock().total = total;
        let mut step = 0;
        let mut last_started = None;

        if request.baseline && !self.config_test_cancelled() {
            step += 1;
            {
                let mut st = STATE.lock();
                st.index = step;
                st.current = "Без обхода".into();
            }
            log(self, "Замер без обхода");
            let mut r = ConfigResult::new("", "Без обхода", true);
            match self.stop().await {
                Ok(()) => {
                    tokio::time::sleep(Duration::from_millis(800)).await;
                    self.measure_config(&mut r, &request, &targets, &suite).await;
                }
                Err(e) => r.error = Some(e),
            }
            log(self, format!("Без обхода: {}/{}", r.ok, r.total));
            STATE.lock().results.push(r);
        }

        for id in &ids {
            if self.config_test_cancelled() {
                break;
            }
            step += 1;
            let name = names.get(id).cloned().unwrap_or_else(|| id.clone());
            {
                let mut st = STATE.lock();
                st.index = step;
                st.current = name.clone();
            }
            self.ctx.request_repaint();
            let mut r = ConfigResult::new(id, &name, false);
            last_started = Some(id.clone());
            if request.kind == TestKind::Dpi {
                // Like Flowseal's test: the suite hosts are mostly not in
                // ipset-all.txt, so the IP list goes to "any" for the run.
                if let Err(e) = crate::engine::supervisor::request_ipset_any(IPSET_ANY_SECS) {
                    log(self, format!("Не удалось переключить IP-список на «любой»: {e}"));
                }
            }
            match self.launch_for_probe(&Launch::Strategy(id.clone())).await {
                Ok(true) => {
                    self.measure_config(&mut r, &request, &targets, &suite).await;
                    if !self.read_link().await.running() {
                        r.error = Some("движок остановился во время проверки".into());
                    }
                }
                Ok(false) => r.error = Some("движок не запустился".into()),
                Err(e) => r.error = Some(e),
            }
            match &r.error {
                Some(e) => log(self, format!("{name}: {e}")),
                None => log(
                    self,
                    format!(
                        "{name}: {}/{} ({}%){}",
                        r.ok,
                        r.total,
                        r.percent(),
                        if r.blocked_hint > 0 { format!(", признаков обрыва 16-20 КБ: {}", r.blocked_hint) } else { String::new() }
                    ),
                ),
            }
            STATE.lock().results.push(r);
        }

        if request.kind == TestKind::Dpi {
            let _ = crate::engine::supervisor::request_ipset_any(0);
        }
        let restored = self.restore_after_cycle(was_running, original, last_started, false).await;
        if !restored {
            self.notify(NoticeKind::Error, "Не удалось вернуть прежнюю стратегию после теста");
        }

        let state = STATE.lock().clone();
        if let Some(best) = state.best() {
            log(self, format!("Лучшая: {} — {}/{}", best.name, best.ok, best.total));
        }
        match write_report(&state, &request) {
            Ok(path) => {
                log(self, format!("Отчёт: {}", path.display()));
                STATE.lock().report = Some(path);
            }
            Err(e) => log(self, format!("Отчёт не сохранён: {e}")),
        }
    }
}

pub fn reports_dir() -> PathBuf {
    crate::platform::settings::config_dir().join("test-results")
}

fn write_report(state: &TestState, request: &TestRequest) -> Result<PathBuf, String> {
    use std::fmt::Write as _;
    let mut text = String::new();
    let _ = writeln!(text, "=== ZAPRET2 CONFIG TEST REPORT ===");
    let _ = writeln!(text, "Program    : zapret2 {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(text, "Test type  : {}", match request.kind { TestKind::Standard => "standard", TestKind::Dpi => "dpi (tcp 16-20)", TestKind::Domains => "domains (byebyedpi site check)" });
    let _ = writeln!(text, "Configs    : {} of {}", state.results.iter().filter(|r| !r.baseline).count(), request.strategies.len());
    let _ = writeln!(text, "Targets    : {}", state.targets);
    let _ = writeln!(text, "Duration   : {} s", state.elapsed());
    let _ = writeln!(text);
    for r in &state.results {
        let _ = writeln!(text, "--- {} ---", r.name);
        if let Some(e) = &r.error {
            let _ = writeln!(text, "  error: {e}");
            continue;
        }
        for t in &r.targets {
            if t.page_only {
                let _ = writeln!(text, "  {:<40} PAGE:{}", t.name, t.body.word());
            } else if t.ping_only {
                let _ = writeln!(text, "  {:<40} ping: {}", t.name, t.ping_ms.map_or("timeout".into(), |ms| format!("{ms} ms")));
            } else {
                let _ = writeln!(
                    text,
                    "  {:<40} HTTP:{:<5} TLS1.2:{:<5} TLS1.3:{:<5} BODY:{:<5} ping: {}",
                    t.name,
                    t.http.word(),
                    t.tls12.word(),
                    t.tls13.word(),
                    t.body.word(),
                    t.ping_ms.map_or("timeout".into(), |ms| format!("{ms} ms"))
                );
            }
        }
        for d in &r.dpi {
            let lines: Vec<String> = d.lines.iter().map(|(l, s)| format!("{l}:{s:?}")).collect();
            let _ = writeln!(text, "  [{}][{}] {:<28} {}", d.provider, d.id, d.host, lines.join(" "));
        }
        let _ = writeln!(text, "  total: {}/{} ({}%)", r.ok, r.total, r.percent());
    }
    let _ = writeln!(text);
    let _ = writeln!(text, "=== RANKING ===");
    for (i, r) in state.ranked().iter().filter(|r| !r.baseline).enumerate() {
        let _ = writeln!(
            text,
            "{:>2}. {:<40} {}/{} {}",
            i + 1,
            r.name,
            r.ok,
            r.total,
            r.error.as_deref().unwrap_or("")
        );
    }
    let dir = reports_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = dir.join(format!("test-{secs}.txt"));
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_parse_like_flowseal() {
        let t = parse_target("DiscordMain           = \"https://discord.com\"").unwrap();
        assert_eq!(t.name, "DiscordMain");
        assert_eq!(t.url.as_deref(), Some("https://discord.com"));
        assert_eq!(t.host, "discord.com");
        let p = parse_target("GoogleDNS8888 = \"PING:8.8.8.8\"").unwrap();
        assert!(p.url.is_none());
        assert_eq!(p.host, "8.8.8.8");
        let d = parse_target("i.ytimg.com").unwrap();
        assert_eq!(d.url.as_deref(), Some("https://i.ytimg.com"));
        assert!(parse_target("https://bad host/").is_none());
        assert!(parse_target("javascript:alert(1)").is_none());
    }

    #[test]
    fn builtins_have_items() {
        for b in BUILTINS {
            let items = (b.items)();
            assert!(!items.is_empty(), "{}", b.id);
            for i in &items {
                assert!(parse_target(i).is_some(), "{}: {i}", b.id);
            }
        }
        assert!(flowseal_targets().len() >= 10);
    }

    #[test]
    fn parse_items_mixed() {
        let items = parse_items("a.com b.com\n# comment\nName = \"https://c.com\"\n\nPING:1.1.1.1\n");
        assert_eq!(items, vec!["a.com", "b.com", "Name = \"https://c.com\"", "PING:1.1.1.1"]);
    }

    #[test]
    fn tally_counts() {
        let mut r = ConfigResult::new("x", "x", false);
        r.targets.push(TargetResult {
            name: "a".into(),
            ping_only: false,
            page_only: false,
            http: Check::Ok,
            tls12: Check::Fail,
            tls13: Check::Unsup,
            body: Check::Ok,
            ping_ms: Some(10),
        });
        r.targets.push(TargetResult {
            name: "p".into(),
            ping_only: true,
            page_only: false,
            http: Check::Skipped,
            tls12: Check::Skipped,
            tls13: Check::Skipped,
            body: Check::Skipped,
            ping_ms: None,
        });
        r.tally();
        assert_eq!((r.ok, r.total), (2, 4));
        assert_eq!(r.avg_ping_ms, Some(10));
        // A page-only site counts once: its download.
        let mut pages = ConfigResult::new("y", "y", false);
        for (name, body) in [("ok.com", Check::Ok), ("cut.com", Check::Fail)] {
            pages.targets.push(TargetResult {
                name: name.into(),
                ping_only: false,
                page_only: true,
                http: Check::Skipped,
                tls12: Check::Skipped,
                tls13: Check::Skipped,
                body,
                ping_ms: None,
            });
        }
        pages.tally();
        assert_eq!((pages.ok, pages.total), (1, 2));
    }

    #[test]
    fn dpi_fallback_parses() {
        let list: Vec<SuiteEntry> = serde_json::from_str(DPI_SUITE_FALLBACK).unwrap();
        assert!(list.len() > 20);
    }
}

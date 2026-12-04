//! Local DNS-over-HTTPS forwarder for selected services ("DoH sets").
//!
//! The svc listens on a loopback address (`127.0.0.1:53`, falling back to
//! `127.0.0.2` / `127.0.0.3` when the port is taken) over UDP and TCP.
//! Windows sends only the chosen domains here: one NRPT rule per enabled
//! set, all pointing at the bound loopback address. Every query is
//! forwarded as is to the DoH server of the set whose domain matches the
//! query name (RFC 8484: the DNS message is the body of a POST with
//! `Content-Type: application/dns-message`), and the answer goes back as
//! is. No DNS parsing is needed beyond the question name and, for the
//! small cache, the TTLs of the answer records.
//!
//! Lifetime rules:
//! - the forwarder runs on its own tokio runtime, so stopping it ends
//!   every task it spawned (same reason as the Telegram bridge);
//! - the NRPT rules are removed on stop, on svc shutdown and, in case the
//!   svc crashed with the rules in place, again at svc start
//!   ([`cleanup_stale_rules`]); a rule left without a listener would make
//!   its domains unresolvable;
//! - the DoH server's own host name is never resolved through ourselves:
//!   it comes from the set's bootstrap IP or is resolved once through the
//!   system resolver before the rules are applied, then pinned with
//!   `reqwest::ClientBuilder::resolve`.
//!
//! The set list lives in `doh_sets.json` next to the settings file; the
//! window edits it and asks the svc to (re)start the forwarder.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

/// Loopback addresses tried in order. NRPT has no port field, so the
/// fallback is another loopback address, not another port.
pub const LISTEN_CANDIDATES: &[Ipv4Addr] = &[
    Ipv4Addr::new(127, 0, 0, 1),
    Ipv4Addr::new(127, 0, 0, 2),
    Ipv4Addr::new(127, 0, 0, 3),
];
/// Answer timeout of the upstream DoH server.
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(5);
/// Limits of the answer cache.
const CACHE_MAX: usize = 4096;
const CACHE_MIN_TTL: u32 = 5;
const CACHE_MAX_TTL: u32 = 600;
const NEGATIVE_TTL: u32 = 30;
/// Classic UDP payload limit without EDNS.
const PLAIN_UDP_LIMIT: usize = 512;
/// Upper bound for the EDNS UDP size we honour.
const EDNS_UDP_CAP: usize = 4096;
/// Limits of the set list (domains end up in an elevated PowerShell
/// command line).
pub const MAX_SETS: usize = 16;
pub const MAX_DOMAINS: usize = 300;
const MAX_NAME_CHARS: usize = 40;
/// Idle timeout of a TCP client connection.
const TCP_IDLE: Duration = Duration::from_secs(10);

const CONFIG_FILE: &str = "doh_sets.json";

// ---------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------

/// One DoH set: the domains that go to one DoH server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DohSet {
    /// Short id, `[a-z0-9-]`, part of the NRPT rule comment.
    pub id: String,
    pub name: String,
    /// `https://host[:port]/path`.
    pub url: String,
    /// Servers tried after `url` when it fails or answers 0.0.0.0, in
    /// order. Smart DNS servers come and go, so a set keeps a few.
    #[serde(default)]
    pub fallback_urls: Vec<String>,
    /// Address of the DoH server's host; empty = resolve it once through
    /// the system resolver at start.
    #[serde(default)]
    pub bootstrap_ip: String,
    #[serde(default)]
    pub domains: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

/// The whole configuration: the master switch and the sets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DohConfig {
    /// Start the forwarder with the svc. Set by start, cleared by a user
    /// stop (not by a shutdown).
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub sets: Vec<DohSet>,
}

impl Default for DohConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            sets: vec![builtin_set()],
        }
    }
}

/// Default DoH server of the built-in set: a Russian "smart DNS" that
/// answers with the addresses of its own proxies for services that block
/// Russia from their side. Such resolvers come and go, so the set carries
/// fallbacks and the user can put fresh addresses in.
pub const BUILTIN_DOH_URL: &str = "https://dns.magicdns.ru/dns-query";

/// Fallbacks of the built-in set, in order (checked 2026-12-04: each
/// answered chatgpt.com with a proxy address).
pub const BUILTIN_FALLBACK_URLS: &[&str] = &[
    "https://dns.wlrus.cfd/dns-query",
    "https://dns.bezmezhau.com/dns-query",
    "https://dns.zapret.moe/dns-query",
    // Answered, but in about 2 s.
    "https://dns.dagami.ru/dns-query",
];

/// Servers earlier versions shipped in the built-in set; a stored set
/// still pointing at one of them gets the current list.
const RETIRED_BUILTIN_URLS: &[&str] = &["https://xbox-dns.ru/dns-query"];

/// Most servers one set may list (the main one included).
pub const MAX_SERVERS: usize = 8;

/// Services closed for Russia from their own side: a plain bypass does
/// not help there, a resolver that answers with proxy addresses does.
pub const BUILTIN_DOMAINS: &[&str] = &[
    // OpenAI / ChatGPT
    "openai.com",
    "chatgpt.com",
    "oaistatic.com",
    "oaiusercontent.com",
    "sora.com",
    // Anthropic / Claude
    "anthropic.com",
    "claude.ai",
    "claude.com",
    // Google AI
    "gemini.google.com",
    "aistudio.google.com",
    "notebooklm.google.com",
    "generativelanguage.googleapis.com",
    "alkalimakersuite-pa.clients6.google.com",
    // Microsoft Copilot
    "copilot.microsoft.com",
    "sydney.bing.com",
    // xAI / Grok
    "grok.com",
    "x.ai",
    // Spotify
    "spotify.com",
    "scdn.co",
    "spotifycdn.com",
    // Twitch
    "twitch.tv",
    "ttvnw.net",
    "jtvnw.net",
    // Notion
    "notion.so",
    "notion.com",
    "notion.site",
    // Others that geo-block Russia
    "elevenlabs.io",
    "canva.com",
    "intel.com",
];

/// Services the set editor offers as ready picks: name and the domains
/// the service needs. Smart DNS servers answer these with proxy
/// addresses; the built-in set covers most of them.
#[allow(dead_code)]
pub const SERVICE_CATALOG: &[(&str, &[&str])] = &[
    ("ChatGPT", &["openai.com", "chatgpt.com", "oaistatic.com", "oaiusercontent.com"]),
    ("Sora", &["sora.com"]),
    ("Claude", &["anthropic.com", "claude.ai", "claude.com"]),
    (
        "Gemini",
        &["gemini.google.com", "aistudio.google.com", "generativelanguage.googleapis.com", "alkalimakersuite-pa.clients6.google.com"],
    ),
    ("NotebookLM", &["notebooklm.google.com"]),
    ("Copilot", &["copilot.microsoft.com", "sydney.bing.com"]),
    ("GitHub Copilot", &["githubcopilot.com", "copilot-proxy.githubusercontent.com"]),
    ("Grok", &["grok.com", "x.ai"]),
    ("Perplexity", &["perplexity.ai"]),
    ("Cursor", &["cursor.com", "cursor.sh"]),
    ("Windsurf", &["windsurf.com", "codeium.com"]),
    ("Midjourney", &["midjourney.com"]),
    ("Suno", &["suno.com", "suno.ai"]),
    ("ElevenLabs", &["elevenlabs.io"]),
    ("Character.AI", &["character.ai"]),
    ("Spotify", &["spotify.com", "scdn.co", "spotifycdn.com"]),
    ("Twitch", &["twitch.tv", "ttvnw.net", "jtvnw.net"]),
    ("Notion", &["notion.so", "notion.com", "notion.site"]),
    ("Canva", &["canva.com"]),
    ("Intel", &["intel.com"]),
];

pub fn builtin_set() -> DohSet {
    DohSet {
        id: "closed".to_owned(),
        name: "Сервисы, закрытые для России".to_owned(),
        url: BUILTIN_DOH_URL.to_owned(),
        fallback_urls: BUILTIN_FALLBACK_URLS.iter().map(|u| (*u).to_owned()).collect(),
        bootstrap_ip: String::new(),
        domains: BUILTIN_DOMAINS.iter().map(|d| (*d).to_owned()).collect(),
        enabled: true,
    }
}

impl DohSet {
    /// Every server of the set, the main one first.
    pub fn servers(&self) -> Vec<String> {
        std::iter::once(self.url.clone())
            .chain(self.fallback_urls.iter().cloned())
            .collect()
    }

    /// Replaces a retired built-in server with the current list.
    fn migrate(&mut self) {
        if RETIRED_BUILTIN_URLS.contains(&self.url.as_str()) {
            let fresh = builtin_set();
            self.url = fresh.url;
            self.bootstrap_ip.clear();
            for url in fresh.fallback_urls {
                if !self.fallback_urls.contains(&url) {
                    self.fallback_urls.push(url);
                }
            }
        }
        self.fallback_urls
            .retain(|u| !RETIRED_BUILTIN_URLS.contains(&u.as_str()));
    }
}

impl DohConfig {
    fn path() -> std::path::PathBuf {
        crate::platform::settings::config_dir().join(CONFIG_FILE)
    }

    /// Reads the set list. A missing file gives the built-in set; entries
    /// that fail validation (the file is user-editable) are dropped.
    pub fn load() -> Self {
        let Ok(text) = std::fs::read_to_string(Self::path()) else {
            return Self::default();
        };
        let Ok(mut config) = serde_json::from_str::<DohConfig>(&text) else {
            return Self::default();
        };
        config.sets = config
            .sets
            .into_iter()
            .map(|mut set| {
                set.migrate();
                set
            })
            .filter_map(|set| validate_set(&set).ok())
            .take(MAX_SETS)
            .collect();
        config
    }

    pub fn save(&self) -> Result<(), String> {
        for set in &self.sets {
            validate_set(set)?;
        }
        let path = Self::path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let text = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        crate::platform::settings::atomic_write(&path, &text)
            .map_err(|e| format!("Не удалось сохранить наборы DoH: {e}"))
    }

    /// Saves the sets from the window. The master switch belongs to the
    /// svc (set on start, cleared by a user stop): the window's copy may
    /// be older, so the stored value is kept. Writing the window's copy
    /// back turned DoH off after the next restart.
    pub fn save_sets(&self) -> Result<(), String> {
        let mut merged = self.clone();
        merged.enabled = Self::load().enabled;
        merged.save()
    }

    /// Changes the stored master switch only.
    fn store_enabled(enabled: bool) {
        let mut config = Self::load();
        if config.enabled != enabled {
            config.enabled = enabled;
            let _ = config.save();
        }
    }

    /// A fresh id that no set uses yet.
    #[allow(dead_code)]
    pub fn new_id(&self) -> String {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let mut n = stamp % 1_000_000;
        loop {
            let id = format!("s{n}");
            if !self.sets.iter().any(|s| s.id == id) {
                return id;
            }
            n += 1;
        }
    }
}

// ---------------------------------------------------------------------
// Validation (everything here may reach an elevated PowerShell command)
// ---------------------------------------------------------------------

/// Lowercase domain without leading/trailing dots or a `*.` prefix; None
/// for anything that is not a plain multi-label host name.
pub fn normalize_domain(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_ascii_lowercase();
    if let Some(rest) = s.strip_prefix("*.") {
        s = rest.to_owned();
    }
    let s = s.trim_matches('.');
    if s.is_empty() || s.len() > 253 || !s.contains('.') {
        return None;
    }
    for label in s.split('.') {
        let ok = !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !ok {
            return None;
        }
    }
    // A bare IPv4 address is not a namespace.
    if s.parse::<Ipv4Addr>().is_ok() {
        return None;
    }
    Some(s.to_owned())
}

/// Splits free text (commas, spaces, new lines) into normalized unique
/// domains. Returns the domains and the pieces that were rejected.
#[allow(dead_code)]
pub fn parse_domains(text: &str) -> (Vec<String>, Vec<String>) {
    let mut good: Vec<String> = Vec::new();
    let mut bad = Vec::new();
    for piece in text.split(|c: char| c == ',' || c == ';' || c.is_whitespace()) {
        if piece.trim().is_empty() {
            continue;
        }
        // Accept pasted URLs: keep only the host.
        let host = piece
            .trim()
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap_or("");
        match normalize_domain(host) {
            Some(domain) if !good.contains(&domain) => good.push(domain),
            Some(_) => {}
            None => bad.push(piece.trim().to_owned()),
        }
    }
    (good, bad)
}

/// Normalized `https://host[:port]/path` of a DoH server.
pub fn normalize_url(raw: &str) -> Result<String, String> {
    let bad = || "Адрес DoH должен выглядеть как https://dns.example.com/dns-query".to_owned();
    let raw = raw.trim();
    let rest = match raw.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => rest,
        Some(_) => return Err("Адрес DoH должен начинаться с https://".into()),
        None => raw,
    };
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, "/dns-query"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if let Some(port) = port {
        if port.parse::<u16>().map_or(true, |p| p == 0) {
            return Err(bad());
        }
    }
    let host = host.to_ascii_lowercase();
    if normalize_domain(&host).is_none() && host.parse::<Ipv4Addr>().is_err() {
        return Err(bad());
    }
    let path = path.strip_suffix("{?dns}").unwrap_or(path);
    let path_ok = path.len() <= 120
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b'~'));
    if !path_ok {
        return Err(bad());
    }
    Ok(match port {
        Some(port) => format!("https://{host}:{port}{path}"),
        None => format!("https://{host}{path}"),
    })
}

/// Host and port of a normalized URL.
fn url_host_port(url: &str) -> (String, u16) {
    let rest = url.strip_prefix("https://").unwrap_or(url);
    let authority = rest.split('/').next().unwrap_or(rest);
    match authority.rsplit_once(':') {
        Some((host, port)) => (host.to_owned(), port.parse().unwrap_or(443)),
        None => (authority.to_owned(), 443),
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Checks one set and returns it normalized.
pub fn validate_set(set: &DohSet) -> Result<DohSet, String> {
    if !valid_id(&set.id) {
        return Err(format!("Неверный идентификатор набора: {}", set.id));
    }
    let name = set.name.trim();
    if name.is_empty() {
        return Err("Укажите название набора".into());
    }
    let name: String = name.chars().take(MAX_NAME_CHARS).collect();
    let url = normalize_url(&set.url)?;
    let mut fallback_urls: Vec<String> = Vec::new();
    for raw in &set.fallback_urls {
        let fallback = normalize_url(raw)?;
        if fallback != url && !fallback_urls.contains(&fallback) {
            fallback_urls.push(fallback);
        }
    }
    if fallback_urls.len() + 1 > MAX_SERVERS {
        return Err(format!("В наборе больше {MAX_SERVERS} серверов DoH"));
    }
    let bootstrap_ip = set.bootstrap_ip.trim().to_owned();
    if !bootstrap_ip.is_empty() && bootstrap_ip.parse::<IpAddr>().is_err() {
        return Err(format!("«{bootstrap_ip}» — не IP-адрес"));
    }
    let mut domains: Vec<String> = Vec::new();
    for raw in &set.domains {
        match normalize_domain(raw) {
            Some(d) if !domains.contains(&d) => domains.push(d),
            Some(_) => {}
            None => return Err(format!("«{raw}» — не доменное имя")),
        }
    }
    if domains.len() > MAX_DOMAINS {
        return Err(format!("В наборе больше {MAX_DOMAINS} доменов"));
    }
    Ok(DohSet {
        id: set.id.clone(),
        name,
        url,
        fallback_urls,
        bootstrap_ip,
        domains,
        enabled: set.enabled,
    })
}

/// Server addresses typed in one field: separated by spaces, commas,
/// semicolons or new lines.
pub fn split_servers(text: &str) -> Vec<String> {
    text.split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

// ---------------------------------------------------------------------
// DNS message helpers
// ---------------------------------------------------------------------

/// The question of a query: lowercase name, type, class and the offset
/// right after the question section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub name: String,
    pub qtype: u16,
    pub qclass: u16,
    pub end: usize,
}

fn be16(msg: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*msg.get(at)?, *msg.get(at + 1)?]))
}

fn be32(msg: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes([
        *msg.get(at)?,
        *msg.get(at + 1)?,
        *msg.get(at + 2)?,
        *msg.get(at + 3)?,
    ]))
}

/// Parses the first question. Compression pointers are not allowed there
/// (nothing precedes the question to point at).
pub fn parse_question(msg: &[u8]) -> Option<Question> {
    if msg.len() < 12 || be16(msg, 4)? == 0 {
        return None;
    }
    let mut pos = 12;
    let mut labels: Vec<String> = Vec::new();
    loop {
        let len = *msg.get(pos)? as usize;
        pos += 1;
        if len == 0 {
            break;
        }
        if len & 0xC0 != 0 || len > 63 {
            return None;
        }
        let label = msg.get(pos..pos + len)?;
        labels.push(String::from_utf8_lossy(label).to_ascii_lowercase());
        pos += len;
        if pos > 12 + 255 {
            return None;
        }
    }
    let qtype = be16(msg, pos)?;
    let qclass = be16(msg, pos + 2)?;
    Some(Question {
        name: labels.join("."),
        qtype,
        qclass,
        end: pos + 4,
    })
}

/// Offset after a (possibly compressed) name.
fn skip_name(msg: &[u8], mut pos: usize) -> Option<usize> {
    loop {
        let len = *msg.get(pos)?;
        if len & 0xC0 == 0xC0 {
            msg.get(pos + 1)?;
            return Some(pos + 2);
        }
        if len & 0xC0 != 0 {
            return None;
        }
        pos += 1;
        if len == 0 {
            return Some(pos);
        }
        pos += len as usize;
    }
}

/// One resource record: type, class, TTL, data range.
struct Record {
    rtype: u16,
    class: u16,
    ttl: u32,
    data: std::ops::Range<usize>,
}

/// Walks the answer, authority and additional sections of a message.
fn records(msg: &[u8]) -> Option<Vec<(usize, Record)>> {
    let q = parse_question(msg)?;
    let qdcount = be16(msg, 4)?;
    if qdcount != 1 {
        return None;
    }
    let counts = [be16(msg, 6)?, be16(msg, 8)?, be16(msg, 10)?];
    let mut pos = q.end;
    let mut out = Vec::new();
    for (section, count) in counts.into_iter().enumerate() {
        for _ in 0..count {
            pos = skip_name(msg, pos)?;
            let rtype = be16(msg, pos)?;
            let class = be16(msg, pos + 2)?;
            let ttl = be32(msg, pos + 4)?;
            let rdlen = be16(msg, pos + 8)? as usize;
            let start = pos + 10;
            let end = start + rdlen;
            if end > msg.len() {
                return None;
            }
            out.push((section, Record { rtype, class, ttl, data: start..end }));
            pos = end;
        }
    }
    Some(out)
}

/// UDP payload size the client advertised in its EDNS OPT record, or 512.
pub fn client_udp_limit(query: &[u8]) -> usize {
    let Some(list) = records(query) else {
        return PLAIN_UDP_LIMIT;
    };
    list.iter()
        .find(|(section, r)| *section == 2 && r.rtype == 41)
        .map(|(_, r)| (r.class as usize).clamp(PLAIN_UDP_LIMIT, EDNS_UDP_CAP))
        .unwrap_or(PLAIN_UDP_LIMIT)
}

/// TTL to cache an answer for: the smallest TTL of the answer and
/// authority records (OPT excluded), clamped; negative answers get a
/// short fixed TTL. None = do not cache.
pub fn cache_ttl(answer: &[u8]) -> Option<u32> {
    let rcode = answer.get(3)? & 0x0F;
    if answer.get(2)? & 0x02 != 0 {
        return None; // truncated
    }
    let list = records(answer)?;
    if rcode == 3 {
        return Some(NEGATIVE_TTL);
    }
    if rcode != 0 {
        return None;
    }
    let min = list
        .iter()
        .filter(|(section, r)| *section < 2 && r.rtype != 41)
        .map(|(_, r)| r.ttl)
        .min();
    Some(match min {
        Some(ttl) => ttl.clamp(CACHE_MIN_TTL, CACHE_MAX_TTL),
        None => NEGATIVE_TTL,
    })
}

/// A copy of `answer` cut down to its header and question with the TC
/// bit set, so the client repeats the query over TCP.
pub fn truncate_for_udp(answer: &[u8]) -> Vec<u8> {
    let Some(q) = parse_question(answer) else {
        let mut out = answer[..answer.len().min(12)].to_vec();
        if out.len() >= 3 {
            out[2] |= 0x02;
        }
        return out;
    };
    let mut out = answer[..q.end].to_vec();
    out[2] |= 0x02; // TC
    out[4..6].copy_from_slice(&1u16.to_be_bytes());
    out[6..12].fill(0); // ANCOUNT, NSCOUNT, ARCOUNT
    out
}

/// SERVFAIL reply to a query (header + question).
pub fn servfail(query: &[u8]) -> Vec<u8> {
    let end = parse_question(query).map_or(query.len().min(12), |q| q.end);
    let mut out = query[..end].to_vec();
    if out.len() < 12 {
        out.resize(12, 0);
    }
    out[2] = 0x80 | (out[2] & 0x01); // QR, keep RD
    out[3] = 0x80 | 0x02; // RA, SERVFAIL
    let qd: u16 = if end > 12 { 1 } else { 0 };
    out[4..6].copy_from_slice(&qd.to_be_bytes());
    out[6..12].fill(0);
    out
}

/// A recursive query for `name` (used by the test).
pub fn build_query(name: &str, qtype: u16, id: u16) -> Vec<u8> {
    let mut msg = Vec::with_capacity(32 + name.len());
    msg.extend_from_slice(&id.to_be_bytes());
    msg.extend_from_slice(&[0x01, 0x00]); // RD
    msg.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]);
    for label in name.trim_matches('.').split('.') {
        msg.push(label.len() as u8);
        msg.extend_from_slice(label.as_bytes());
    }
    msg.push(0);
    msg.extend_from_slice(&qtype.to_be_bytes());
    msg.extend_from_slice(&1u16.to_be_bytes());
    msg
}

/// IPv4 and IPv6 addresses in the answer section.
pub fn answer_addresses(answer: &[u8]) -> Vec<String> {
    let Some(list) = records(answer) else {
        return Vec::new();
    };
    list.iter()
        .filter(|(section, r)| *section == 0 && r.class == 1)
        .filter_map(|(_, r)| {
            let data = &answer[r.data.clone()];
            match (r.rtype, data.len()) {
                (1, 4) => Some(Ipv4Addr::new(data[0], data[1], data[2], data[3]).to_string()),
                (28, 16) => {
                    let bytes: [u8; 16] = data.try_into().ok()?;
                    Some(std::net::Ipv6Addr::from(bytes).to_string())
                }
                _ => None,
            }
        })
        .collect()
}

fn rcode(answer: &[u8]) -> u8 {
    answer.get(3).map_or(2, |b| b & 0x0F)
}

/// Whether an answer is worth returning rather than asking the next
/// server: not SERVFAIL/REFUSED and not the "0.0.0.0" a dead or
/// blocking smart DNS gives (xbox-dns.ru did that in 2026-12).
pub fn usable_answer(answer: &[u8]) -> bool {
    if matches!(rcode(answer), 2 | 5) {
        return false;
    }
    let addresses = answer_addresses(answer);
    addresses.is_empty() || addresses.iter().any(|a| a != "0.0.0.0" && a != "::")
}

/// Index of the set whose domain matches `name`: the name itself or a
/// subdomain of it; the longest matching domain wins.
pub fn pick_route(name: &str, routes: &[(String, usize)]) -> Option<usize> {
    let name = name.trim_end_matches('.');
    routes
        .iter()
        .filter(|(domain, _)| {
            name == domain
                || (name.len() > domain.len()
                    && name.ends_with(domain.as_str())
                    && name.as_bytes()[name.len() - domain.len() - 1] == b'.')
        })
        .max_by_key(|(domain, _)| domain.len())
        .map(|(_, index)| *index)
}

// ---------------------------------------------------------------------
// Status reported to the window
// ---------------------------------------------------------------------

/// Result of one test query.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DohTestResult {
    pub name: String,
    /// Set the name was routed to.
    pub set_name: String,
    pub ms: u64,
    /// Server that gave the answer (or the last one tried).
    #[serde(default)]
    pub server: String,
    pub addresses: Vec<String>,
    /// None = the server answered; otherwise what went wrong.
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DohStatus {
    pub running: bool,
    /// Address Windows sends the chosen domains to, e.g. "127.0.0.1".
    #[serde(default)]
    pub listen: Option<String>,
    /// Names of the sets in effect.
    #[serde(default)]
    pub sets: Vec<String>,
    #[serde(default)]
    pub domains: usize,
    #[serde(default)]
    pub queries: u64,
    #[serde(default)]
    pub cache_hits: u64,
    #[serde(default)]
    pub failures: u64,
    #[serde(default)]
    pub uptime_secs: u64,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_test: Option<DohTestResult>,
}

// ---------------------------------------------------------------------
// The forwarder
// ---------------------------------------------------------------------

/// One DoH server with a client pinned to its address.
struct Server {
    url: String,
    client: reqwest::Client,
}

/// The servers of one set; `preferred` is the one that answered last,
/// tried first next time.
struct Upstream {
    name: String,
    servers: Vec<Server>,
    preferred: std::sync::atomic::AtomicUsize,
}

impl Upstream {
    /// Asks the servers starting from the preferred one; the first
    /// usable answer wins. Err carries the last failure.
    async fn exchange(&self, query: &[u8]) -> Result<Vec<u8>, String> {
        let count = self.servers.len();
        let first = self.preferred.load(Ordering::Relaxed) % count.max(1);
        let mut last_error = "no DoH servers".to_owned();
        let mut fallback_answer = None;
        for step in 0..count {
            let index = (first + step) % count;
            let server = &self.servers[index];
            match doh_exchange(&server.client, &server.url, query).await {
                Ok(answer) if usable_answer(&answer) => {
                    self.preferred.store(index, Ordering::Relaxed);
                    return Ok(answer);
                }
                Ok(answer) => {
                    last_error = format!("DoH {}: unusable answer (rcode {})", server.url, rcode(&answer));
                    fallback_answer.get_or_insert(answer);
                }
                Err(e) => last_error = e,
            }
        }
        // Every server failed; a real answer (even 0.0.0.0) beats SERVFAIL.
        fallback_answer.ok_or(last_error)
    }
}

#[derive(Default)]
struct Stats {
    queries: AtomicU64,
    cache_hits: AtomicU64,
    failures: AtomicU64,
}

struct CacheEntry {
    answer: Vec<u8>,
    expires: Instant,
}

/// What the query tasks share.
struct Shared {
    upstreams: Vec<Upstream>,
    routes: Vec<(String, usize)>,
    cache: Mutex<HashMap<(String, u16, u16), CacheEntry>>,
    stats: Arc<Stats>,
    last_error: Arc<Mutex<Option<String>>>,
}

struct Running {
    runtime: tokio::runtime::Runtime,
    listen: Ipv4Addr,
    sets: Vec<String>,
    domains: usize,
    started: Instant,
}

/// Logger the svc installs: (level, message).
type LogFn = Box<dyn Fn(&str, &str) + Send + Sync>;

pub struct DohService {
    running: Mutex<Option<Running>>,
    stats: Arc<Stats>,
    last_error: Arc<Mutex<Option<String>>>,
    last_test: Mutex<Option<DohTestResult>>,
    log: Mutex<Option<LogFn>>,
    /// Serializes start/stop (each runs PowerShell for a while).
    op: Mutex<()>,
}

static SERVICE: OnceLock<DohService> = OnceLock::new();

/// The svc-wide forwarder.
pub fn global() -> &'static DohService {
    SERVICE.get_or_init(|| DohService {
        running: Mutex::new(None),
        stats: Arc::new(Stats::default()),
        last_error: Arc::new(Mutex::new(None)),
        last_test: Mutex::new(None),
        log: Mutex::new(None),
        op: Mutex::new(()),
    })
}

/// Pinned socket address of a DoH server's host: the bootstrap IP, the
/// host itself when it is an IP, or one system lookup.
/// The set's bootstrap IP belongs to its main server only.
fn pin_address(set: &DohSet, url: &str) -> Result<Option<SocketAddr>, String> {
    let (host, port) = url_host_port(url);
    if url == set.url {
        if let Ok(ip) = set.bootstrap_ip.trim().parse::<IpAddr>() {
            return Ok(Some(SocketAddr::new(ip, port)));
        }
    }
    if host.parse::<IpAddr>().is_ok() {
        return Ok(None);
    }
    let addrs: Vec<SocketAddr> = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| format!("Не удалось найти адрес {host}: {e}. Укажите IP сервера в наборе «{}».", set.name))?
        .collect();
    addrs
        .iter()
        .find(|a| a.is_ipv4())
        .or_else(|| addrs.first())
        .copied()
        .map(Some)
        .ok_or_else(|| format!("У {host} нет адресов. Укажите IP сервера в наборе «{}».", set.name))
}

fn build_client(url: &str, pinned: Option<SocketAddr>) -> Result<reqwest::Client, String> {
    let (host, _) = url_host_port(url);
    let mut builder = reqwest::Client::builder()
        .timeout(UPSTREAM_TIMEOUT)
        .connect_timeout(Duration::from_secs(4))
        .pool_idle_timeout(Duration::from_secs(60))
        .no_proxy()
        .user_agent(concat!("zapret2-doh/", env!("CARGO_PKG_VERSION")));
    if let Some(addr) = pinned {
        builder = builder.resolve(&host, addr);
    }
    builder.build().map_err(|e| format!("DoH client: {e}"))
}

/// Sends one DNS message to a DoH server and returns its answer.
async fn doh_exchange(client: &reqwest::Client, url: &str, query: &[u8]) -> Result<Vec<u8>, String> {
    // RFC 8484 4.1: the DNS ID SHOULD be 0 in DoH requests; the caller
    // puts the client's ID back.
    let mut body = query.to_vec();
    if body.len() >= 2 {
        body[0] = 0;
        body[1] = 0;
    }
    let response = client
        .post(url)
        .header("content-type", "application/dns-message")
        .header("accept", "application/dns-message")
        .body(body)
        .send()
        .await
        .map_err(|e| format!("DoH {url}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("DoH {url}: HTTP {}", response.status().as_u16()));
    }
    let bytes = response.bytes().await.map_err(|e| format!("DoH {url}: {e}"))?;
    if bytes.len() < 12 || bytes.len() > 65535 {
        return Err(format!("DoH {url}: bad answer ({} bytes)", bytes.len()));
    }
    Ok(bytes.to_vec())
}

impl Shared {
    /// Answers one query (with the client's ID).
    async fn answer(&self, query: &[u8]) -> Vec<u8> {
        self.stats.queries.fetch_add(1, Ordering::Relaxed);
        let Some(question) = parse_question(query) else {
            self.stats.failures.fetch_add(1, Ordering::Relaxed);
            return servfail(query);
        };
        let id = [query[0], query[1]];
        let key = (question.name.clone(), question.qtype, question.qclass);
        {
            let mut cache = self.cache.lock();
            if let Some(entry) = cache.get(&key) {
                if entry.expires > Instant::now() {
                    self.stats.cache_hits.fetch_add(1, Ordering::Relaxed);
                    let mut answer = entry.answer.clone();
                    answer[0] = id[0];
                    answer[1] = id[1];
                    return answer;
                }
                cache.remove(&key);
            }
        }
        // NRPT sends only our namespaces; anything else (should not
        // happen) goes to the first set.
        let index = pick_route(&question.name, &self.routes).unwrap_or(0);
        let Some(upstream) = self.upstreams.get(index) else {
            self.stats.failures.fetch_add(1, Ordering::Relaxed);
            return servfail(query);
        };
        match upstream.exchange(query).await {
            Ok(mut answer) => {
                answer[0] = id[0];
                answer[1] = id[1];
                let ttl = if usable_answer(&answer) { cache_ttl(&answer) } else { None };
                if let Some(ttl) = ttl {
                    let mut cache = self.cache.lock();
                    if cache.len() >= CACHE_MAX {
                        let now = Instant::now();
                        cache.retain(|_, e| e.expires > now);
                        if cache.len() >= CACHE_MAX {
                            cache.clear();
                        }
                    }
                    cache.insert(
                        key,
                        CacheEntry {
                            answer: answer.clone(),
                            expires: Instant::now() + Duration::from_secs(ttl as u64),
                        },
                    );
                }
                answer
            }
            Err(error) => {
                self.stats.failures.fetch_add(1, Ordering::Relaxed);
                *self.last_error.lock() = Some(format!("{} ({}): {error}", question.name, upstream.name));
                servfail(query)
            }
        }
    }
}

async fn serve_udp(socket: std::net::UdpSocket, shared: Arc<Shared>) {
    let socket = match tokio::net::UdpSocket::from_std(socket) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            *shared.last_error.lock() = Some(format!("UDP: {e}"));
            return;
        }
    };
    let mut buf = vec![0u8; 4096];
    loop {
        let (len, peer) = match socket.recv_from(&mut buf).await {
            Ok(v) => v,
            // Windows reports ICMP port-unreachable of an earlier reply as
            // a receive error (WSAECONNRESET); keep serving.
            Err(_) => continue,
        };
        let query = buf[..len].to_vec();
        let socket = socket.clone();
        let shared = shared.clone();
        tokio::spawn(async move {
            let limit = client_udp_limit(&query);
            let mut answer = shared.answer(&query).await;
            if answer.len() > limit {
                answer = truncate_for_udp(&answer);
            }
            let _ = socket.send_to(&answer, peer).await;
        });
    }
}

async fn serve_tcp(listener: std::net::TcpListener, shared: Arc<Shared>) {
    let listener = match tokio::net::TcpListener::from_std(listener) {
        Ok(l) => l,
        Err(e) => {
            *shared.last_error.lock() = Some(format!("TCP: {e}"));
            return;
        }
    };
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let shared = shared.clone();
        tokio::spawn(async move {
            let _ = tcp_client(stream, shared).await;
        });
    }
}

async fn tcp_client(mut stream: tokio::net::TcpStream, shared: Arc<Shared>) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    loop {
        let mut len = [0u8; 2];
        match tokio::time::timeout(TCP_IDLE, stream.read_exact(&mut len)).await {
            Ok(Ok(_)) => {}
            _ => return Ok(()),
        }
        let len = u16::from_be_bytes(len) as usize;
        let mut query = vec![0u8; len];
        tokio::time::timeout(TCP_IDLE, stream.read_exact(&mut query))
            .await
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))??;
        let answer = shared.answer(&query).await;
        let mut out = Vec::with_capacity(answer.len() + 2);
        out.extend_from_slice(&(answer.len() as u16).to_be_bytes());
        out.extend_from_slice(&answer);
        stream.write_all(&out).await?;
    }
}

/// Binds UDP and TCP port 53 on the first free loopback candidate.
fn bind_loopback() -> Result<(Ipv4Addr, std::net::UdpSocket, std::net::TcpListener), String> {
    let mut errors = Vec::new();
    for ip in LISTEN_CANDIDATES {
        let addr = SocketAddr::new(IpAddr::V4(*ip), 53);
        let udp = match std::net::UdpSocket::bind(addr) {
            Ok(s) => s,
            Err(e) => {
                errors.push(format!("{addr} UDP: {e}"));
                continue;
            }
        };
        let tcp = match std::net::TcpListener::bind(addr) {
            Ok(s) => s,
            Err(e) => {
                errors.push(format!("{addr} TCP: {e}"));
                continue;
            }
        };
        if udp.set_nonblocking(true).is_err() || tcp.set_nonblocking(true).is_err() {
            errors.push(format!("{addr}: cannot switch to non-blocking mode"));
            continue;
        }
        return Ok((*ip, udp, tcp));
    }
    Err(format!(
        "Порт 53 занят на всех адресах петли ({}). Его держит другой DNS-сервер (Docker, общий доступ к интернету и т. п.).",
        errors.join("; ")
    ))
}

/// Removes NRPT rules left by a previous run (a crash leaves them
/// pointing at a dead listener). Called at svc start.
pub fn cleanup_stale_rules() {
    if let Err(e) = crate::platform::dns::clear_doh_set_rules() {
        global().log("warn", &format!("DoH: cannot remove stale NRPT rules: {e}"));
    }
}

impl DohService {
    /// Installs the svc logger.
    pub fn set_logger(&self, log: impl Fn(&str, &str) + Send + Sync + 'static) {
        *self.log.lock() = Some(Box::new(log));
    }

    fn log(&self, level: &str, message: &str) {
        if let Some(log) = self.log.lock().as_ref() {
            log(level, message);
        }
    }

    pub fn status(&self) -> DohStatus {
        let running = self.running.lock();
        let mut status = DohStatus {
            running: running.is_some(),
            queries: self.stats.queries.load(Ordering::Relaxed),
            cache_hits: self.stats.cache_hits.load(Ordering::Relaxed),
            failures: self.stats.failures.load(Ordering::Relaxed),
            last_error: self.last_error.lock().clone(),
            last_test: self.last_test.lock().clone(),
            ..DohStatus::default()
        };
        if let Some(run) = running.as_ref() {
            status.listen = Some(run.listen.to_string());
            status.sets = run.sets.clone();
            status.domains = run.domains;
            status.uptime_secs = run.started.elapsed().as_secs();
        }
        status
    }

    /// Starts (or restarts with the current set list) the forwarder and
    /// applies the NRPT rules. Blocking: run it off the async workers.
    pub fn start(&self) -> Result<DohStatus, String> {
        let _op = self.op.lock();
        self.stop_locked();
        let result = self.start_locked();
        match &result {
            Ok(()) => {
                *self.last_error.lock() = None;
                DohConfig::store_enabled(true);
            }
            Err(e) => {
                *self.last_error.lock() = Some(e.clone());
                self.log("error", &format!("DoH: start failed: {e}"));
                // Nothing listens now: rules of an earlier run must not
                // keep sending the chosen domains to a dead port.
                let _ = crate::platform::dns::clear_doh_set_rules();
            }
        }
        result.map(|()| self.status())
    }

    fn start_locked(&self) -> Result<(), String> {
        let config = DohConfig::load();
        let sets: Vec<DohSet> = config
            .sets
            .into_iter()
            .filter(|s| s.enabled && !s.domains.is_empty())
            .collect();
        if sets.is_empty() {
            return Err("Нет включённых наборов с доменами".into());
        }
        // Rules left by a crashed run point at a dead listener. That only
        // hurts the lookups below when a DoH host itself falls under a set
        // domain; otherwise the rule script further down replaces the old
        // rules anyway, and one PowerShell start (seconds) is saved.
        let all_routes: Vec<(String, usize)> = sets
            .iter()
            .enumerate()
            .flat_map(|(i, s)| s.domains.iter().map(move |d| (d.clone(), i)))
            .collect();
        let server_under_rule = sets
            .iter()
            .flat_map(|s| s.servers())
            .any(|url| pick_route(&url_host_port(&url).0, &all_routes).is_some());
        if server_under_rule {
            crate::platform::dns::clear_doh_set_rules()?;
        }

        let mut upstreams = Vec::new();
        let mut routes = Vec::new();
        for (index, set) in sets.iter().enumerate() {
            // A server whose host cannot be found is skipped; the set
            // fails only when none is left.
            let mut servers = Vec::new();
            let mut first_error = None;
            // All hosts are looked up at once: a slow or dead name must
            // not hold the others back.
            let urls = set.servers();
            let prepared: Vec<Result<reqwest::Client, String>> = std::thread::scope(|scope| {
                let handles: Vec<_> = urls
                    .iter()
                    .map(|url| scope.spawn(move || pin_address(set, url).and_then(|pinned| build_client(url, pinned))))
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap_or_else(|_| Err("lookup thread failed".to_owned())))
                    .collect()
            });
            for (url, outcome) in urls.into_iter().zip(prepared) {
                match outcome {
                    Ok(client) => servers.push(Server { url, client }),
                    Err(e) => {
                        self.log("warn", &format!("DoH: {url} skipped: {e}"));
                        first_error.get_or_insert(e);
                    }
                }
            }
            if servers.is_empty() {
                return Err(first_error.unwrap_or_else(|| format!("В наборе «{}» нет серверов", set.name)));
            }
            upstreams.push(Upstream {
                name: set.name.clone(),
                servers,
                preferred: std::sync::atomic::AtomicUsize::new(0),
            });
            for domain in &set.domains {
                routes.push((domain.clone(), index));
            }
        }

        let (listen, udp, tcp) = bind_loopback()?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("doh-forwarder")
            .enable_all()
            .build()
            .map_err(|e| format!("cannot create the DoH runtime: {e}"))?;
        let shared = Arc::new(Shared {
            upstreams,
            routes,
            cache: Mutex::new(HashMap::new()),
            stats: self.stats.clone(),
            last_error: self.last_error.clone(),
        });
        runtime.spawn(serve_udp(udp, shared.clone()));
        runtime.spawn(serve_tcp(tcp, shared));

        let rules: Vec<(String, Vec<String>)> = sets
            .iter()
            .map(|s| (s.id.clone(), s.domains.clone()))
            .collect();
        if let Err(e) = crate::platform::dns::apply_doh_set_rules(&rules, &listen.to_string()) {
            runtime.shutdown_background();
            let _ = crate::platform::dns::clear_doh_set_rules();
            return Err(e);
        }
        let domains = rules.iter().map(|(_, d)| d.len()).sum();
        self.log(
            "info",
            &format!(
                "DoH: forwarding {domains} domains of {} set(s) via {listen}:53",
                sets.len()
            ),
        );
        *self.running.lock() = Some(Running {
            runtime,
            listen,
            sets: sets.iter().map(|s| s.name.clone()).collect(),
            domains,
            started: Instant::now(),
        });
        Ok(())
    }

    /// Stops the forwarder and removes its NRPT rules. `user` = the user
    /// turned it off (the autostart flag is cleared); a shutdown keeps it.
    /// Blocking.
    pub fn stop(&self, user: bool) {
        let _op = self.op.lock();
        self.stop_locked();
        if user {
            DohConfig::store_enabled(false);
        }
    }

    fn stop_locked(&self) {
        let run = self.running.lock().take();
        if let Some(run) = run {
            // Rules first: queries must not hit a closed port.
            if let Err(e) = crate::platform::dns::clear_doh_set_rules() {
                self.log("warn", &format!("DoH: cannot remove NRPT rules: {e}"));
            }
            run.runtime.shutdown_background();
            self.log("info", "DoH: stopped");
        }
    }

    /// Resolves `name` through the set it routes to (or `set_id`),
    /// straight over DoH, and reports the time. Works whether or not the
    /// forwarder runs.
    pub async fn test(&self, name: &str, set_id: Option<&str>) -> Result<DohStatus, String> {
        let name = normalize_domain(name).ok_or_else(|| format!("«{name}» — не доменное имя"))?;
        let config = DohConfig::load();
        let sets: Vec<&DohSet> = config.sets.iter().filter(|s| s.enabled || set_id.is_some()).collect();
        let set = match set_id {
            Some(id) => sets.iter().find(|s| s.id == id).copied(),
            None => {
                let routes: Vec<(String, usize)> = sets
                    .iter()
                    .enumerate()
                    .flat_map(|(i, s)| s.domains.iter().map(move |d| (d.clone(), i)))
                    .collect();
                pick_route(&name, &routes).or(if sets.is_empty() { None } else { Some(0) }).map(|i| sets[i])
            }
        }
        .ok_or_else(|| "Нет набора для проверки".to_owned())?
        .clone();

        let result = query_set(&name, &set).await?;
        *self.last_test.lock() = Some(result);
        Ok(self.status())
    }
}

/// Asks the servers of `set` for the IPv4 address of `name`, in order
/// like the forwarder: the first good answer is reported, otherwise the
/// last server's outcome. Needs no running forwarder and no rights, so
/// the window can check a set that is not saved yet.
pub async fn query_set(name: &str, set: &DohSet) -> Result<DohTestResult, String> {
    let name = name.to_owned();
    let query = build_query(&name, 1, 0x5a5a);
    let mut result = DohTestResult { name: name.clone(), set_name: set.name.clone(), ..Default::default() };
    for url in set.servers() {
        let started = Instant::now();
        let pinned = {
            let set = set.clone();
            let url = url.clone();
            tokio::task::spawn_blocking(move || pin_address(&set, &url))
                .await
                .map_err(|e| e.to_string())?
        };
        let outcome = match pinned.and_then(|pinned| build_client(&url, pinned)) {
            Ok(client) => doh_exchange(&client, &url, &query).await,
            Err(e) => Err(e),
        };
        let ms = started.elapsed().as_millis() as u64;
        result = match outcome {
            Ok(answer) => {
                let addresses = answer_addresses(&answer);
                let error = match rcode(&answer) {
                    _ if !usable_answer(&answer) && rcode(&answer) == 0 => {
                        Some("Сервер ответил 0.0.0.0 — не работает".to_owned())
                    }
                    0 if addresses.is_empty() => Some("Сервер ответил без адресов".to_owned()),
                    0 => None,
                    3 => Some("Сервер ответил: такого имени нет".to_owned()),
                    code => Some(format!("Сервер ответил ошибкой (код {code})")),
                };
                DohTestResult { name: name.clone(), set_name: set.name.clone(), ms, server: url, addresses, error }
            }
            Err(e) => DohTestResult {
                name: name.clone(),
                set_name: set.name.clone(),
                ms,
                server: url,
                addresses: Vec::new(),
                error: Some(e),
            },
        };
        if result.error.is_none() {
            break;
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer_with(name: &str, ttls: &[u32], tail: &[u8]) -> Vec<u8> {
        let mut msg = build_query(name, 1, 7);
        msg[2] = 0x81;
        msg[3] = 0x80;
        msg[6..8].copy_from_slice(&(ttls.len() as u16).to_be_bytes());
        for (i, ttl) in ttls.iter().enumerate() {
            msg.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1]);
            msg.extend_from_slice(&ttl.to_be_bytes());
            msg.extend_from_slice(&[0, 4, 10, 0, 0, i as u8 + 1]);
        }
        msg.extend_from_slice(tail);
        msg
    }

    #[test]
    fn question_is_parsed_lowercase() {
        let q = build_query("Chat.OpenAI.com", 28, 1);
        let parsed = parse_question(&q).unwrap();
        assert_eq!(parsed.name, "chat.openai.com");
        assert_eq!(parsed.qtype, 28);
        assert_eq!(parsed.qclass, 1);
        assert_eq!(parsed.end, q.len());
    }

    #[test]
    fn broken_questions_are_rejected() {
        assert!(parse_question(&[0; 5]).is_none());
        let mut q = build_query("a.com", 1, 1);
        q[4] = 0;
        q[5] = 0; // QDCOUNT 0
        assert!(parse_question(&q).is_none());
        let mut q = build_query("a.com", 1, 1);
        q[12] = 0xC0; // pointer in the question
        assert!(parse_question(&q).is_none());
        let q = build_query("a.com", 1, 1);
        assert!(parse_question(&q[..q.len() - 3]).is_none());
    }

    #[test]
    fn routes_match_suffix_and_longest_wins() {
        let routes = vec![
            ("google.com".to_owned(), 0),
            ("gemini.google.com".to_owned(), 1),
            ("openai.com".to_owned(), 2),
        ];
        assert_eq!(pick_route("gemini.google.com", &routes), Some(1));
        assert_eq!(pick_route("a.gemini.google.com.", &routes), Some(1));
        assert_eq!(pick_route("mail.google.com", &routes), Some(0));
        assert_eq!(pick_route("openai.com", &routes), Some(2));
        assert_eq!(pick_route("notopenai.com", &routes), None);
        assert_eq!(pick_route("com", &routes), None);
    }

    #[test]
    fn udp_limit_follows_edns() {
        let q = build_query("a.com", 1, 1);
        assert_eq!(client_udp_limit(&q), 512);
        let mut q = build_query("a.com", 1, 1);
        q[10..12].copy_from_slice(&1u16.to_be_bytes());
        // OPT: root name, type 41, class = UDP size 1232, ttl 0, rdlen 0.
        q.extend_from_slice(&[0, 0, 41, 0x04, 0xD0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(client_udp_limit(&q), 1232);
    }

    #[test]
    fn truncation_keeps_question_and_sets_tc() {
        let answer = answer_with("big.example.com", &[60; 40], &[]);
        assert!(answer.len() > 512);
        let cut = truncate_for_udp(&answer);
        assert_eq!(cut[2] & 0x02, 0x02);
        assert_eq!(&cut[6..12], &[0; 6]);
        assert_eq!(parse_question(&cut).unwrap().name, "big.example.com");
        assert_eq!(cut.len(), parse_question(&answer).unwrap().end);
    }

    #[test]
    fn cache_ttl_is_min_and_clamped() {
        assert_eq!(cache_ttl(&answer_with("a.com", &[300, 120], &[])), Some(120));
        assert_eq!(cache_ttl(&answer_with("a.com", &[1], &[])), Some(CACHE_MIN_TTL));
        assert_eq!(cache_ttl(&answer_with("a.com", &[86400], &[])), Some(CACHE_MAX_TTL));
        let mut nx = answer_with("a.com", &[], &[]);
        nx[3] = 0x83;
        assert_eq!(cache_ttl(&nx), Some(NEGATIVE_TTL));
        let mut fail = answer_with("a.com", &[], &[]);
        fail[3] = 0x82;
        assert_eq!(cache_ttl(&fail), None);
        // Garbage after the records does not parse.
        let mut broken = answer_with("a.com", &[60], &[]);
        broken.truncate(broken.len() - 2);
        assert_eq!(cache_ttl(&broken), None);
    }

    #[test]
    fn addresses_are_read_from_answer() {
        let answer = answer_with("a.com", &[60, 60], &[]);
        assert_eq!(answer_addresses(&answer), vec!["10.0.0.1", "10.0.0.2"]);
    }

    #[test]
    fn servfail_echoes_question() {
        let q = build_query("x.org", 1, 0x1234);
        let reply = servfail(&q);
        assert_eq!(&reply[0..2], &[0x12, 0x34]);
        assert_eq!(reply[2] & 0x80, 0x80);
        assert_eq!(reply[3] & 0x0F, 2);
        assert_eq!(parse_question(&reply).unwrap().name, "x.org");
        assert_eq!(servfail(&[1, 2, 3]).len(), 12);
    }

    #[test]
    fn domains_are_validated() {
        assert_eq!(normalize_domain(" *.ChatGPT.com. ").as_deref(), Some("chatgpt.com"));
        assert_eq!(normalize_domain(".openai.com").as_deref(), Some("openai.com"));
        for bad in ["", "localhost", "a b.com", "evil.com'; rm", "1.2.3.4", "-a.com", "a..com", "ex$.com"] {
            assert!(normalize_domain(bad).is_none(), "{bad}");
        }
        let (good, bad) = parse_domains("chatgpt.com, https://claude.ai/new\nbad'quote.com openai.com chatgpt.com");
        assert_eq!(good, vec!["chatgpt.com", "claude.ai", "openai.com"]);
        assert_eq!(bad, vec!["bad'quote.com"]);
    }

    #[test]
    fn urls_are_validated() {
        assert_eq!(normalize_url("xbox-dns.ru").unwrap(), "https://xbox-dns.ru/dns-query");
        assert_eq!(
            normalize_url("HTTPS://Dns.Example.com:8443/q{?dns}").unwrap(),
            "https://dns.example.com:8443/q"
        );
        assert_eq!(normalize_url("https://1.1.1.1/dns-query").unwrap(), "https://1.1.1.1/dns-query");
        for bad in [
            "http://dns.example.com/dns-query",
            "https://dns.example.com/q'; Remove-Item",
            "https://dns example.com/",
            "https://dns.example.com:0/",
            "https://dns.example.com/q?x=1",
        ] {
            assert!(normalize_url(bad).is_err(), "{bad}");
        }
        assert_eq!(url_host_port("https://a.com:8443/x"), ("a.com".to_owned(), 8443));
        assert_eq!(url_host_port("https://a.com/x"), ("a.com".to_owned(), 443));
    }

    #[test]
    fn sets_are_validated() {
        let ok = validate_set(&builtin_set()).unwrap();
        assert_eq!(ok.domains.len(), BUILTIN_DOMAINS.len());
        let mut bad = builtin_set();
        bad.id = "Bad Id".into();
        assert!(validate_set(&bad).is_err());
        let mut bad = builtin_set();
        bad.bootstrap_ip = "1.2.3".into();
        assert!(validate_set(&bad).is_err());
        let mut bad = builtin_set();
        bad.domains.push("x'y.com".into());
        assert!(validate_set(&bad).is_err());
        let mut bad = builtin_set();
        bad.name = "  ".into();
        assert!(validate_set(&bad).is_err());
    }

    #[test]
    fn config_round_trips_and_defaults() {
        let config = DohConfig::default();
        assert!(!config.enabled);
        assert_eq!(config.sets.len(), 1);
        let text = serde_json::to_string(&config).unwrap();
        assert_eq!(serde_json::from_str::<DohConfig>(&text).unwrap(), config);
        let partial: DohConfig =
            serde_json::from_str(r#"{"sets":[{"id":"a","name":"A","url":"https://a.com/dns-query"}]}"#).unwrap();
        assert!(partial.sets[0].enabled && partial.sets[0].domains.is_empty());
    }

    /// Network check of public smart DNS servers through the same client
    /// the forwarder uses:
    /// `cargo test doh_servers_answer -- --ignored --nocapture`
    /// (DOH_URLS="url url ..." checks other servers).
    #[tokio::test]
    #[ignore]
    async fn doh_servers_answer() {
        let urls = std::env::var("DOH_URLS").unwrap_or_else(|_| builtin_set().servers().join(" "));
        for url in urls.split_whitespace() {
            let url = normalize_url(url).unwrap();
            let set = DohSet { url: url.clone(), fallback_urls: Vec::new(), ..builtin_set() };
            let pinned = tokio::task::spawn_blocking({
                let (set, url) = (set.clone(), url.clone());
                move || pin_address(&set, &url)
            })
            .await
            .unwrap();
            let started = Instant::now();
            let outcome = match pinned {
                Ok(pinned) => {
                    let client = build_client(&url, pinned).unwrap();
                    doh_exchange(&client, &url, &build_query("chatgpt.com", 1, 1))
                        .await
                        .map(|a| format!("rcode={} {:?} usable={}", rcode(&a), answer_addresses(&a), usable_answer(&a)))
                }
                Err(e) => Err(e),
            };
            println!("{url:45} {:5}ms {outcome:?}", started.elapsed().as_millis());
        }
    }

    #[test]
    fn zero_answers_are_not_usable() {
        let good = answer_with("a.com", &[60], &[]);
        assert!(usable_answer(&good));
        let mut zero = build_query("a.com", 1, 7);
        zero[2] = 0x81;
        zero[3] = 0x80;
        zero[7] = 1;
        zero.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 0, 0, 0, 0]);
        assert!(!usable_answer(&zero));
        let mut servfail_answer = good.clone();
        servfail_answer[3] = 0x82;
        assert!(!usable_answer(&servfail_answer));
        let mut nxdomain = build_query("a.com", 1, 7);
        nxdomain[2] = 0x81;
        nxdomain[3] = 0x83;
        assert!(usable_answer(&nxdomain));
    }

    #[test]
    fn retired_builtin_server_is_replaced() {
        let mut set = DohSet {
            url: "https://xbox-dns.ru/dns-query".into(),
            fallback_urls: vec!["https://my.dns/dns-query".into()],
            bootstrap_ip: "1.2.3.4".into(),
            ..builtin_set()
        };
        set.migrate();
        assert_eq!(set.url, BUILTIN_DOH_URL);
        assert!(set.bootstrap_ip.is_empty());
        assert_eq!(set.fallback_urls[0], "https://my.dns/dns-query");
        assert_eq!(set.fallback_urls.len(), 1 + BUILTIN_FALLBACK_URLS.len());
        let mut own = DohSet { url: "https://my.dns/dns-query".into(), fallback_urls: vec![], ..builtin_set() };
        own.migrate();
        assert_eq!(own.url, "https://my.dns/dns-query");
        assert!(own.fallback_urls.is_empty());
    }

    #[test]
    fn fallbacks_are_normalized_and_deduped() {
        let set = DohSet {
            fallback_urls: vec!["dns.a.ru".into(), "https://dns.a.ru/dns-query".into(), BUILTIN_DOH_URL.into()],
            ..builtin_set()
        };
        let checked = validate_set(&set).unwrap();
        assert_eq!(checked.fallback_urls, vec!["https://dns.a.ru/dns-query".to_owned()]);
        assert_eq!(split_servers("a.ru, b.ru;c.ru\nd.ru"), vec!["a.ru", "b.ru", "c.ru", "d.ru"]);
        let bad = DohSet { fallback_urls: vec!["http://x.ru".into()], ..builtin_set() };
        assert!(validate_set(&bad).is_err());
    }
}

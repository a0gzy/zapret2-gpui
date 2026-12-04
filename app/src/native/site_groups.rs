//! User-defined site groups: a named set of domains and addresses with
//! its own desync chain.
//!
//! A generated config has fixed profiles (YouTube, Discord, the general
//! lists). A group adds one more profile in front of them, so a game or
//! a service that needs a different chain than "the rest" gets it without
//! a second engine. The first matching profile wins, which is why the
//! groups go before the built-in profiles.
//!
//! Domains and addresses reach the engine as `--hostlist-domains` and
//! `--ipset-ip` arguments, so everything stored here is validated first.

use std::net::IpAddr;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::strategy_mix::Chain;

/// Groups in one config. Each one is two engine profiles at most.
pub const MAX_GROUPS: usize = 24;
/// Domains (or addresses) in one group: they travel on the command line.
pub const MAX_ITEMS: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteGroup {
    /// Stable id, `[a-z0-9]`: part of the engine profile name.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub domains: Vec<String>,
    /// Addresses and subnets for traffic that has no host name.
    #[serde(default)]
    pub ips: Vec<String>,
    /// The group's own chain; `None` follows the general profile.
    #[serde(default)]
    pub chain: Option<Chain>,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    /// The generator searches a chain for this group as well.
    #[serde(default)]
    pub tune: bool,
    /// Response time of the chain at the last generator run.
    #[serde(default)]
    pub last_ms: Option<u64>,
}

/// A ready-made group the user adds with one click.
pub struct Preset {
    pub name: &'static str,
    pub hint: &'static str,
    pub items: &'static [&'static str],
}

/// Ready-made groups. The domain sets follow ByeByeDPI's site-check
/// lists (proxytest_*.sites), cut down to the parent domains: a group
/// matches subdomains by itself. YouTube adds Flowseal's list-google.txt;
/// the video servers are the googlevideo.com profile of Flowseal's
/// YouTube WS mode. Cloudflare carries its published IPv4 ranges
/// (cloudflare.com/ips-v4), the addresses the TCP 16-20 KB cut hits.
pub const PRESETS: &[Preset] = &[
    Preset {
        name: "YouTube",
        hint: "сайт, превью, плеер",
        items: &[
            "youtube.com", "youtu.be", "ytimg.com", "ggpht.com", "youtube-nocookie.com", "youtubekids.com",
            "youtubei.googleapis.com", "youtube.googleapis.com", "youtubeembeddedplayer.googleapis.com",
            "jnn-pa.googleapis.com", "yt3.googleusercontent.com", "wide-youtube.l.google.com",
            "youtube-ui.l.google.com", "yt-video-upload.l.google.com", "ytimg.l.google.com",
        ],
    },
    Preset { name: "YouTube видео", hint: "видеосерверы googlevideo.com", items: &["googlevideo.com"] },
    Preset {
        name: "Discord",
        hint: "сайт и приложение (голос идёт по UDP отдельно)",
        items: &[
            "discord.com", "discord.gg", "discord.co", "discord.app", "discord.dev", "discord.new", "discord.gift",
            "discord.gifts", "discord.media", "discord.store", "discord.design", "dis.gd", "discordapp.com",
            "discordapp.net", "discordcdn.com", "discordsez.com", "discordsays.com", "discordmerch.com",
            "discordpartygames.com", "discordactivities.com", "discord-attachments-uploads-prd.storage.googleapis.com",
        ],
    },
    Preset {
        name: "Cloudflare",
        hint: "сайты за Cloudflare: домены и подсети",
        items: &[
            "cloudflare.com", "cloudflare.net", "cloudflarecn.net", "cloudflare-ech.com",
            "173.245.48.0/20", "103.21.244.0/22", "103.22.200.0/22", "103.31.4.0/22", "141.101.64.0/18",
            "108.162.192.0/18", "190.93.240.0/20", "188.114.96.0/20", "197.234.240.0/22", "198.41.128.0/17",
            "162.158.0.0/15", "104.16.0.0/13", "104.24.0.0/14", "172.64.0.0/13", "131.0.72.0/22",
        ],
    },
    Preset {
        name: "Соцсети",
        hint: "Instagram, Facebook, X, LinkedIn и др.",
        items: &[
            "instagram.com", "cdninstagram.com", "facebook.com", "fb.com", "fb.me", "fbcdn.net", "messenger.com",
            "meta.com", "x.com", "twitter.com", "twimg.com", "linkedin.com", "snapchat.com", "snap.com",
            "proton.me", "medium.com", "soundcloud.com",
        ],
    },
    Preset {
        name: "Telegram",
        hint: "сайт и веб-версия",
        items: &["telegram.org", "telegram.me", "t.me", "telegram.dog", "telegra.ph", "telesco.pe"],
    },
    Preset {
        name: "Торренты и прочее",
        hint: "трекеры, speedtest",
        items: &["rutracker.org", "rutor.org", "nnmclub.to", "nyaa.si", "speedtest.net", "ookla.com"],
    },
];

fn enabled_by_default() -> bool {
    true
}

impl SiteGroup {
    /// The domain the generator opens to measure this group.
    pub fn check_domain(&self) -> Option<&str> {
        self.domains.first().map(String::as_str)
    }

    /// True when the group produces at least one engine profile.
    pub fn active(&self) -> bool {
        self.enabled && !(self.domains.is_empty() && self.ips.is_empty())
    }

    /// Engine profiles of the group. `general` is used when the group has
    /// no chain of its own.
    pub fn sections(&self, general: &Chain) -> Vec<String> {
        let mut args = Vec::new();
        if !self.active() {
            return args;
        }
        let chain = self.chain.as_ref().filter(|c| !c.is_empty()).unwrap_or(general);
        let desync = chain.iter().map(|instance| format!("--lua-desync={instance}"));
        if !self.domains.is_empty() {
            args.extend([
                format!("--new=group_{}", self.id),
                "--filter-tcp=443,2053,2083,2087,2096,8443".to_owned(),
                format!("--hostlist-domains={}", self.domains.join(",")),
                "--payload=tls_client_hello".to_owned(),
                "--out-range=n1-n4".to_owned(),
            ]);
            args.extend(desync.clone());
        }
        if !self.ips.is_empty() {
            args.extend([
                format!("--new=group_{}_ip", self.id),
                "--filter-tcp=443,2053,2083,2087,2096,8443".to_owned(),
                format!("--ipset-ip={}", self.ips.join(",")),
                "--payload=tls_client_hello".to_owned(),
                "--out-range=n1-n4".to_owned(),
            ]);
            args.extend(desync);
        }
        args
    }
}

/// What a typed entry turned out to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Domain(String),
    Ip(String),
}

/// Reduces user input to a plain domain or an address. `https://`, a
/// path, a port and a leading `*.` are tolerated. `None` for anything
/// else: the value becomes a part of an engine argument.
pub fn parse_item(raw: &str) -> Option<Item> {
    let text = raw.trim().to_lowercase();
    if let Some(ip) = parse_ip(&text) {
        return Some(Item::Ip(ip));
    }
    let text = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .unwrap_or(&text);
    let host = text.split(['/', '?', '#']).next().unwrap_or("");
    if let Some(ip) = parse_ip(host) {
        // "1.2.3.4/40" is a broken subnet, not an address with a path.
        let rest = text[host.len()..].trim_start_matches('/');
        let broken_prefix = !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
        return (!broken_prefix).then_some(Item::Ip(ip));
    }
    let host = host.split(':').next().unwrap_or("");
    let host = host.strip_prefix("*.").unwrap_or(host).trim_matches('.');
    let valid = host.contains('.')
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        // A bare number with dots is a broken address, not a domain.
        && host.bytes().any(|b| b.is_ascii_alphabetic());
    valid.then(|| Item::Domain(host.to_owned()))
}

/// An address or a subnet in canonical text form.
fn parse_ip(text: &str) -> Option<String> {
    let (addr, prefix) = match text.split_once('/') {
        Some((addr, prefix)) => (addr, Some(prefix)),
        None => (text, None),
    };
    let ip: IpAddr = addr.parse().ok()?;
    match prefix {
        None => Some(ip.to_string()),
        Some(prefix) => {
            let bits: u8 = prefix.parse().ok()?;
            let max = if ip.is_ipv4() { 32 } else { 128 };
            (bits <= max).then(|| format!("{ip}/{bits}"))
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteGroups {
    #[serde(default)]
    pub groups: Vec<SiteGroup>,
}

impl SiteGroups {
    fn path() -> PathBuf {
        crate::platform::settings::config_dir().join("site_groups.json")
    }

    /// A missing or unreadable file is an empty set. Entries are checked
    /// again on load: the file can be edited by hand.
    pub fn load() -> Self {
        let mut set: Self = std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        set.sanitize();
        set
    }

    pub fn save(&self) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        crate::platform::settings::atomic_write(&path, text.as_bytes()).map_err(|e| e.to_string())
    }

    /// Drops everything that must not reach the engine command line.
    fn sanitize(&mut self) {
        self.groups.truncate(MAX_GROUPS);
        let mut ids = std::collections::HashSet::new();
        self.groups.retain(|g| {
            !g.id.is_empty()
                && g.id.len() <= 16
                && g.id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                && ids.insert(g.id.clone())
        });
        let mut seen = std::collections::HashSet::new();
        for group in &mut self.groups {
            group.domains = std::mem::take(&mut group.domains)
                .into_iter()
                .filter_map(|d| match parse_item(&d) {
                    Some(Item::Domain(d)) => Some(d),
                    _ => None,
                })
                .filter(|d| seen.insert(d.clone()))
                .take(MAX_ITEMS)
                .collect();
            group.ips = std::mem::take(&mut group.ips)
                .into_iter()
                .filter_map(|ip| parse_ip(ip.trim()))
                .filter(|ip| seen.insert(ip.clone()))
                .take(MAX_ITEMS)
                .collect();
            if let Some(chain) = &group.chain {
                if chain.is_empty() || !chain.iter().all(|i| valid_instance(i)) {
                    group.chain = None;
                }
            }
        }
    }

    /// Adds an empty group; returns its id.
    pub fn add(&mut self, name: &str) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Введите название группы".to_owned());
        }
        if self.groups.len() >= MAX_GROUPS {
            return Err(format!("Групп не может быть больше {MAX_GROUPS}"));
        }
        if self.groups.iter().any(|g| g.name.to_lowercase() == name.to_lowercase()) {
            return Err(format!("Группа «{name}» уже есть"));
        }
        let id = (1..)
            .map(|n| format!("g{n}"))
            .find(|id| self.groups.iter().all(|g| &g.id != id))
            .unwrap_or_default();
        self.groups.push(SiteGroup {
            id: id.clone(),
            name: name.chars().take(40).collect(),
            enabled: true,
            ..SiteGroup::default()
        });
        Ok(id)
    }

    pub fn remove(&mut self, id: &str) {
        self.groups.retain(|g| g.id != id);
    }

    /// Adds a ready-made group from [`PRESETS`]; returns its id. A group
    /// of that name that is already there is filled up instead.
    pub fn add_preset(&mut self, index: usize) -> Result<(String, AddReport), String> {
        let preset = PRESETS.get(index).ok_or_else(|| "Нет такой готовой группы".to_owned())?;
        let id = match self.groups.iter().find(|g| g.name.eq_ignore_ascii_case(preset.name)) {
            Some(group) => group.id.clone(),
            None => self.add(preset.name)?,
        };
        let report = self.add_items(&id, &preset.items.join(" "))?;
        Ok((id, report))
    }

    /// True when a group with the preset's name exists.
    pub fn has_preset(&self, index: usize) -> bool {
        PRESETS
            .get(index)
            .is_some_and(|p| self.groups.iter().any(|g| g.name.eq_ignore_ascii_case(p.name)))
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut SiteGroup> {
        self.groups.iter_mut().find(|g| g.id == id)
    }

    /// Adds domains and addresses typed in one line (spaces, commas or
    /// line breaks between them) to a group. An entry lives in one group
    /// only: it is moved out of the group that had it. Returns how many
    /// were added, the names of the groups entries were taken from, and
    /// the entries that were not understood.
    pub fn add_items(&mut self, id: &str, raw: &str) -> Result<AddReport, String> {
        if self.groups.iter().all(|g| g.id != id) {
            return Err("Группа не найдена".to_owned());
        }
        let mut report = AddReport::default();
        for piece in raw.split([' ', ',', ';', '\n', '\r', '\t']).filter(|p| !p.trim().is_empty()) {
            let Some(item) = parse_item(piece) else {
                report.rejected.push(piece.trim().to_owned());
                continue;
            };
            let value = match &item {
                Item::Domain(v) | Item::Ip(v) => v.clone(),
            };
            for other in self.groups.iter_mut().filter(|g| g.id != id) {
                let before = other.domains.len() + other.ips.len();
                other.domains.retain(|d| d != &value);
                other.ips.retain(|ip| ip != &value);
                if other.domains.len() + other.ips.len() != before && !report.moved_from.contains(&other.name) {
                    report.moved_from.push(other.name.clone());
                }
            }
            let Some(group) = self.get_mut(id) else { continue };
            let list = match item {
                Item::Domain(_) => &mut group.domains,
                Item::Ip(_) => &mut group.ips,
            };
            if list.contains(&value) {
                continue;
            }
            if list.len() >= MAX_ITEMS {
                report.rejected.push(value);
                continue;
            }
            list.push(value);
            report.added += 1;
        }
        Ok(report)
    }

    pub fn remove_item(&mut self, id: &str, value: &str) {
        if let Some(group) = self.get_mut(id) {
            group.domains.retain(|d| d != value);
            group.ips.retain(|ip| ip != value);
        }
    }

    /// Engine profiles of every active group, in order.
    pub fn sections(&self, general: &Chain) -> Vec<String> {
        self.groups.iter().flat_map(|g| g.sections(general)).collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddReport {
    pub added: usize,
    pub moved_from: Vec<String>,
    pub rejected: Vec<String>,
}

/// True when a chain survives saving: every instance is a safe token.
pub fn chain_storable(chain: &Chain) -> bool {
    !chain.is_empty() && chain.iter().all(|i| valid_instance(i))
}

/// A desync instance that is safe to put after `--lua-desync=`: one
/// token, no argument break-outs.
fn valid_instance(instance: &str) -> bool {
    !instance.is_empty()
        && instance.len() <= 400
        && !instance.starts_with('-')
        && instance
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":=,._+-#<>@".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_parse_and_add() {
        let mut set = SiteGroups::default();
        for (index, preset) in PRESETS.iter().enumerate() {
            for item in preset.items {
                assert!(parse_item(item).is_some(), "{} : {item}", preset.name);
            }
            let (id, report) = set.add_preset(index).unwrap();
            assert!(report.rejected.is_empty(), "{:?}", report.rejected);
            assert!(report.moved_from.is_empty(), "{} overlaps {:?}", preset.name, report.moved_from);
            assert_eq!(report.added, preset.items.len());
            assert!(set.has_preset(index));
            // A second click fills the same group, it adds no copy.
            let (again, report) = set.add_preset(index).unwrap();
            assert_eq!(again, id);
            assert_eq!(report.added, 0);
        }
        assert_eq!(set.groups.len(), PRESETS.len());
        let cf = set.groups.iter().find(|g| g.name == "Cloudflare").unwrap();
        assert_eq!(cf.ips.len(), 15);
    }

    fn chain(parts: &[&str]) -> Chain {
        parts.iter().map(|p| (*p).to_owned()).collect()
    }

    #[test]
    fn input_is_reduced_to_domains_and_addresses() {
        assert_eq!(parse_item(" https://Sub.Example.com/path?x=1 "), Some(Item::Domain("sub.example.com".into())));
        assert_eq!(parse_item("*.riotgames.com"), Some(Item::Domain("riotgames.com".into())));
        assert_eq!(parse_item("example.com:8443"), Some(Item::Domain("example.com".into())));
        assert_eq!(parse_item("162.159.130.234"), Some(Item::Ip("162.159.130.234".into())));
        assert_eq!(parse_item("10.0.0.0/8"), Some(Item::Ip("10.0.0.0/8".into())));
        assert_eq!(parse_item("2A00:1450::200E"), Some(Item::Ip("2a00:1450::200e".into())));
        for bad in ["", "localhost", "a..b", "x.com,--new", "bad_host.com", "1.2.3", "1.2.3.4/40", "--new=x"] {
            assert_eq!(parse_item(bad), None, "accepted: {bad}");
        }
    }

    #[test]
    fn an_entry_lives_in_one_group() {
        let mut set = SiteGroups::default();
        let a = set.add("Игра").unwrap();
        let b = set.add("Работа").unwrap();
        assert_ne!(a, b);
        assert!(set.add("игра").is_err());
        assert!(set.add(" ").is_err());
        let first = set.add_items(&a, "riotgames.com, 1.2.3.4 bad_host").unwrap();
        assert_eq!(first.added, 2);
        assert_eq!(first.rejected, vec!["bad_host"]);
        let second = set.add_items(&b, "riotgames.com\nexample.org").unwrap();
        assert_eq!(second.added, 2);
        assert_eq!(second.moved_from, vec!["Игра"]);
        assert!(set.groups[0].domains.is_empty());
        assert_eq!(set.groups[0].ips, vec!["1.2.3.4"]);
        assert_eq!(set.groups[1].domains, vec!["riotgames.com", "example.org"]);
        // Adding the same entry again changes nothing.
        assert_eq!(set.add_items(&b, "example.org").unwrap().added, 0);
    }

    #[test]
    fn sections_use_the_group_chain_or_the_general_one() {
        let general = chain(&["multisplit:pos=2"]);
        let mut set = SiteGroups::default();
        let a = set.add("A").unwrap();
        let b = set.add("B").unwrap();
        set.add_items(&a, "a.com 5.6.7.8").unwrap();
        set.add_items(&b, "b.com").unwrap();
        set.get_mut(&a).unwrap().chain = Some(chain(&["fake:blob=tls_google:repeats=6"]));
        let args = set.sections(&general);
        assert_eq!(
            args,
            vec![
                "--new=group_g1",
                "--filter-tcp=443,2053,2083,2087,2096,8443",
                "--hostlist-domains=a.com",
                "--payload=tls_client_hello",
                "--out-range=n1-n4",
                "--lua-desync=fake:blob=tls_google:repeats=6",
                "--new=group_g1_ip",
                "--filter-tcp=443,2053,2083,2087,2096,8443",
                "--ipset-ip=5.6.7.8",
                "--payload=tls_client_hello",
                "--out-range=n1-n4",
                "--lua-desync=fake:blob=tls_google:repeats=6",
                "--new=group_g2",
                "--filter-tcp=443,2053,2083,2087,2096,8443",
                "--hostlist-domains=b.com",
                "--payload=tls_client_hello",
                "--out-range=n1-n4",
                "--lua-desync=multisplit:pos=2",
            ]
        );
        // A disabled or empty group adds nothing.
        set.get_mut(&a).unwrap().enabled = false;
        set.remove_item(&b, "b.com");
        assert!(set.sections(&general).is_empty());
    }

    #[test]
    fn a_hand_edited_file_is_cleaned_on_load() {
        let mut set = SiteGroups {
            groups: vec![
                SiteGroup {
                    id: "g1".into(),
                    name: "ok".into(),
                    domains: vec!["Good.com".into(), "x.com --new".into(), "good.com".into()],
                    ips: vec!["1.1.1.1".into(), "nope".into()],
                    chain: Some(chain(&["fake:blob=x --new"])),
                    enabled: true,
                    ..SiteGroup::default()
                },
                SiteGroup { id: "bad id".into(), name: "dropped".into(), ..SiteGroup::default() },
            ],
        };
        set.sanitize();
        assert_eq!(set.groups.len(), 1);
        assert_eq!(set.groups[0].domains, vec!["good.com"]);
        assert_eq!(set.groups[0].ips, vec!["1.1.1.1"]);
        assert_eq!(set.groups[0].chain, None);
    }
}

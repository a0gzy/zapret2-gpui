//! Building blocks for the config generator: what a generated config is
//! made of, and the candidate chains for each of its parts.
//!
//! Working strategies do not use one desync chain everywhere. In the
//! shipped presets (the flagship and the kinlay0 collection) YouTube,
//! Discord and the remaining blocked sites each get their own chain, with
//! their own fake payloads, and Discord voice is a section of its own.
//! A generated config has the same shape: a fixed skeleton with one
//! [`Slot`] per traffic group, and the generator searches the slots one
//! at a time, keeping the best chain of each.
//!
//! Each slot's candidate list starts with chains taken verbatim from the
//! shipped presets (most widely used first), continues with mixes of the
//! same blocks (payload, fooling, repeats, split) and ends with the
//! blockcheck2 grid from [`super::strategy_grid`].

use std::collections::HashSet;
use std::path::Path;

use super::site_groups::SiteGroups;
use super::strategy_grid;

/// `--lua-desync` values of one profile, in execution order.
pub type Chain = Vec<String>;

/// Fake payloads the chains may name, with their files in the engine
/// folder. A chain is offered only when all its files are present.
pub const BLOBS: [(&str, &str); 13] = [
    ("quic_google", "quic_initial_www_google_com.bin"),
    ("discord_udp", "ACTIVE_DISCORD_UDP.bin"),
    ("tls_google", "tls_clienthello_www_google_com.bin"),
    ("tls_max_ru", "tls_clienthello_max_ru.bin"),
    ("tls_sferum", "tls_clienthello_www_sferum_ru.bin"),
    ("tls_steamchat", "tls_clienthello_steam_chat_com.bin"),
    ("tls_teamspeak", "tls_clienthello_teamspeak_com.bin"),
    ("tls_5ka", "tls_clienthello_5ka_ru.bin"),
    ("tls_retext", "tls_clienthello_retext_ai.bin"),
    ("stun", "stun.bin"),
    ("stun2", "stun2.bin"),
    ("quic_rutube", "quic_initial_rutube_ru.bin"),
    ("tls_mail", "tls_clienthello_sochi_park.bin"),
];

/// Blocked sites outside the hostlists that the general profile also
/// covers, so the default general check (x.com) measures the general
/// chain and not the IP-set fallback.
pub const GENERAL_EXTRA_DOMAINS: &str = "x.com,twitter.com,twimg.com,t.co";

// Fooling of the fake packets, as written in the shipped presets.
const TS: &str = "tcp_ts=-600000";
const SEQACK_TS: &str = "tcp_seq=2:tcp_ack=-66000:tcp_ts_up:tcp_ts=-600000";
const SEQACK: &str = "tcp_seq=2:tcp_ack=-66000:tcp_ts_up";
const TS_FLAGSHIP: &str = "tcp_ts=1000";
const MD5: &str = "tcp_md5";

/// A part of the config that is searched on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Slot {
    Youtube,
    General,
    Discord,
    Voice,
}

impl Slot {
    pub const ALL: [Slot; 4] = [Slot::Youtube, Slot::General, Slot::Discord, Slot::Voice];

    /// Slots the generator searches. Discord voice is not one of them:
    /// it is UDP, and the program has no check that goes through the
    /// voice profile (the "voice" probe is an HTTPS request to the
    /// Discord API), so a search there would pick a section by noise.
    /// The voice section stays the flagship's.
    pub const SEARCHED: [Slot; 3] = [Slot::Youtube, Slot::General, Slot::Discord];

    /// Prefix of the slot's entries in the history file.
    fn prefix(self) -> &'static str {
        match self {
            Slot::Youtube => "y",
            Slot::General => "g",
            Slot::Discord => "d",
            Slot::Voice => "v",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Slot::Youtube => "YouTube",
            Slot::General => "сайты",
            Slot::Discord => "Discord",
            Slot::Voice => "голос Discord",
        }
    }

    /// Share of a run's budget this slot gets, in percent.
    pub fn share(self) -> usize {
        match self {
            Slot::Youtube => 42,
            Slot::General => 38,
            Slot::Discord => 20,
            Slot::Voice => 0,
        }
    }
}

/// History key of a chain in a slot.
pub fn key(slot: Slot, chain: &Chain) -> String {
    format!("{}:{}", slot.prefix(), chain.join(" "))
}

fn chain(parts: &[&str]) -> Chain {
    parts.iter().map(|p| (*p).to_owned()).collect()
}

fn fake(blob: &str, repeats: u32, fooling: &str) -> String {
    format!("fake:blob={blob}:repeats={repeats}:{fooling}")
}

/// Chains of the YouTube profile (`list-google.txt`, tcp/443). The fake
/// payload is always the Google ClientHello; `ip_id=zero` is used by the
/// presets on this profile only.
fn youtube() -> Vec<Chain> {
    let mut out = vec![
        // Flagship.
        chain(&[
            "fake:blob=tls_google:repeats=8:tcp_ts=1000:ip_id=zero",
            "multisplit:pos=2:seqovl=681:seqovl_pattern=tls_google:tcp_ts=1000:ip_id=zero",
        ]),
        // kinlay0: 7 presets.
        chain(&[
            "fake:blob=tls_google:repeats=6:tcp_ts=-600000:ip_id=zero",
            "multidisorder:pos=2,midsld:ip_id=zero",
        ]),
        // kinlay0: 4 presets.
        chain(&[
            "fake:blob=tls_google:repeats=8:tcp_ts=-600000:ip_id=zero",
            "multisplit:pos=2:seqovl=681:seqovl_pattern=tls_google:ip_id=zero",
        ]),
        // kinlay0 EXP2/3/4.
        chain(&[
            "fake:blob=tls_google:tls_mod=rnd,dupsid:repeats=6:tcp_ts=-600000",
            "multidisorder:pos=1,sniext+1,host+1,midsld-2,midsld,midsld+2,endhost-1",
        ]),
        chain(&["multidisorder:pos=2,midsld:ip_id=zero"]),
        chain(&["multidisorder:pos=1,sniext+1,host+1,midsld-2,midsld,midsld+2,endhost-1"]),
        chain(&["multisplit:pos=3,sniext+1:seqovl=681:seqovl_pattern=tls_google:ip_id=zero"]),
        chain(&["fakedsplit:pos=2:repeats=8:tcp_ts=-600000:ip_id=zero"]),
        chain(&["hostfakesplit:host=www.google.com:disorder_after=:repeats=8:tcp_ts=-600000:ip_id=zero"]),
        chain(&["hostfakesplit:host=www.google.com:tcp_ts=-600000:ip_id=zero"]),
        // kinlay0 EXP5: a clone of the real ClientHello as the first fake.
        chain(&[
            "tls_client_hello_clone:blob=ch_clone:fallback=tls_google:sni_del:sni_first=www.google.com:sni_snt_new=0",
            "fake:blob=ch_clone:repeats=6:tcp_ts=-600000:ip_id=zero",
            "fake:blob=tls_google:tls_mod=rnd,padencap:repeats=4:badsum:ip_id=zero",
            "multisplit:pos=sniext+1,midsld:seqovl=1:ip_id=zero",
        ]),
        // Official zapret2 preset.
        chain(&[
            "fake:blob=fake_default_tls:tcp_md5:repeats=11:tls_mod=rnd,dupsid,sni=www.google.com",
            "multidisorder:pos=1,midsld",
        ]),
    ];
    // Mixes: fooling x repeats x split, most used values first.
    let cuts = [
        "multidisorder:pos=2,midsld:ip_id=zero",
        "multisplit:pos=2:seqovl=681:seqovl_pattern=tls_google:ip_id=zero",
        "multisplit:pos=2:ip_id=zero",
        "multisplit:pos=sniext+1,midsld:seqovl=1:ip_id=zero",
        "multidisorder:pos=1,midsld:ip_id=zero",
    ];
    for fooling in [TS, SEQACK_TS, MD5, SEQACK, TS_FLAGSHIP] {
        for repeats in [6, 8, 11, 4] {
            for cut in cuts {
                out.push(vec![
                    format!("{}:ip_id=zero", fake("tls_google", repeats, fooling)),
                    cut.to_owned(),
                ]);
            }
        }
    }
    // Two fakes: a non-TLS payload first, as in the "double fake" presets.
    for fooling in [TS, SEQACK_TS] {
        for first in ["stun", "stun2"] {
            out.push(vec![
                fake(first, 6, fooling),
                fake("tls_google", 6, fooling),
                "multidisorder:pos=2,midsld".to_owned(),
            ]);
        }
    }
    out.extend(strategy_grid::grid().iter().map(|c| c.desync("tls_google")));
    out
}

/// Chains of the general profile (hostlists of blocked sites, and the
/// IP-set fallback). This is where the shipped presets differ most.
fn general() -> Vec<Chain> {
    let mut out = vec![
        // Flagship.
        chain(&[
            "fake:blob=tls_max_ru:repeats=8:tcp_ts=1000",
            "multisplit:pos=2:seqovl=664:seqovl_pattern=tls_max_ru:tcp_ts=1000",
        ]),
        // kinlay0 ALT14/ALT15/LEGACY11.
        chain(&[
            "fake:blob=tls_sferum:repeats=8:tcp_ts=-600000",
            "multisplit:pos=2:seqovl=661:seqovl_pattern=tls_sferum",
        ]),
        // kinlay0 SINGLE FAKE ALT.
        chain(&["fake:blob=tls_sferum:repeats=6:tcp_ts=-600000", "multisplit:pos=2"]),
        // kinlay0 DOUBLE FAKE.
        chain(&[
            "fake:blob=stun:repeats=6:tcp_ts=-600000",
            "fake:blob=tls_google:repeats=6:tcp_ts=-600000",
            "multisplit:pos=2",
        ]),
        // kinlay0 DOUBLE FAKE ALT.
        chain(&[
            "fake:blob=stun:repeats=6:tcp_seq=2:tcp_ack=-66000:tcp_ts_up:tcp_ts=-600000",
            "fake:blob=tls_google:repeats=6:tcp_seq=2:tcp_ack=-66000:tcp_ts_up:tcp_ts=-600000",
            "multisplit:pos=2",
        ]),
        // kinlay0 EXP2/3/4: three fakes with mixed fooling.
        chain(&[
            "fake:blob=tls_retext:tls_mod=rnd,padencap:repeats=4:badsum",
            "fake:blob=tls_sferum:tls_mod=rnd,dupsid,sni=www.sferum.ru:repeats=6:tcp_ts=-600000",
            "fake:blob=tls_5ka:tls_mod=rnd,dupsid,sni=5ka.ru:repeats=6:tcp_ts=-600000",
            "multisplit:pos=2:seqovl=661:seqovl_pattern=tls_sferum",
        ]),
        chain(&["fake:blob=tls_5ka:repeats=6:tcp_ts=-600000", "multisplit:pos=2"]),
        chain(&["fake:blob=tls_teamspeak:repeats=6:tcp_ts=-600000", "multisplit:pos=2"]),
        chain(&[
            "fake:blob=tls_steamchat:tls_mod=rnd,dupsid,sni=steam-chat.com:repeats=6:tcp_ts=-600000",
            "multisplit:pos=2",
        ]),
        chain(&["multidisorder:pos=2,midsld"]),
        chain(&["multisplit:pos=3,sniext+1:seqovl=681:seqovl_pattern=tls_google"]),
        chain(&["fakedsplit:pos=2:repeats=8:tcp_ts=-600000"]),
        chain(&["hostfakesplit:host=max.ru:disorder_after=:repeats=8:tcp_ts=-600000"]),
        // kinlay0 EXP5.
        chain(&[
            "tls_client_hello_clone:blob=ch_clone:fallback=tls_steamchat:sni_del:sni_first=winelab.ru:sni_snt_new=0",
            "fake:blob=ch_clone:repeats=6:tcp_ts=-600000",
            "fake:blob=tls_steamchat:tls_mod=rnd,padencap:repeats=4:badsum",
            "multisplit:pos=sniext+1,midsld:seqovl=1",
        ]),
        // Official zapret2 preset.
        chain(&["fake:blob=fake_default_tls:tcp_md5:tcp_seq=-10000:repeats=6", "multidisorder:pos=midsld"]),
    ];
    let blobs = ["tls_sferum", "tls_max_ru", "tls_google", "tls_steamchat", "tls_teamspeak", "tls_5ka"];
    // Mixes of the two most used templates: one fake and a split, with
    // and without an overlap filled with the same payload.
    for fooling in [TS, SEQACK_TS, MD5] {
        for repeats in [6, 8, 4] {
            for blob in blobs {
                out.push(vec![fake(blob, repeats, fooling), "multisplit:pos=2".to_owned()]);
                out.push(vec![
                    fake(blob, repeats, fooling),
                    format!("multisplit:pos=2:seqovl=#{blob}:seqovl_pattern={blob}"),
                ]);
            }
        }
    }
    // Double fake: a non-TLS payload, then a TLS one.
    for fooling in [TS, SEQACK_TS, SEQACK] {
        for first in ["stun", "stun2"] {
            for blob in ["tls_sferum", "tls_max_ru", "tls_steamchat"] {
                out.push(vec![
                    fake(first, 6, fooling),
                    fake(blob, 6, fooling),
                    "multisplit:pos=2".to_owned(),
                ]);
            }
        }
    }
    out.extend(strategy_grid::grid().iter().map(|c| c.desync("tls_max_ru")));
    out
}

/// Chains of the Discord profile (gateway, API and media over TCP). The
/// presets keep it lighter than YouTube: often a fake with no split.
fn discord() -> Vec<Chain> {
    let mut out = vec![
        // Flagship.
        chain(&[
            "fake:blob=tls_google:repeats=8:tcp_ts=1000",
            "multisplit:pos=2:seqovl=681:seqovl_pattern=tls_google:tcp_ts=1000",
        ]),
        // kinlay0: 6 presets.
        chain(&["fake:blob=tls_google:repeats=6:tcp_ts=-600000"]),
        chain(&[
            "fake:blob=tls_google:repeats=8:tcp_ts=-600000",
            "multisplit:pos=2:seqovl=681:seqovl_pattern=tls_google",
        ]),
        chain(&["fake:blob=tls_google:repeats=6:tcp_seq=2:tcp_ack=-66000:tcp_ts_up:tcp_ts=-600000"]),
        chain(&[
            "fake:blob=tls_google:repeats=6:tcp_ts=-600000",
            "fakedsplit:pattern=0x00:repeats=6:tcp_ts=-600000",
        ]),
        chain(&["multisplit:pos=2"]),
        chain(&["multidisorder:pos=2,midsld"]),
        chain(&["fakedsplit:pos=2:repeats=8:tcp_ts=-600000"]),
        chain(&["hostfakesplit:host=www.google.com:disorder_after=:repeats=8:tcp_ts=-600000"]),
        chain(&["multisplit:pos=3,sniext+1:seqovl=681:seqovl_pattern=tls_google"]),
        chain(&[
            "tls_client_hello_clone:blob=ch_clone:fallback=tls_google:sni_del:sni_first=www.google.com:sni_snt_new=0",
            "fake:blob=ch_clone:repeats=6:tcp_ts=-600000",
            "multisplit:pos=sniext+1",
        ]),
    ];
    for fooling in [TS, SEQACK_TS, MD5] {
        for repeats in [8, 6, 11] {
            out.push(vec![fake("tls_google", repeats, fooling)]);
            out.push(vec![fake("tls_google", repeats, fooling), "multisplit:pos=2".to_owned()]);
            out.push(vec![
                fake("tls_google", repeats, fooling),
                "multidisorder:pos=2,midsld".to_owned(),
            ]);
        }
    }
    out.extend(strategy_grid::grid().iter().map(|c| c.desync("tls_google")));
    out
}

/// Discord voice sections: here a candidate is the whole section body
/// (filters and desync), because the presets differ in the filters too.
fn voice() -> Vec<Chain> {
    vec![
        // Flagship: every packet at the start of a flow.
        chain(&[
            "--payload=all",
            "--out-range=n1-n4",
            "--lua-desync=fake:blob=discord_udp:repeats=6",
        ]),
        // kinlay0: 24 presets, only STUN and IP discovery packets.
        chain(&[
            "--filter-l7=discord,stun",
            "--payload=discord_ip_discovery,stun",
            "--lua-desync=fake:blob=discord_udp:repeats=6",
        ]),
        chain(&[
            "--filter-l7=discord,stun",
            "--payload=discord_ip_discovery,stun",
            "--lua-desync=fake:blob=discord_udp:repeats=8",
        ]),
        // kinlay0 EXP: a QUIC fake before the Discord one.
        chain(&[
            "--filter-l7=discord,stun,unknown",
            "--out-range=-n4",
            "--payload=discord_ip_discovery,stun",
            "--lua-desync=fake:blob=quic_google:repeats=4",
            "--lua-desync=fake:blob=discord_udp:repeats=4",
        ]),
        chain(&[
            "--payload=all",
            "--out-range=n1-n4",
            "--lua-desync=fake:blob=discord_udp:repeats=11",
        ]),
        // Official zapret2 preset: a short zero-filled fake.
        chain(&[
            "--filter-l7=discord,stun",
            "--payload=discord_ip_discovery,stun",
            "--lua-desync=fake:blob=0x00000000000000000000000000000000:repeats=2",
        ]),
    ]
}

/// Candidates of a slot in the order they are tried, without duplicates.
/// The first one is the flagship's chain: the starting point of a run.
pub fn candidates(slot: Slot) -> Vec<Chain> {
    let all = match slot {
        Slot::Youtube => youtube(),
        Slot::General => general(),
        Slot::Discord => discord(),
        Slot::Voice => voice(),
    };
    let mut seen = HashSet::new();
    all.into_iter().filter(|c| seen.insert(c.join(" "))).collect()
}

/// Names of file-backed payloads a chain refers to.
fn blobs_of(chain: &Chain) -> Vec<&'static str> {
    let text = chain.join(":");
    BLOBS
        .iter()
        .filter(|(name, _)| {
            ["blob=", "seqovl_pattern=", "fallback=", "seqovl=#"]
                .iter()
                .any(|arg| text.split(':').any(|part| part == format!("{arg}{name}")))
        })
        .map(|(name, _)| *name)
        .collect()
}

/// True when every payload file the chain needs is in the engine folder.
pub fn available(chain: &Chain, bin_dir: &Path) -> bool {
    blobs_of(chain).iter().all(|name| {
        BLOBS
            .iter()
            .find(|(known, _)| known == name)
            .is_some_and(|(_, file)| bin_dir.join(file).is_file())
    })
}

/// Short human-readable form of a chain: function names with the payload
/// and repeat count, e.g. `fake(tls_google x6) + multidisorder`.
pub fn label(chain: &Chain) -> String {
    let parts: Vec<String> = chain
        .iter()
        .filter(|arg| !arg.starts_with("--") || arg.starts_with("--lua-desync="))
        .map(|arg| {
            let instance = arg.strip_prefix("--lua-desync=").unwrap_or(arg);
            let mut fields = instance.split(':');
            let name = fields.next().unwrap_or(instance);
            let name = match name {
                "tls_client_hello_clone" => "clone",
                other => other,
            };
            let mut blob = None;
            let mut repeats = None;
            let mut overlap = false;
            for field in fields {
                if let Some(value) = field.strip_prefix("blob=") {
                    blob = Some(value.strip_prefix("tls_").unwrap_or(value));
                } else if let Some(value) = field.strip_prefix("repeats=") {
                    repeats = Some(value);
                } else if field.starts_with("seqovl=") {
                    overlap = true;
                }
            }
            let mut text = name.to_owned();
            match (blob, repeats) {
                (Some(blob), Some(repeats)) if name == "fake" => text.push_str(&format!("({blob}×{repeats})")),
                (Some(blob), None) if name == "fake" => text.push_str(&format!("({blob})")),
                _ => {}
            }
            if overlap {
                text.push_str("+seqovl");
            }
            text
        })
        .collect();
    parts.join(" + ")
}

/// One generated config: a chain for every slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipe {
    pub youtube: Chain,
    pub general: Chain,
    pub discord: Chain,
    pub voice: Chain,
}

impl Recipe {
    /// The best chain of every slot the history knows, the flagship's
    /// chain where it knows none: the config to run without a new search.
    #[allow(dead_code)] // gpui window only
    pub fn from_history(history: &strategy_grid::History, bin_dir: &Path) -> Self {
        let mut recipe = Self::baseline();
        for slot in Slot::SEARCHED {
            let best = history
                .best(&key(slot, &Vec::new()))
                .map(|text| text.split(' ').map(str::to_owned).collect::<Chain>())
                .filter(|chain| !chain.is_empty() && available(chain, bin_dir));
            if let Some(chain) = best {
                recipe.set(slot, chain);
            }
        }
        recipe
    }

    /// The flagship's own chains: where the search starts.
    pub fn baseline() -> Self {
        let first = |slot| candidates(slot).into_iter().next().unwrap_or_default();
        Self {
            youtube: first(Slot::Youtube),
            general: first(Slot::General),
            discord: first(Slot::Discord),
            voice: first(Slot::Voice),
        }
    }

    pub fn get(&self, slot: Slot) -> &Chain {
        match slot {
            Slot::Youtube => &self.youtube,
            Slot::General => &self.general,
            Slot::Discord => &self.discord,
            Slot::Voice => &self.voice,
        }
    }

    pub fn set(&mut self, slot: Slot, chain: Chain) {
        match slot {
            Slot::Youtube => self.youtube = chain,
            Slot::General => self.general = chain,
            Slot::Discord => self.discord = chain,
            Slot::Voice => self.voice = chain,
        }
    }

    /// Stable id of the whole config.
    pub fn id(&self) -> String {
        let text = Slot::ALL.map(|slot| key(slot, self.get(slot))).join("|");
        let mut hash: u32 = 0x811c_9dc5;
        for byte in text.bytes() {
            hash ^= u32::from(byte);
            hash = hash.wrapping_mul(0x0100_0193);
        }
        format!("mix-{hash:08x}")
    }

    pub fn label(&self) -> String {
        format!(
            "YouTube: {} · сайты: {} · Discord: {}",
            label(&self.youtube),
            label(&self.general),
            label(&self.discord)
        )
    }

    /// Full winws2 command line: the flagship skeleton with this recipe's
    /// chains in the YouTube, Discord, general and voice profiles. The
    /// IP-set fallback uses the general chain, as most presets do.
    /// `extra_domains` are added to the general profile (the user's own
    /// site from the tuning screen). The user's site groups go in front
    /// of the built-in TCP profiles: the first matching profile wins.
    pub fn build(
        &self,
        bin_dir: &Path,
        lists_dir: &Path,
        extra_domains: &[String],
        groups: &SiteGroups,
    ) -> Vec<String> {
        let l = |file: &str| {
            if bin_dir.join("lists").join(file).is_file() {
                format!("lists/{file}")
            } else {
                lists_dir.join(file).to_string_lossy().replace('\\', "/")
            }
        };
        let desync = |chain: &Chain| -> Vec<String> {
            chain.iter().map(|instance| format!("--lua-desync={instance}")).collect()
        };
        let mut general_domains = GENERAL_EXTRA_DOMAINS.to_owned();
        for domain in extra_domains {
            general_domains.push(',');
            general_domains.push_str(domain);
        }

        let mut args: Vec<String> = vec![
            "--wf-tcp-out=80,443,2053,2083,2087,2096,8443".into(),
            "--wf-udp-out=443,19294-19344,50000-65535".into(),
            "--lua-init=@zapret-lib.lua".into(),
            "--lua-init=@zapret-antidpi.lua".into(),
        ];
        let mut defined: Vec<&str> = Vec::new();
        for (name, file) in BLOBS {
            if bin_dir.join(file).is_file() {
                args.push(format!("--blob={name}:@{file}"));
                defined.push(name);
            }
        }
        // A group may carry the chain of a Flowseal strategy: its payloads
        // have names of their own.
        let group_chains: Vec<&Chain> = groups
            .groups
            .iter()
            .filter(|g| g.active())
            .filter_map(|g| g.chain.as_ref())
            .collect();
        args.extend(crate::engine::flowseal2::blob_args(&group_chains, bin_dir, &defined));
        // QUIC of the listed sites.
        args.extend([
            "--new=quic".into(),
            "--filter-udp=443".into(),
            format!("--hostlist={}", l("list-general.txt")),
            format!("--hostlist={}", l("list-general-user.txt")),
            format!("--hostlist-exclude={}", l("list-exclude.txt")),
            "--payload=quic_initial".into(),
            "--lua-desync=fake:blob=quic_google:repeats=11".into(),
            // Discord voice.
            "--new=discord_voice".into(),
            "--filter-udp=19294-19344,50000-65535".into(),
        ]);
        args.extend(self.voice.iter().cloned());
        // The user's own groups.
        args.extend(groups.sections(&self.general));
        // Discord over TCP.
        args.extend([
            "--new=discord_media".into(),
            "--filter-tcp=443,2053,2083,2087,2096,8443".into(),
            format!(
                "--hostlist-domains={}",
                crate::engine::supervisor::Supervisor::DISCORD_MEDIA_DOMAINS
            ),
            "--payload=tls_client_hello".into(),
            "--out-range=n1-n4".into(),
        ]);
        args.extend(desync(&self.discord));
        // YouTube.
        args.extend([
            "--new=youtube".into(),
            "--filter-tcp=443".into(),
            format!("--hostlist={}", l("list-google.txt")),
            "--payload=tls_client_hello".into(),
            "--out-range=n1-n4".into(),
        ]);
        args.extend(desync(&self.youtube));
        // Blocked sites from the lists.
        args.extend([
            "--new=general_https".into(),
            "--filter-tcp=443".into(),
            format!("--hostlist={}", l("list-general.txt")),
            format!("--hostlist={}", l("list-general-user.txt")),
            format!("--hostlist-domains={general_domains}"),
            format!("--hostlist-exclude={}", l("list-exclude.txt")),
            "--payload=tls_client_hello".into(),
            "--out-range=n1-n4".into(),
        ]);
        args.extend(desync(&self.general));
        // Plain HTTP of the same sites: the flagship's chain.
        args.extend([
            "--new=general_http".into(),
            "--filter-tcp=80".into(),
            format!("--hostlist={}", l("list-general.txt")),
            "--payload=http_req".into(),
            "--lua-desync=fake:blob=tls_max_ru:tcp_ts=1000".into(),
            "--lua-desync=multisplit:pos=2:seqovl=664:seqovl_pattern=tls_max_ru:tcp_ts=1000".into(),
        ]);
        // Everything else by IP.
        args.extend([
            "--new=ipset_fallback".into(),
            "--filter-tcp=443,8443".into(),
            format!("--ipset={}", l("ipset-all.txt")),
            format!("--hostlist-exclude={}", l("list-exclude.txt")),
            "--payload=tls_client_hello".into(),
            "--out-range=n1-n4".into(),
        ]);
        args.extend(desync(&self.general));
        args
    }
}

/// How many chains of each slot one run tries, for a total of about
/// `limit` (the base config and the final checks are on top of it).
pub fn budget(slot: Slot, limit: usize) -> usize {
    (limit * slot.share() / 100).clamp(2, candidates(slot).len())
}

/// Every history key the generator can produce, for the "tried N of M"
/// counter.
pub fn all_keys() -> Vec<String> {
    Slot::SEARCHED
        .iter()
        .flat_map(|slot| candidates(*slot).into_iter().map(|c| key(*slot, &c)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_slot_starts_with_the_flagship_and_has_no_duplicates() {
        for slot in Slot::ALL {
            let list = candidates(slot);
            assert!(list.len() >= 6, "{slot:?} has only {} candidates", list.len());
            let unique: HashSet<String> = list.iter().map(|c| c.join(" ")).collect();
            assert_eq!(unique.len(), list.len());
        }
        let base = Recipe::baseline();
        assert_eq!(base.youtube[0], "fake:blob=tls_google:repeats=8:tcp_ts=1000:ip_id=zero");
        assert_eq!(base.general[0], "fake:blob=tls_max_ru:repeats=8:tcp_ts=1000");
        assert_eq!(base.discord[0], "fake:blob=tls_google:repeats=8:tcp_ts=1000");
        assert_eq!(base.voice[0], "--payload=all");
    }

    #[test]
    fn tcp_chains_are_bare_instances_and_voice_is_full_arguments() {
        for slot in [Slot::Youtube, Slot::General, Slot::Discord] {
            for candidate in candidates(slot) {
                for instance in &candidate {
                    assert!(!instance.starts_with("--"), "{slot:?}: {instance}");
                    assert!(!instance.contains(' ') && !instance.contains('{'), "{instance}");
                    assert!(!instance.contains("::") && !instance.ends_with(':'), "{instance}");
                }
            }
        }
        for candidate in candidates(Slot::Voice) {
            assert!(candidate.iter().all(|arg| arg.starts_with("--")));
            assert!(candidate.iter().any(|arg| arg.starts_with("--lua-desync=")));
        }
    }

    #[test]
    fn proven_mixes_are_in_the_lists() {
        let youtube: HashSet<String> = candidates(Slot::Youtube).iter().map(|c| c.join(" ")).collect();
        assert!(youtube.contains(
            "fake:blob=tls_google:repeats=6:tcp_ts=-600000:ip_id=zero multidisorder:pos=2,midsld:ip_id=zero"
        ));
        let general: HashSet<String> = candidates(Slot::General).iter().map(|c| c.join(" ")).collect();
        assert!(general.contains(
            "fake:blob=tls_sferum:repeats=8:tcp_ts=-600000 multisplit:pos=2:seqovl=661:seqovl_pattern=tls_sferum"
        ));
        // A mix no shipped preset has: steam chat payload with its own overlap.
        assert!(general.contains(
            "fake:blob=tls_steamchat:repeats=6:tcp_ts=-600000 multisplit:pos=2:seqovl=#tls_steamchat:seqovl_pattern=tls_steamchat"
        ));
    }

    #[test]
    fn blobs_of_a_chain_are_found() {
        let c = chain(&[
            "fake:blob=stun:repeats=6:tcp_ts=-600000",
            "fake:blob=tls_sferum:repeats=6:tcp_ts=-600000",
            "multisplit:pos=2:seqovl=#tls_5ka:seqovl_pattern=tls_5ka",
        ]);
        let mut found = blobs_of(&c);
        found.sort_unstable();
        assert_eq!(found, vec!["stun", "tls_5ka", "tls_sferum"]);
        // Built-in and runtime payloads need no file.
        assert!(blobs_of(&chain(&["fake:blob=fake_default_tls:tcp_md5", "fake:blob=ch_clone"])).is_empty());
    }

    #[test]
    fn labels_are_compact() {
        let base = Recipe::baseline();
        assert_eq!(label(&base.youtube), "fake(google×8) + multisplit+seqovl");
        assert_eq!(label(&base.voice), "fake(discord_udp×6)");
        assert!(base.label().starts_with("YouTube: fake(google×8)"));
    }

    #[test]
    fn build_places_each_chain_in_its_profile() {
        let mut recipe = Recipe::baseline();
        recipe.youtube = chain(&["multidisorder:pos=2,midsld:ip_id=zero"]);
        recipe.discord = chain(&["fake:blob=tls_google:repeats=6:tcp_ts=-600000"]);
        let mut groups = SiteGroups::default();
        let game = groups.add("Game").unwrap();
        groups.add_items(&game, "riotgames.com").unwrap();
        let args = recipe.build(
            Path::new("no-such-dir"),
            Path::new("lists"),
            &["rutracker.org".to_owned()],
            &groups,
        );
        let section = |name: &str| -> Vec<String> {
            let start = args.iter().position(|a| a == &format!("--new={name}")).unwrap();
            args[start + 1..]
                .iter()
                .take_while(|a| !a.starts_with("--new="))
                .cloned()
                .collect()
        };
        let desync = |name: &str| -> Vec<String> {
            section(name).into_iter().filter(|a| a.starts_with("--lua-desync=")).collect()
        };
        assert_eq!(desync("youtube"), vec!["--lua-desync=multidisorder:pos=2,midsld:ip_id=zero"]);
        assert_eq!(desync("discord_media"), vec!["--lua-desync=fake:blob=tls_google:repeats=6:tcp_ts=-600000"]);
        assert_eq!(desync("general_https"), desync("ipset_fallback"));
        assert!(section("general_https")
            .iter()
            .any(|a| a == "--hostlist-domains=x.com,twitter.com,twimg.com,t.co,rutracker.org"));
        assert!(section("discord_voice").contains(&"--payload=all".to_owned()));
        // The group follows the general chain and precedes the built-in
        // TCP profiles.
        assert_eq!(desync("group_g1"), desync("general_https"));
        let at = |name: &str| args.iter().position(|a| a == &format!("--new={name}")).unwrap();
        assert!(at("group_g1") < at("discord_media") && at("group_g1") < at("general_https"));
        // Different recipes get different ids.
        assert_ne!(recipe.id(), Recipe::baseline().id());
    }

    /// Manual check against the real engine: every candidate of every
    /// slot, placed into the config, goes through `winws2 --dry-run`.
    /// The engine only parses the command line and loads the lists; the
    /// driver is not opened and no traffic is touched. Not a CI test:
    /// it needs the engine files in `<repo>/bin`.
    ///
    /// `cargo test engine_accepts_every_candidate -- --ignored --nocapture`
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn engine_accepts_every_candidate() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let bin_dir = repo.join("bin");
        let lists_dir = repo.join("lists");
        let exe = bin_dir.join("winws2-split.exe");
        assert!(exe.is_file(), "no engine at {}", exe.display());
        let mut groups = SiteGroups::default();
        let game = groups.add("Game").unwrap();
        groups.add_items(&game, "riotgames.com 162.249.72.0/24 2a00:1450::200e").unwrap();

        let mut checked = 0usize;
        let mut failed: Vec<String> = Vec::new();
        for slot in Slot::ALL {
            for candidate in candidates(slot) {
                if !available(&candidate, &bin_dir) {
                    continue;
                }
                let mut recipe = Recipe::baseline();
                recipe.set(slot, candidate.clone());
                let args = recipe.build(&bin_dir, &lists_dir, &["rutracker.org".to_owned()], &groups);
                let run = || {
                    std::process::Command::new(&exe)
                        .arg("--dry-run")
                        .args(&args)
                        .current_dir(&bin_dir)
                        // The engine asks for elevation in its manifest;
                        // a dry run does not need it.
                        .env("__COMPAT_LAYER", "RunAsInvoker")
                        .output()
                        .expect("engine did not start")
                };
                // Started hundreds of times in a row, the engine now and
                // then exits at once with no output; a real rejection
                // repeats.
                let mut output = run();
                if !output.status.success() {
                    output = run();
                }
                checked += 1;
                if !output.status.success() {
                    let text = String::from_utf8_lossy(&output.stdout).into_owned()
                        + &String::from_utf8_lossy(&output.stderr);
                    let tail: Vec<&str> = text.lines().rev().take(3).collect();
                    failed.push(format!("{slot:?}: {}\n    {}", candidate.join(" "), tail.join(" | ")));
                }
            }
        }
        println!("checked {checked} configs, rejected {}", failed.len());
        assert!(failed.is_empty(), "the engine rejects:\n{}", failed.join("\n"));
    }

    /// Manual: a group may take the TLS chain of any Flowseal strategy;
    /// the config built with it must pass the engine's dry run (payloads
    /// the chain names get defined, the chain is valid in a group).
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn engine_accepts_flowseal_chains_in_groups() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let bin_dir = repo.join("bin");
        let lists_dir = repo.join("lists");
        let exe = bin_dir.join("winws2.exe");
        assert!(exe.is_file(), "no engine at {}", exe.display());
        let named = crate::engine::flowseal2::tls_chains();
        assert!(named.len() >= 8, "only {} named chains", named.len());
        let mut failed: Vec<String> = Vec::new();
        for known in &named {
            let mut groups = SiteGroups::default();
            let id = groups.add("G").unwrap();
            groups.add_items(&id, "example.com 162.249.72.0/24").unwrap();
            assert!(crate::site_groups::chain_storable(&known.chain), "{} would be dropped on save: {:?}", known.label(), known.chain);
            groups.get_mut(&id).unwrap().chain = Some(known.chain.clone());
            // What is saved must come back the same: an instance the
            // group storage would drop is not offered.
            let mut args = Recipe::baseline().build(&bin_dir, &lists_dir, &[], &groups);
            assert!(args.iter().any(|a| a == &format!("--lua-desync={}", known.chain[0])), "{}", known.label());
            crate::engine::supervisor::Supervisor::fix_leading_new(&mut args);
            let run = || {
                std::process::Command::new(&exe)
                    .arg("--dry-run")
                    .args(&args)
                    .current_dir(&bin_dir)
                    .env("__COMPAT_LAYER", "RunAsInvoker")
                    .output()
                    .expect("engine did not start")
            };
            // Started many times in a row, the engine now and then exits at
            // once with no output; a real rejection repeats.
            let mut output = run();
            for _ in 0..2 {
                if output.status.success() {
                    break;
                }
                output = run();
            }
            if !output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr);
                let tail: Vec<&str> = text.lines().rev().take(3).collect();
                if failed.is_empty() {
                    println!("ARGS-BEGIN
{}
ARGS-END
{text}", args.join("
"));
                }
                failed.push(format!("{}: {}", known.label(), tail.join(" | ")));
            }
        }
        println!("checked {} named chains, rejected {}", named.len(), failed.len());
        assert!(failed.is_empty(), "the engine rejects:\n{}", failed.join("\n"));
    }

    #[test]
    fn budget_follows_the_limit() {
        assert!(budget(Slot::Youtube, 100) >= 35);
        assert!(budget(Slot::General, 30) >= 8);
        assert!(budget(Slot::Discord, 500) <= candidates(Slot::Discord).len());
        // The whole budget goes to the slots that are searched.
        assert_eq!(Slot::SEARCHED.iter().map(|slot| slot.share()).sum::<usize>(), 100);
        assert!(!Slot::SEARCHED.contains(&Slot::Voice));
    }
}

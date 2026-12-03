//! Candidate desync chains for the config generator, plus the history of
//! what was already tried on this machine.
//!
//! The grid follows `blockcheck2` from bol-van/zapret2 (v1.0.8,
//! `blockcheck2.d/standard/*.sh` and `def.inc`): the same desync
//! functions, the same position, fooling and seqovl lists, written with
//! the same argument syntax. Two things differ on purpose:
//!
//! - Phase-0 techniques (`syndata`, `oob`, the `wssize` prefix) are left
//!   out. They act before the host name is known, and the generated config
//!   routes by hostlist, where they do not apply.
//! - blockcheck2 walks its families one after another and may spend a whole
//!   run inside one of them. Here the families are interleaved, so the
//!   first N candidates of a run sample every family; later runs with
//!   "skip already tried" go deeper.
//!
//! `{blob}` stands for the fake payload of the config section a chain is
//! put into (see [`Candidate::args`]).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const BLOB: &str = "{blob}";

/// `FOOLINGS46_TCP` from blockcheck2 `def.inc`, in its order.
const FOOLINGS: [&str; 8] = [
    "tcp_md5",
    "badsum",
    "tcp_seq=-3000",
    "tcp_seq=1000000",
    "tcp_ack=-66000:tcp_ts_up",
    "tcp_ts=-1000",
    "tcp_flags_unset=ACK",
    "tcp_flags_set=SYN",
];

/// The three foolings used where the full list would explode the grid.
const FOOLINGS_SHORT: [&str; 3] = ["tcp_md5", "tcp_seq=-3000", "tcp_ts=-1000"];

/// TLS split positions of `20-multi.sh`, in its order.
const SPLIT_POSITIONS: [&str; 9] = [
    "2",
    "1",
    "sniext+1",
    "sniext+4",
    "host+1",
    "midsld",
    "1,midsld",
    "1,midsld,1220",
    "1,sniext+1,host+1,midsld-2,midsld,midsld+2,endhost-1",
];

/// `fakedsplit`/`fakeddisorder` take a single marker.
const FAKED_POSITIONS: [&str; 3] = ["2", "sniext+1", "midsld"];

/// `23-seqovl.sh`: (seqovl marker, split position) pairs for multidisorder.
const DISORDER_SEQOVL: [(&str, &str); 5] = [
    ("1", "2"),
    ("sniext", "sniext+1"),
    ("sniext+3", "sniext+4"),
    ("midsld-1", "midsld"),
    ("1", "2,midsld"),
];

/// `23-seqovl.sh`: split positions tried with a sequence overlap.
const SPLIT_SEQOVL: [&str; 4] = ["10", "10,sniext+1", "10,sniext+4", "10,midsld"];

/// Sent after the chain for `tcp_md5`: a SYN copy with the MD5 option, so
/// the DPI sees the option from the first packet (`SYNMD5` in blockcheck2).
const SYN_MD5_TAIL: [&str; 3] = [
    "--payload=empty",
    "--out-range=<s1",
    "--lua-desync=send:tcp_md5",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Family {
    /// Chains of the official Windows preset.
    Preset,
    TcpSeg,
    MultiSplit,
    MultiDisorder,
    SeqOvl,
    SplitSeqOvl,
    DisorderSeqOvl,
    Fake,
    FakeAutoTtl,
    FakeTtl,
    FakedSplit,
    FakedDisorder,
    HostFake,
    FakeMulti,
    FakeFaked,
    FakeHostFake,
}

/// One desync chain for a `--payload=tls_client_hello` profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub family: Family,
    /// `--lua-desync` values in execution order, `{blob}` not yet filled.
    desync: Vec<String>,
    /// Arguments that must close the profile (they change the payload and
    /// range filters for everything after them).
    tail: &'static [&'static str],
}

impl Candidate {
    fn new(family: Family, desync: &[String]) -> Self {
        Self {
            family,
            desync: desync.to_vec(),
            tail: &[],
        }
    }

    /// Canonical text of the chain: the identity used by the history, so
    /// it survives reordering of the grid.
    pub fn key(&self) -> String {
        let mut key = self.desync.join(" ");
        for arg in self.tail {
            key.push(' ');
            key.push_str(arg);
        }
        key
    }

    /// Short stable id for the UI and for saved profiles.
    pub fn id(&self) -> String {
        // FNV-1a: stable across builds, unlike the std hasher.
        let mut hash: u32 = 0x811c_9dc5;
        for byte in self.key().bytes() {
            hash ^= u32::from(byte);
            hash = hash.wrapping_mul(0x0100_0193);
        }
        format!("gen-{hash:08x}")
    }

    /// Compact human-readable form: the chain without the blob argument
    /// and the default `repeats=1`.
    pub fn label(&self) -> String {
        let mut parts: Vec<String> = self
            .desync
            .iter()
            .map(|instance| {
                instance
                    .split(':')
                    .filter(|arg| {
                        *arg != "repeats=1"
                            && *arg != "blob={blob}"
                            && *arg != "seqovl_pattern={blob}"
                    })
                    .map(|arg| arg.replace("#{blob}", "blob"))
                    .collect::<Vec<_>>()
                    .join(":")
            })
            .collect();
        if !self.tail.is_empty() {
            parts.push("SYN с md5".to_owned());
        }
        parts.join(" + ")
    }

    /// The chain as bare `--lua-desync` values with `blob` as the fake
    /// payload, without the closing arguments: the form a profile of a
    /// mixed config takes (see `strategy_mix`).
    pub fn desync(&self, blob: &str) -> Vec<String> {
        self.desync.iter().map(|instance| instance.replace(BLOB, blob)).collect()
    }

    /// The chain as engine arguments, with `blob` as the fake payload.
    pub fn args(&self, blob: &str) -> Vec<String> {
        self.desync
            .iter()
            .map(|instance| format!("--lua-desync={}", instance.replace(BLOB, blob)))
            .chain(self.tail.iter().map(|arg| (*arg).to_owned()))
            .collect()
    }
}

/// `fake` with the section blob: variant V1 of `25-fake.sh`.
fn fake(fooling: &str) -> String {
    format!("fake:blob={BLOB}:{fooling}:repeats=1")
}

fn family_candidates(family: Family) -> Vec<Candidate> {
    let one = |desync: String| Candidate::new(family, &[desync]);
    let two = |a: String, b: String| Candidate::new(family, &[a, b]);
    let overlaps = [
        "seqovl=1".to_owned(),
        format!("seqovl=#{BLOB}:seqovl_pattern={BLOB}"),
    ];
    match family {
        Family::Preset => vec![
            // YouTube and general TLS profiles of preset2_example.cmd.
            two(
                format!("fake:blob={BLOB}:tcp_md5:repeats=11:tls_mod=rnd,dupsid,sni=www.google.com"),
                "multidisorder:pos=1,midsld".to_owned(),
            ),
            two(
                format!("fake:blob={BLOB}:tcp_md5:tcp_seq=-10000:repeats=6"),
                "multidisorder:pos=midsld".to_owned(),
            ),
            // config.default of zapret2.
            two(
                format!("fake:blob={BLOB}:tcp_md5:tcp_seq=-10000:repeats=1"),
                "multidisorder:pos=1,midsld".to_owned(),
            ),
        ],
        Family::TcpSeg => {
            let mut out = Vec::new();
            for repeats in ["1", "20"] {
                for pos in ["1", "midsld"] {
                    out.push(one(format!("tcpseg:pos=0,{pos}:ip_id=rnd:repeats={repeats}")));
                }
            }
            out
        }
        Family::MultiSplit => SPLIT_POSITIONS
            .iter()
            .map(|pos| one(format!("multisplit:pos={pos}")))
            .collect(),
        Family::MultiDisorder => SPLIT_POSITIONS
            .iter()
            .map(|pos| one(format!("multidisorder:pos={pos}")))
            .collect(),
        Family::SeqOvl => overlaps
            .iter()
            .map(|overlap| two(format!("tcpseg:pos=0,-1:{overlap}"), "drop".to_owned()))
            .collect(),
        Family::SplitSeqOvl => {
            let mut out = Vec::new();
            for pos in SPLIT_SEQOVL {
                for overlap in &overlaps {
                    out.push(one(format!("multisplit:pos={pos}:{overlap}")));
                }
            }
            out
        }
        Family::DisorderSeqOvl => {
            let mut out = Vec::new();
            for (seqovl, pos) in DISORDER_SEQOVL {
                out.push(one(format!("multidisorder:pos={pos}:seqovl={seqovl}")));
                out.push(one(format!(
                    "multidisorder:pos={pos}:seqovl={seqovl}:seqovl_pattern={BLOB}"
                )));
            }
            out
        }
        Family::Fake => {
            let mut out = Vec::new();
            // V1 and V3 with every fooling, V4 and V5 with the short list.
            for fooling in FOOLINGS {
                out.push(one(fake(fooling)));
            }
            out.push(Candidate {
                family,
                desync: vec![fake("tcp_md5")],
                tail: &SYN_MD5_TAIL,
            });
            for fooling in FOOLINGS {
                out.push(two(
                    format!("fake:blob=0x00000000:{fooling}:repeats=1"),
                    format!("fake:blob={BLOB}:{fooling}:tls_mod=rnd,dupsid:repeats=1"),
                ));
            }
            for fooling in FOOLINGS_SHORT {
                out.push(one(format!(
                    "multisplit:blob={BLOB}:{fooling}:pos=2:nodrop:repeats=1"
                )));
            }
            for fooling in FOOLINGS_SHORT {
                out.push(one(format!(
                    "fake:blob={BLOB}:{fooling}:tls_mod=rnd,dupsid,padencap:repeats=1"
                )));
            }
            out
        }
        Family::FakeAutoTtl => (1..=5)
            .map(|delta| one(fake(&format!("ip_autottl=-{delta},3-20"))))
            .collect(),
        Family::FakeTtl => (2..=8)
            .map(|ttl| one(fake(&format!("ip_ttl={ttl}"))))
            .collect(),
        Family::FakedSplit | Family::FakedDisorder => {
            let func = if family == Family::FakedSplit {
                "fakedsplit"
            } else {
                "fakeddisorder"
            };
            let mut out = Vec::new();
            for fooling in FOOLINGS_SHORT {
                for pos in FAKED_POSITIONS {
                    out.push(one(format!("{func}:pos={pos}:{fooling}:repeats=1")));
                }
            }
            out
        }
        Family::HostFake => {
            let mut out = Vec::new();
            for fooling in FOOLINGS_SHORT {
                for variant in ["", "nofake1:", "midhost=midsld:", "disorder_after:"] {
                    out.push(one(format!("hostfakesplit:{variant}{fooling}:repeats=1")));
                }
            }
            out
        }
        Family::FakeMulti => {
            let mut out = Vec::new();
            for fooling in FOOLINGS_SHORT {
                for func in ["multidisorder", "multisplit"] {
                    for pos in ["1,midsld", "midsld"] {
                        out.push(two(fake(fooling), format!("{func}:pos={pos}")));
                    }
                }
            }
            out
        }
        Family::FakeFaked => {
            let mut out = Vec::new();
            for fooling in FOOLINGS_SHORT {
                for func in ["fakedsplit", "fakeddisorder"] {
                    out.push(two(fake(fooling), format!("{func}:pos=midsld:{fooling}")));
                }
            }
            out
        }
        Family::FakeHostFake => {
            let mut out = Vec::new();
            for fooling in FOOLINGS_SHORT {
                for variant in ["", "nofake1:"] {
                    out.push(two(
                        fake(fooling),
                        format!("hostfakesplit:{variant}{fooling}:repeats=1"),
                    ));
                }
            }
            out
        }
    }
}

/// Families in the order their first candidates are tried. Combined
/// chains (fake + split) come early: they are what works most often
/// against the DPI this tool is used with, while blockcheck2 reaches them
/// last only because it builds up from the simple techniques.
const ORDER: [Family; 16] = [
    Family::Preset,
    Family::FakeMulti,
    Family::Fake,
    Family::MultiDisorder,
    Family::MultiSplit,
    Family::HostFake,
    Family::FakedDisorder,
    Family::FakedSplit,
    Family::DisorderSeqOvl,
    Family::SplitSeqOvl,
    Family::FakeFaked,
    Family::FakeHostFake,
    Family::FakeAutoTtl,
    Family::SeqOvl,
    Family::TcpSeg,
    Family::FakeTtl,
];

/// Every candidate, families interleaved round-robin: the first pass
/// takes the first chain of each family, the second pass the second, and
/// so on, so any prefix of the list covers the families evenly.
pub fn grid() -> Vec<Candidate> {
    let mut queues: Vec<std::collections::VecDeque<Candidate>> = ORDER
        .iter()
        .map(|family| family_candidates(*family).into())
        .collect();
    let mut out = Vec::new();
    loop {
        let before = out.len();
        for queue in &mut queues {
            if let Some(candidate) = queue.pop_front() {
                out.push(candidate);
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

// ----------------------------------------------------------------------
// History of tried chains
// ----------------------------------------------------------------------

/// What happened to one chain the last time it was tried here.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Tried {
    /// Unix time of the test.
    pub at: u64,
    /// The quick check passed (YouTube and the custom site opened).
    pub passed: bool,
    /// Score of the full check, when the chain got that far.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<u32>,
    /// Response time of the quick check, when it passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<u64>,
}

/// Version of the history file; a file of another version is read as
/// empty. Raised when earlier results cannot be trusted.
///
/// 2: before it the probes reused kept-alive connections, so most chains
/// were recorded with the result of a connection opened under another
/// chain (see `DiagnosticsService::probe_client`).
const HISTORY_VERSION: u32 = 2;

/// Chains already tried on this machine, keyed by [`Candidate::key`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct History {
    /// Missing in files written before versions existed: read as 0.
    #[serde(default)]
    version: u32,
    #[serde(default)]
    pub tried: BTreeMap<String, Tried>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            version: HISTORY_VERSION,
            tried: BTreeMap::new(),
        }
    }
}

impl History {
    fn path() -> PathBuf {
        crate::platform::settings::config_dir().join("generator_history.json")
    }

    /// A missing or unreadable file is an empty history.
    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Unreadable text and files of another version are an empty history.
    fn parse(text: &str) -> Self {
        serde_json::from_str::<Self>(text)
            .ok()
            .filter(|history| history.version == HISTORY_VERSION)
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(Self::path(), text).map_err(|e| e.to_string())
    }

    pub fn clear() -> Result<(), String> {
        match std::fs::remove_file(Self::path()) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn record_screen(&mut self, key: String, at: u64, passed: bool) {
        self.tried.insert(key, Tried { at, passed, score: None, ms: None });
    }

    /// Records a quick check together with its response time.
    pub fn record(&mut self, key: String, at: u64, passed: bool, ms: Option<u64>) {
        self.tried.insert(key, Tried { at, passed, score: None, ms });
    }

    /// The fastest passed entry among the keys starting with `prefix`,
    /// without the prefix.
    pub fn best(&self, prefix: &str) -> Option<String> {
        self.tried
            .iter()
            .filter(|(key, tried)| key.starts_with(prefix) && tried.passed)
            .min_by_key(|(_, tried)| tried.ms.unwrap_or(u64::MAX))
            .map(|(key, _)| key[prefix.len()..].to_owned())
    }

    pub fn record_score(&mut self, key: &str, score: u32) {
        if let Some(entry) = self.tried.get_mut(key) {
            entry.score = Some(score);
        }
    }
}

/// The candidates of one run: the grid in order, without the chains the
/// history already holds when `skip_tried` is set, cut to `limit`.
/// Also returns how many chains were skipped as already tried.
pub fn plan(history: &History, skip_tried: bool, limit: usize) -> (Vec<Candidate>, usize) {
    let all = grid();
    let total = all.len();
    let fresh: Vec<Candidate> = all
        .into_iter()
        .filter(|c| !skip_tried || !history.tried.contains_key(&c.key()))
        .collect();
    let skipped = total - fresh.len();
    (fresh.into_iter().take(limit).collect(), skipped)
}

/// Finalists for the full check: passed candidates in run order, but one
/// per family first, so the precise check compares different techniques
/// instead of eight flavours of the first one that worked.
pub fn pick_finalists(passed: &[Candidate], limit: usize) -> Vec<Candidate> {
    let mut queues: BTreeMap<usize, std::collections::VecDeque<&Candidate>> = BTreeMap::new();
    let mut family_order: Vec<Family> = Vec::new();
    for candidate in passed {
        let slot = match family_order.iter().position(|f| *f == candidate.family) {
            Some(slot) => slot,
            None => {
                family_order.push(candidate.family);
                family_order.len() - 1
            }
        };
        queues.entry(slot).or_default().push_back(candidate);
    }
    let mut out = Vec::new();
    while out.len() < limit {
        let before = out.len();
        for queue in queues.values_mut() {
            if out.len() == limit {
                break;
            }
            if let Some(candidate) = queue.pop_front() {
                out.push(candidate.clone());
            }
        }
        if out.len() == before {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn grid_is_large_and_unique() {
        let all = grid();
        assert!(all.len() >= 120, "grid has only {} candidates", all.len());
        let keys: HashSet<String> = all.iter().map(Candidate::key).collect();
        assert_eq!(keys.len(), all.len(), "duplicate chains in the grid");
        let ids: HashSet<String> = all.iter().map(Candidate::id).collect();
        assert_eq!(ids.len(), all.len(), "id collision in the grid");
    }

    #[test]
    fn first_candidates_cover_every_family() {
        let all = grid();
        let head: HashSet<Family> = all.iter().take(ORDER.len()).map(|c| c.family).collect();
        assert_eq!(head.len(), ORDER.len());
        assert_eq!(all[0].family, Family::Preset);
    }

    #[test]
    fn args_fill_the_blob_and_keep_the_tail_last() {
        for candidate in grid() {
            let args = candidate.args("tls_google");
            assert!(!args.is_empty());
            for arg in &args {
                assert!(!arg.contains('{'), "unfilled placeholder in {arg}");
                assert!(!arg.contains(' '), "argument with a space: {arg}");
                assert!(!arg.contains("::"), "empty desync argument in {arg}");
                assert!(!arg.ends_with(':'), "trailing separator in {arg}");
            }
            assert!(args[0].starts_with("--lua-desync="));
            // Filters after the chain would cut the chain itself off.
            if let Some(tail_at) = args.iter().position(|a| a.starts_with("--payload=")) {
                assert_eq!(args.len() - tail_at, SYN_MD5_TAIL.len());
            }
        }
    }

    #[test]
    fn known_chains_match_blockcheck2_syntax() {
        let all: HashSet<String> = grid()
            .iter()
            .map(|c| c.args("fake_default_tls").join(" "))
            .collect();
        for expected in [
            "--lua-desync=multisplit:pos=1,sniext+1,host+1,midsld-2,midsld,midsld+2,endhost-1",
            "--lua-desync=tcpseg:pos=0,-1:seqovl=1 --lua-desync=drop",
            "--lua-desync=multisplit:pos=10,midsld:seqovl=#fake_default_tls:seqovl_pattern=fake_default_tls",
            "--lua-desync=multidisorder:pos=sniext+1:seqovl=sniext:seqovl_pattern=fake_default_tls",
            "--lua-desync=fake:blob=fake_default_tls:tcp_seq=-3000:repeats=1",
            "--lua-desync=fake:blob=0x00000000:badsum:repeats=1 --lua-desync=fake:blob=fake_default_tls:badsum:tls_mod=rnd,dupsid:repeats=1",
            "--lua-desync=multisplit:blob=fake_default_tls:tcp_ts=-1000:pos=2:nodrop:repeats=1",
            "--lua-desync=fakedsplit:pos=sniext+1:tcp_md5:repeats=1",
            "--lua-desync=hostfakesplit:midhost=midsld:tcp_md5:repeats=1",
            "--lua-desync=fake:blob=fake_default_tls:tcp_md5:repeats=1 --lua-desync=multidisorder:pos=1,midsld",
            "--lua-desync=fake:blob=fake_default_tls:tcp_md5:repeats=1 --lua-desync=hostfakesplit:nofake1:tcp_md5:repeats=1",
            "--lua-desync=fake:blob=fake_default_tls:tcp_md5:repeats=1 --payload=empty --out-range=<s1 --lua-desync=send:tcp_md5",
        ] {
            assert!(all.contains(expected), "missing chain: {expected}");
        }
    }

    #[test]
    fn label_is_compact() {
        let all = grid();
        let fake_multi = all.iter().find(|c| c.family == Family::FakeMulti).unwrap();
        assert_eq!(fake_multi.label(), "fake:tcp_md5 + multidisorder:pos=1,midsld");
        let overlap = all.iter().find(|c| c.family == Family::SplitSeqOvl).unwrap();
        assert_eq!(overlap.label(), "multisplit:pos=10:seqovl=1");
    }

    #[test]
    fn plan_skips_tried_and_respects_the_limit() {
        let all = grid();
        let mut history = History::default();
        for candidate in all.iter().take(10) {
            history.record_screen(candidate.key(), 1, false);
        }
        let (run, skipped) = plan(&history, true, 20);
        assert_eq!(skipped, 10);
        assert_eq!(run.len(), 20);
        assert_eq!(run[0], all[10]);

        let (run, skipped) = plan(&history, false, 5);
        assert_eq!(skipped, 0);
        assert_eq!(run[0], all[0]);
        assert_eq!(run.len(), 5);
    }

    #[test]
    fn finalists_prefer_different_families() {
        let all = grid();
        let fakes: Vec<Candidate> = all.iter().filter(|c| c.family == Family::Fake).take(5).cloned().collect();
        let split = all.iter().find(|c| c.family == Family::MultiSplit).unwrap().clone();
        let mut passed = fakes.clone();
        passed.push(split.clone());
        let picked = pick_finalists(&passed, 3);
        assert_eq!(picked, vec![fakes[0].clone(), split, fakes[1].clone()]);
    }

    #[test]
    fn history_round_trips_through_json() {
        let mut history = History::default();
        history.record_screen("multisplit:pos=2".to_owned(), 42, true);
        history.record_score("multisplit:pos=2", 5);
        let text = serde_json::to_string(&history).unwrap();
        let back = History::parse(&text);
        assert_eq!(back.tried, history.tried);
    }

    #[test]
    fn history_of_another_version_is_dropped() {
        // Written before versions existed: results of reused connections.
        let old = r#"{"tried":{"y:multisplit:pos=2":{"at":1,"passed":true,"ms":31}}}"#;
        assert!(History::parse(old).tried.is_empty());
        let current = format!(
            r#"{{"version":{HISTORY_VERSION},"tried":{{"y:multisplit:pos=2":{{"at":1,"passed":true,"ms":310}}}}}}"#
        );
        assert_eq!(History::parse(&current).tried.len(), 1);
        assert!(History::parse("not json").tried.is_empty());
    }
}

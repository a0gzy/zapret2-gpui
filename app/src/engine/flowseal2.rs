//! Flowseal zapret-discord-youtube strategies for zapret2 (winws2).
//!
//! Flowseal moved the collection to zapret2 (release 2.0.0): every
//! strategy is a `general*.bat` that starts `winws2.exe` with profile
//! sections, `--template`/`--import` blocks, a blob table in
//! `lua/blobs.lua` and optional GameFilter / YouTube WS parts that the
//! collection's `service.bat` fills in.
//!
//! Unlike the kinlay0 import (translated into Rust data once), these
//! files are parsed at run time, so the same code serves the copies
//! bundled with the program (`strategies/imported/flowseal`, pinned in
//! `PIN`) and the copies the user downloads from GitHub with one button
//! (`configs/flowseal`). A downloaded file with the same name replaces
//! the bundled one; new names simply appear.
//!
//! Security boundary: downloaded files come from the network and the
//! engine runs elevated. The parser therefore accepts only a fixed set
//! of engine options, list paths only as plain file names inside our
//! lists folder, Lua only from the scripts that ship with the program
//! (never a downloaded `.lua`) plus one inline form (`name=string.rep(
//! string.char(N),M)`), and blobs only as `.bin` files named in the
//! blob table. Anything else makes the strategy unusable with a reason
//! shown in the UI, instead of reaching the engine command line.

// The service binary uses the catalog and the argument builder only;
// the GitHub download and the source info are window-side.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Id prefix of every strategy from this collection.
pub const ID_PREFIX: &str = "fs2-";

/// GitHub repository the update button downloads from.
pub const REPO: &str = "flowseal/zapret-discord-youtube";

/// Bundled copies: (file name, contents). Pinned commit in PIN.
static BUNDLED: &[(&str, &str)] = &[
    ("general.bat", include_str!("../../../strategies/imported/flowseal/general.bat")),
    ("general (ALT).bat", include_str!("../../../strategies/imported/flowseal/general (ALT).bat")),
    ("general (ALT2).bat", include_str!("../../../strategies/imported/flowseal/general (ALT2).bat")),
    ("general (ALT3).bat", include_str!("../../../strategies/imported/flowseal/general (ALT3).bat")),
    ("general (ALT4).bat", include_str!("../../../strategies/imported/flowseal/general (ALT4).bat")),
    ("general (ALT5).bat", include_str!("../../../strategies/imported/flowseal/general (ALT5).bat")),
    ("general (ALT6).bat", include_str!("../../../strategies/imported/flowseal/general (ALT6).bat")),
    ("general (ALT7).bat", include_str!("../../../strategies/imported/flowseal/general (ALT7).bat")),
    ("general (ALT8).bat", include_str!("../../../strategies/imported/flowseal/general (ALT8).bat")),
    ("general (ALT9).bat", include_str!("../../../strategies/imported/flowseal/general (ALT9).bat")),
    ("general (ALT10).bat", include_str!("../../../strategies/imported/flowseal/general (ALT10).bat")),
    ("general (ALT11).bat", include_str!("../../../strategies/imported/flowseal/general (ALT11).bat")),
    ("general (ALT12).bat", include_str!("../../../strategies/imported/flowseal/general (ALT12).bat")),
    ("general (ALT13).bat", include_str!("../../../strategies/imported/flowseal/general (ALT13).bat")),
    ("general (ALT14).bat", include_str!("../../../strategies/imported/flowseal/general (ALT14).bat")),
    ("general (EXP).bat", include_str!("../../../strategies/imported/flowseal/general (EXP).bat")),
    ("general (FAKE TLS AUTO).bat", include_str!("../../../strategies/imported/flowseal/general (FAKE TLS AUTO).bat")),
    ("general (FAKE TLS AUTO ALT).bat", include_str!("../../../strategies/imported/flowseal/general (FAKE TLS AUTO ALT).bat")),
    ("general (FAKE TLS AUTO ALT2).bat", include_str!("../../../strategies/imported/flowseal/general (FAKE TLS AUTO ALT2).bat")),
    ("general (FAKE TLS AUTO ALT3).bat", include_str!("../../../strategies/imported/flowseal/general (FAKE TLS AUTO ALT3).bat")),
    ("general (FAKE TLS AUTO ALT4).bat", include_str!("../../../strategies/imported/flowseal/general (FAKE TLS AUTO ALT4).bat")),
    ("general (SIMPLE FAKE).bat", include_str!("../../../strategies/imported/flowseal/general (SIMPLE FAKE).bat")),
    ("general (SIMPLE FAKE ALT).bat", include_str!("../../../strategies/imported/flowseal/general (SIMPLE FAKE ALT).bat")),
    ("general (SIMPLE FAKE ALT2).bat", include_str!("../../../strategies/imported/flowseal/general (SIMPLE FAKE ALT2).bat")),
];

static BUNDLED_BLOBS_LUA: &str = include_str!("../../../strategies/imported/flowseal/blobs.lua");
static BUNDLED_VERSION: &str = include_str!("../../../strategies/imported/flowseal/version.txt");

/// Flowseal's own target list for its test script (utils/targets.txt).
pub static BUNDLED_TARGETS: &str = include_str!("../../../strategies/imported/flowseal/targets.txt");

/// Lua scripts the collection may load that ship with this program.
/// The first two are always loaded; blobs.lua is replaced by our own
/// `--blob` registration.
const KNOWN_LUA: &[&str] = &[
    "zapret-lib.lua",
    "zapret-antidpi.lua",
    "blobs.lua",
    "quic-upgrade.lua",
    "wssize-compensate.lua",
    "wssize-retry.lua",
];

/// Lists the strategies may reference; all live in our lists folder.
fn valid_list_file(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.ends_with(".txt")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        && !name.contains("..")
}

fn valid_ident(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes().next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn valid_bin_file(name: &str) -> bool {
    name.len() <= 96
        && name.ends_with(".bin")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        && !name.contains("..")
}

/// Port list of a `--wf-*`/`--filter-*` option: digits, commas, ranges.
fn valid_ports(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && s.split(',').all(|part| {
            let ok = |p: &str| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit());
            match part.split_once('-') {
                Some((a, b)) => ok(a) && ok(b),
                None => ok(part),
            }
        })
}

/// One token of a profile after parsing. Lists and game ports stay
/// symbolic until the supervisor resolves them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arg {
    /// Taken over verbatim.
    Plain(String),
    /// `<prefix><resolved path of list file>`, e.g. `--hostlist=`.
    List { prefix: String, file: String },
    /// `<prefix><ports>` where `{GT}`/`{GU}` stand for the game ports.
    Ports { prefix: String, spec: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub slug: String,
    pub args: Vec<Arg>,
    /// GameFilter sections: only with the game mode on.
    pub game: bool,
}

/// A parsed strategy file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedBat {
    /// `--wf-tcp-out` / `--wf-udp-out` port specs, may hold `{GT}`/`{GU}`.
    pub wf_tcp: String,
    pub wf_udp: String,
    pub wf_tcp_empty: bool,
    /// Extra Lua scripts (beyond lib and antidpi), in load order.
    pub lua_extras: Vec<String>,
    /// Inline Lua blob definitions (`name=string.rep(...)`).
    pub lua_inline: Vec<String>,
    /// `--blob=name:0x..` definitions from the file.
    pub inline_blobs: Vec<String>,
    /// Other accepted global options (`--ipcache-*`).
    pub globals: Vec<String>,
    /// Where the YouTube WS profile goes (index into profiles), if the
    /// file has the `%YoutubeWSProfile%` placeholder.
    pub youtube_ws_at: Option<usize>,
    pub profiles: Vec<Profile>,
    /// Blob names the desync chains reference that need a file.
    pub blobs: Vec<String>,
}

/// YouTube WS mode (service.bat menu item 7). Default as upstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YoutubeWs {
    Disabled,
    Fake,
    Disorder,
    Disorder2,
}

impl YoutubeWs {
    pub const ALL: [YoutubeWs; 4] = [Self::Disorder, Self::Disorder2, Self::Fake, Self::Disabled];

    pub fn from_setting(s: &str) -> Self {
        match s {
            "disabled" => Self::Disabled,
            "ws-fake" => Self::Fake,
            "ws-disorder2" => Self::Disorder2,
            _ => Self::Disorder,
        }
    }

    pub fn setting(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Fake => "ws-fake",
            Self::Disorder => "ws-disorder",
            Self::Disorder2 => "ws-disorder2",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Выключен",
            Self::Fake => "ws-fake",
            Self::Disorder => "ws-disorder",
            Self::Disorder2 => "ws-disorder2",
        }
    }

    fn actions(self) -> &'static [&'static str] {
        match self {
            Self::Disabled => &[],
            Self::Fake => &[
                "--lua-desync=fake:blob=gz:tcp_seq=-10000:tcp_ack=-66000:ip_id=zero:repeats=5",
                "--lua-desync=multidisorder:pos=1,midsld:ip_id=zero",
            ],
            Self::Disorder => &["--lua-desync=multidisorder:pos=1,midsld-1:ip_id=zero"],
            Self::Disorder2 => &["--lua-desync=multidisorder:pos=1,sld+2,midsld+2,endhost-3:ip_id=zero"],
        }
    }
}

// ----------------------------------------------------------------------
// Parsing
// ----------------------------------------------------------------------

/// The engine command of a .bat: from the `winws2.exe` token to the end
/// of the caret-continued command, split into arguments the way cmd does
/// for our purposes (double quotes group and are dropped).
fn command_tokens(text: &str) -> Result<Vec<String>, String> {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.to_ascii_lowercase().contains("winws2.exe"))
        .ok_or("в файле нет запуска winws2.exe")?;
    let mut joined = String::new();
    let mut continued = true;
    for line in &lines[start..] {
        let trimmed = line.trim_end_matches(['\r', ' ', '\t']);
        let lead = trimmed.trim_start();
        if !continued {
            // A line without a caret ends the command; a blank line right
            // after a caret is swallowed by cmd and the next line goes on.
            break;
        }
        if lead.starts_with("::") || lead.to_ascii_lowercase().starts_with("rem ") {
            continue;
        }
        if lead.is_empty() {
            continue;
        }
        match trimmed.strip_suffix('^') {
            Some(body) => {
                joined.push_str(body);
                joined.push(' ');
            }
            None => {
                joined.push_str(trimmed);
                continued = false;
            }
        }
    }

    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut has = false;
    for ch in joined.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                has = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if has {
                    tokens.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has {
        tokens.push(cur);
    }
    let exe = tokens
        .iter()
        .position(|t| t.to_ascii_lowercase().ends_with("winws2.exe"))
        .ok_or("не найден winws2.exe в команде")?;
    Ok(tokens.split_off(exe + 1))
}

fn slugify(s: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('_');
            dash = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        out.push('p');
    }
    out
}

fn substitute_vars(token: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = token;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let end = after.find('%').ok_or_else(|| format!("незакрытая переменная в {token}"))?;
        let var = &after[..end];
        let value = match var {
            "LISTS" => "{L}",
            "BIN" => "{B}",
            "LUA" => "{LUA}",
            "GameFilterTCP" => "{GT}",
            "GameFilterUDP" => "{GU}",
            "GameFilter" => "{GT}",
            "YoutubeWSOptions" => "{YWS_OPTS}",
            "YoutubeWSProfile" => "{YWS_PROFILE}",
            other => return Err(format!("неизвестная переменная %{other}%")),
        };
        out.push_str(value);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Options a profile section may carry, with how to check the value.
enum Kind {
    Ports,
    List,
    Text,
    /// Only `[a-z0-9_,]`.
    Words,
    Desync,
    Range,
}

fn profile_option(name: &str) -> Option<Kind> {
    Some(match name {
        "--filter-tcp" | "--filter-udp" => Kind::Ports,
        "--filter-l7" | "--payload" => Kind::Words,
        "--hostlist" | "--hostlist-exclude" | "--ipset" | "--ipset-exclude" => Kind::List,
        "--hostlist-domains" | "--hostlist-exclude-domains" | "--ipset-ip" | "--ipset-exclude-ip" => {
            Kind::Text
        }
        "--lua-desync" => Kind::Desync,
        "--out-range" | "--in-range" => Kind::Range,
        _ => return None,
    })
}

fn check_text(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 4096
        && v.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_,:/*".contains(&b))
}

fn check_words(v: &str) -> bool {
    !v.is_empty() && v.len() <= 256 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b',')
}

fn check_range(v: &str) -> bool {
    !v.is_empty() && v.len() <= 32 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"-<>.".contains(&b))
}

/// `func:arg=v:arg2=v2`. Values are strings for the Lua function, never
/// code; still restricted to a conservative alphabet.
fn check_desync(v: &str) -> bool {
    let mut parts = v.split(':');
    let Some(func) = parts.next() else { return false };
    valid_ident(func)
        && v.len() <= 1024
        && v
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_:=,.+-#<>".contains(&b))
}

/// Blob names a desync value references (blob=, seqovl_pattern=,
/// pattern=, fallback=), skipping inline hex values.
fn referenced_blobs(desync: &str) -> Vec<String> {
    desync
        .split(':')
        .skip(1)
        .filter_map(|kv| kv.split_once('='))
        .filter(|(k, _)| matches!(*k, "blob" | "seqovl_pattern" | "pattern" | "fallback"))
        .map(|(_, v)| v.to_owned())
        .filter(|v| !v.starts_with("0x") && valid_ident(v))
        .collect()
}

/// Parses blobs.lua's table: `name = "file.bin",`.
pub fn parse_blob_table(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(start) = text.find("local blobs") else { return map };
    for line in text[start..].lines().skip(1) {
        let line = line.trim();
        if line.starts_with('}') {
            break;
        }
        let Some((name, rest)) = line.split_once('=') else { continue };
        let name = name.trim();
        let file = rest.trim().trim_end_matches(',').trim().trim_matches('"');
        if valid_ident(name) && valid_bin_file(file) {
            map.insert(name.to_owned(), file.to_owned());
        }
    }
    map
}

/// Inline Lua the parser lets through: `name=string.rep(string.char(N),M)`.
fn inline_lua_blob(code: &str) -> Option<String> {
    let (name, rest) = code.split_once('=')?;
    let inner = rest.strip_prefix("string.rep(string.char(")?.strip_suffix(')')?;
    let (byte, count) = inner.split_once("),")?;
    let byte_ok = byte.len() <= 3 && byte.bytes().all(|b| b.is_ascii_digit()) && byte.parse::<u16>().ok()? < 256;
    let count_ok = count.len() <= 5 && count.bytes().all(|b| b.is_ascii_digit());
    (valid_ident(name) && byte_ok && count_ok).then(|| name.to_owned())
}

/// Built-in engine blobs that need no registration.
fn builtin_blob(name: &str) -> bool {
    name.starts_with("fake_default_") || name == "ch_clone" || name == "gz"
}

pub fn parse_bat(text: &str, blob_table: &HashMap<String, String>) -> Result<ParsedBat, String> {
    let raw = command_tokens(text)?;
    let mut parsed = ParsedBat::default();
    let mut templates: HashMap<String, Vec<String>> = HashMap::new();
    // Sections as (name, tokens, is_template)
    let mut sections: Vec<(Option<String>, Vec<String>)> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut defined_blobs: HashSet<String> = HashSet::new();

    let flush = |current: &mut Vec<String>, sections: &mut Vec<(Option<String>, Vec<String>)>| {
        if !current.is_empty() {
            sections.push((None, std::mem::take(current)));
        }
    };

    for token in raw {
        let token = substitute_vars(&token)?;
        if token == "{YWS_OPTS}" {
            continue;
        }
        if token == "{YWS_PROFILE}" {
            flush(&mut current, &mut sections);
            sections.push((Some("{YWS}".into()), Vec::new()));
            continue;
        }
        if token == "--new" {
            flush(&mut current, &mut sections);
            continue;
        }
        let (opt, value) = match token.split_once('=') {
            Some((o, v)) => (o.to_owned(), Some(v.to_owned())),
            None => (token.clone(), None),
        };
        // Global options, wherever they appear.
        match opt.as_str() {
            "--wf-tcp-out" | "--wf-udp-out" | "--wf-tcp" | "--wf-udp" => {
                let v = value.unwrap_or_default();
                let cleaned: Vec<&str> = v.split(',').filter(|p| !p.is_empty()).collect();
                let check: Vec<&str> = cleaned.iter().copied().filter(|p| *p != "{GT}" && *p != "{GU}").collect();
                if !check.is_empty() && !valid_ports(&check.join(",")) {
                    return Err(format!("неверные порты в {opt}"));
                }
                if opt.contains("tcp") {
                    parsed.wf_tcp = cleaned.join(",");
                } else {
                    parsed.wf_udp = cleaned.join(",");
                }
                continue;
            }
            "--wf-tcp-empty" => {
                parsed.wf_tcp_empty = value.as_deref() != Some("0");
                continue;
            }
            "--lua-init" => {
                let v = value.unwrap_or_default();
                if let Some(path) = v.strip_prefix('@') {
                    let file = path.rsplit(['/', '\\', '}']).next().unwrap_or(path);
                    if !KNOWN_LUA.contains(&file) {
                        return Err(format!("нужен скрипт {file}, которого нет в программе"));
                    }
                    if !matches!(file, "zapret-lib.lua" | "zapret-antidpi.lua" | "blobs.lua")
                        && !parsed.lua_extras.iter().any(|f| f == file)
                    {
                        parsed.lua_extras.push(file.to_owned());
                    }
                } else if let Some(name) = inline_lua_blob(&v) {
                    defined_blobs.insert(name);
                    parsed.lua_inline.push(v);
                } else {
                    return Err("встроенный Lua-код в --lua-init не поддерживается".into());
                }
                continue;
            }
            "--blob" => {
                let v = value.unwrap_or_default();
                let (name, data) = v.split_once(':').ok_or("неверный --blob")?;
                if !valid_ident(name) {
                    return Err("неверное имя в --blob".into());
                }
                if let Some(hex) = data.strip_prefix("0x") {
                    if hex.is_empty() || hex.len() > 4096 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err("неверные данные в --blob".into());
                    }
                    parsed.inline_blobs.push(format!("--blob={name}:{data}"));
                    defined_blobs.insert(name.to_owned());
                } else {
                    return Err("--blob с файлом не поддерживается".into());
                }
                continue;
            }
            "--ipcache-hostname" | "--ipcache-lifetime" => {
                let v = value.unwrap_or_default();
                if v.is_empty() || v.len() > 10 || !v.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(format!("неверное значение {opt}"));
                }
                let g = format!("{opt}={v}");
                if !parsed.globals.contains(&g) {
                    parsed.globals.push(g);
                }
                continue;
            }
            "--ctrack-disable" | "--debug" => continue,
            _ => {}
        }
        current.push(token);
    }
    flush(&mut current, &mut sections);

    // Templates first (in file order; a template may import an earlier one).
    let mut profile_sections: Vec<(Option<String>, Vec<String>)> = Vec::new();
    for (marker, tokens) in sections {
        if marker.is_some() {
            profile_sections.push((marker, tokens));
            continue;
        }
        if let Some(t) = tokens.iter().find_map(|t| t.strip_prefix("--template=")) {
            let name = t.to_owned();
            let mut body = Vec::new();
            for tok in tokens.iter().filter(|t| !t.starts_with("--template=")) {
                if let Some(imp) = tok.strip_prefix("--import=") {
                    body.extend(templates.get(imp).cloned().ok_or_else(|| format!("нет шаблона {imp}"))?);
                } else {
                    body.push(tok.clone());
                }
            }
            templates.insert(name, body);
            continue;
        }
        profile_sections.push((None, tokens));
    }

    let mut used_slugs: HashSet<String> = HashSet::new();
    let mut blobs: Vec<String> = Vec::new();
    for (marker, tokens) in profile_sections {
        if marker.as_deref() == Some("{YWS}") {
            parsed.youtube_ws_at = Some(parsed.profiles.len());
            continue;
        }
        let mut name = None;
        let mut expanded: Vec<String> = Vec::new();
        for tok in tokens {
            if let Some(n) = tok.strip_prefix("--name=") {
                name = Some(n.to_owned());
            } else if let Some(imp) = tok.strip_prefix("--import=") {
                expanded.extend(templates.get(imp).cloned().ok_or_else(|| format!("нет шаблона {imp}"))?);
            } else {
                expanded.push(tok);
            }
        }
        if expanded.is_empty() {
            continue;
        }
        let name = name.unwrap_or_else(|| format!("profile {}", parsed.profiles.len() + 1));
        let mut slug = slugify(&name);
        while !used_slugs.insert(slug.clone()) {
            slug.push('_');
        }
        let mut args = Vec::new();
        let mut game = name.to_ascii_lowercase().contains("gamefilter");
        for tok in expanded {
            let (opt, value) = tok.split_once('=').ok_or_else(|| format!("непонятный аргумент {tok}"))?;
            let kind = profile_option(opt).ok_or_else(|| format!("неподдерживаемый параметр {opt}"))?;
            match kind {
                Kind::Ports => {
                    let plain: Vec<&str> = value.split(',').filter(|p| *p != "{GT}" && *p != "{GU}").collect();
                    if value.contains("{GT}") || value.contains("{GU}") {
                        game = true;
                    }
                    if !plain.is_empty() && !valid_ports(&plain.join(",")) {
                        return Err(format!("неверные порты в {opt}"));
                    }
                    args.push(Arg::Ports { prefix: format!("{opt}="), spec: value.to_owned() });
                }
                Kind::List => {
                    let file = value.strip_prefix("{L}").ok_or_else(|| format!("список не из папки lists: {value}"))?;
                    if !valid_list_file(file) {
                        return Err(format!("неверное имя списка {file}"));
                    }
                    args.push(Arg::List { prefix: format!("{opt}="), file: file.to_owned() });
                }
                Kind::Text => {
                    if !check_text(value) {
                        return Err(format!("неверное значение {opt}"));
                    }
                    args.push(Arg::Plain(tok.clone()));
                }
                Kind::Words => {
                    if !check_words(value) {
                        return Err(format!("неверное значение {opt}"));
                    }
                    args.push(Arg::Plain(tok.clone()));
                }
                Kind::Range => {
                    if !check_range(value) {
                        return Err(format!("неверное значение {opt}"));
                    }
                    args.push(Arg::Plain(tok.clone()));
                }
                Kind::Desync => {
                    if !check_desync(value) {
                        return Err(format!("неверная цепочка {value}"));
                    }
                    for b in referenced_blobs(value) {
                        if !blobs.contains(&b) {
                            blobs.push(b);
                        }
                    }
                    args.push(Arg::Plain(tok.clone()));
                }
            }
        }
        parsed.profiles.push(Profile { name, slug, args, game });
    }

    for b in blobs {
        if defined_blobs.contains(&b) || builtin_blob(&b) {
            continue;
        }
        if !blob_table.contains_key(&b) {
            return Err(format!("блоб {b} не описан в blobs.lua"));
        }
        parsed.blobs.push(b);
    }
    if parsed.profiles.is_empty() {
        return Err("в файле нет ни одного профиля".into());
    }
    if parsed.wf_tcp.is_empty() && parsed.wf_udp.is_empty() {
        return Err("в файле нет --wf-tcp-out/--wf-udp-out".into());
    }
    Ok(parsed)
}

// ----------------------------------------------------------------------
// Catalog
// ----------------------------------------------------------------------

/// Where the GitHub copies live.
pub fn download_dir() -> PathBuf {
    crate::platform::settings::config_dir().join("flowseal")
}

#[derive(Debug, Clone)]
pub struct Fs2Strategy {
    pub id: String,
    pub name: String,
    pub filename: String,
    pub size_bytes: u64,
    /// From `configs/flowseal` (GitHub), not the bundled copy.
    pub downloaded: bool,
    pub parsed: Result<ParsedBat, String>,
}

impl Fs2Strategy {
    pub fn description(&self) -> String {
        let origin = if self.downloaded { "с GitHub" } else { "встроенная копия" };
        match &self.parsed {
            Err(e) => format!("Не запустится: {e}. Flowseal, {origin}."),
            Ok(p) => format!("{}. Flowseal для zapret2, {origin}.", summarize(p)),
        }
    }
}

/// "general (ALT11).bat" -> ("fs2-alt11", "Flowseal ALT11").
fn id_and_name(filename: &str) -> (String, String) {
    let stem = filename.strip_suffix(".bat").unwrap_or(filename);
    let inner = stem
        .strip_prefix("general (")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(stem);
    let slug = slugify(inner).replace('_', "-");
    let name = if inner == "general" { "Flowseal general".to_owned() } else { format!("Flowseal {inner}") };
    (format!("{ID_PREFIX}{slug}"), name)
}

/// Natural order as in the collection's test script (ALT2 before ALT10).
fn natural_key(name: &str) -> String {
    let mut out = String::new();
    let mut digits = String::new();
    for c in name.to_ascii_lowercase().chars() {
        if c.is_ascii_digit() {
            digits.push(c);
        } else {
            if !digits.is_empty() {
                out.push_str(&format!("{:0>8}", digits));
                digits.clear();
            }
            out.push(c);
        }
    }
    if !digits.is_empty() {
        out.push_str(&format!("{:0>8}", digits));
    }
    // "general.bat" first.
    out.replace("general.bat", "general !.bat")
}

fn downloaded_blob_table() -> Option<HashMap<String, String>> {
    std::fs::read_to_string(download_dir().join("blobs.lua")).ok().map(|t| parse_blob_table(&t))
}

/// Blob table for an entry: the downloaded one for downloaded files,
/// merged over the bundled one.
fn blob_table(downloaded: bool) -> HashMap<String, String> {
    let mut map = parse_blob_table(BUNDLED_BLOBS_LUA);
    if downloaded {
        if let Some(extra) = downloaded_blob_table() {
            map.extend(extra);
        }
    }
    map
}

/// All strategies: bundled ones, replaced or extended by downloads.
pub fn catalog() -> Vec<Fs2Strategy> {
    let mut by_name: BTreeMap<String, Fs2Strategy> = BTreeMap::new();
    let bundled_table = blob_table(false);
    for (filename, text) in BUNDLED {
        let (id, name) = id_and_name(filename);
        by_name.insert(
            natural_key(filename),
            Fs2Strategy {
                id,
                name,
                filename: (*filename).to_owned(),
                size_bytes: text.len() as u64,
                downloaded: false,
                parsed: parse_bat(text, &bundled_table),
            },
        );
    }
    let dir = download_dir();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let table = blob_table(true);
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(filename) = path.file_name().and_then(|f| f.to_str()).map(str::to_owned) else { continue };
            if !filename.to_ascii_lowercase().starts_with("general") || !filename.to_ascii_lowercase().ends_with(".bat") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            if text.len() > 256 * 1024 {
                continue;
            }
            let (id, name) = id_and_name(&filename);
            by_name.insert(
                natural_key(&filename),
                Fs2Strategy {
                    id,
                    name,
                    size_bytes: text.len() as u64,
                    filename,
                    downloaded: true,
                    parsed: parse_bat(&text, &table),
                },
            );
        }
    }
    by_name.into_values().collect()
}

/// The chain a strategy applies to the TLS of listed sites, under the
/// strategy's name: what a site group can take over.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedChain {
    /// Strategy names that use this chain, e.g. "Flowseal ALT14".
    pub names: Vec<String>,
    /// `--lua-desync` instances, in order.
    pub chain: Vec<String>,
}

#[allow(dead_code)]
impl NamedChain {
    /// "Flowseal ALT14", or the first two names and how many more.
    pub fn label(&self) -> String {
        match self.names.as_slice() {
            [] => String::new(),
            [one] => one.clone(),
            [a, b] => format!("{a}, {}", b.trim_start_matches("Flowseal ")),
            [a, b, rest @ ..] => format!("{a}, {} +{}", b.trim_start_matches("Flowseal "), rest.len()),
        }
    }
}

/// The TLS chain of the list-general profile ("Domain TLS").
#[allow(dead_code)]
fn tls_chain_of(parsed: &ParsedBat) -> Option<Vec<String>> {
    let profile = parsed.profiles.iter().find(|p| {
        !p.game
            && p.args.iter().any(|a| matches!(a, Arg::Ports { prefix, spec } if prefix == "--filter-tcp=" && spec.split(',').any(|port| port == "443")))
            && p.args.iter().any(|a| matches!(a, Arg::List { prefix, file } if prefix == "--hostlist=" && file == "list-general.txt"))
    })?;
    // Only what runs on a TLS ClientHello: a later `--payload=` section
    // for other packets is not part of this chain.
    let mut tls = true;
    let mut chain = Vec::new();
    for arg in &profile.args {
        let Arg::Plain(text) = arg else { continue };
        if let Some(payload) = text.strip_prefix("--payload=") {
            tls = payload.split(',').any(|p| p == "tls_client_hello" || p == "all");
        } else if let Some(instance) = text.strip_prefix("--lua-desync=") {
            if tls {
                chain.push(instance.to_owned());
            }
        }
    }
    (!chain.is_empty()).then_some(chain)
}

/// TLS chains of all strategies, one entry per distinct chain.
#[allow(dead_code)]
pub fn tls_chains() -> Vec<NamedChain> {
    let mut out: Vec<NamedChain> = Vec::new();
    for strategy in catalog() {
        let Ok(parsed) = &strategy.parsed else { continue };
        let Some(chain) = tls_chain_of(parsed) else { continue };
        match out.iter_mut().find(|n| n.chain == chain) {
            Some(known) => known.names.push(strategy.name.clone()),
            None => out.push(NamedChain { names: vec![strategy.name.clone()], chain }),
        }
    }
    out
}

/// `--blob=` definitions for the payloads the chains name, except the
/// engine's built-in ones and those in `defined`. A name no strategy
/// describes, or whose file is missing, is left out: the engine then
/// refuses the config, which is reported at the start.
#[allow(dead_code)]
pub fn blob_args(chains: &[&Vec<String>], bin_dir: &Path, defined: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for instance in chains.iter().flat_map(|c| c.iter()) {
        for name in referenced_blobs(instance) {
            if !builtin_blob(&name) && !defined.contains(&name.as_str()) && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    if names.is_empty() {
        return Vec::new();
    }
    let strategies = catalog();
    let table = blob_table(true);
    let mut args = Vec::new();
    for name in names {
        let inline = strategies
            .iter()
            .filter_map(|s| s.parsed.as_ref().ok())
            .flat_map(|p| p.inline_blobs.iter())
            .find(|b| b.strip_prefix("--blob=").and_then(|rest| rest.split_once(':')).is_some_and(|(n, _)| n == name));
        let lua = strategies
            .iter()
            .filter_map(|s| s.parsed.as_ref().ok())
            .flat_map(|p| p.lua_inline.iter())
            .find(|code| inline_lua_blob(code).as_deref() == Some(name.as_str()));
        if let Some(definition) = inline {
            args.push(definition.clone());
        } else if let Some(code) = lua {
            args.push(format!("--lua-init={code}"));
        } else if let Some(path) = table.get(&name).and_then(|file| support_file(bin_dir, file)) {
            args.push(format!("--blob={name}:@{path}"));
        }
    }
    args
}

pub fn find(id: &str) -> Option<Fs2Strategy> {
    if !is_flowseal2(id) {
        return None;
    }
    catalog().into_iter().find(|s| s.id == id)
}

pub fn is_flowseal2(id: &str) -> bool {
    id.starts_with(ID_PREFIX)
}

/// One line about the techniques: YouTube and sites sections.
fn summarize(p: &ParsedBat) -> String {
    let funcs = |pred: &dyn Fn(&str) -> bool| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for prof in p.profiles.iter().filter(|pr| pred(&pr.slug)) {
            for a in &prof.args {
                if let Arg::Plain(t) = a {
                    if let Some(v) = t.strip_prefix("--lua-desync=") {
                        let f = v.split(':').next().unwrap_or(v).to_owned();
                        if !out.contains(&f) {
                            out.push(f);
                        }
                    }
                }
            }
        }
        out
    };
    let yt = funcs(&|s| s == "youtube");
    let sites = funcs(&|s| s == "domain_tls");
    let quic = funcs(&|s| s.contains("quic"));
    let mut parts = Vec::new();
    if !yt.is_empty() {
        parts.push(format!("YouTube: {}", yt.join(" + ")));
    }
    if !sites.is_empty() {
        parts.push(format!("сайты: {}", sites.join(" + ")));
    }
    if !quic.is_empty() {
        parts.push(format!("QUIC: {}", quic.join(" + ")));
    }
    if parts.is_empty() {
        format!("{} профилей", p.profiles.len())
    } else {
        parts.join("; ")
    }
}

// ----------------------------------------------------------------------
// Building engine arguments
// ----------------------------------------------------------------------

pub struct BuildInputs<'a> {
    /// Engine folder (the engine's working directory).
    pub bin_dir: &'a Path,
    /// Resolved path of a list file for the engine command line.
    pub list_path: &'a dyn Fn(&str) -> String,
    /// Game ports (tcp, udp) when the game mode is on.
    pub game: Option<(String, String)>,
    pub youtube_ws: YoutubeWs,
    /// `--hostlist-auto` path when the setting is on.
    pub auto_hostlist: Option<String>,
}

/// Finds a support file (Lua script or blob) for the engine: in the
/// engine folder (relative name), the stock bin next to a hidden-driver
/// copy, or the downloaded collection (absolute path).
fn support_file(bin_dir: &Path, file: &str) -> Option<String> {
    if bin_dir.join(file).is_file() {
        return Some(file.to_owned());
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(parent) = bin_dir.parent() {
        candidates.push(parent.join(file));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("bin").join(file));
        }
    }
    candidates.push(download_dir().join("bin").join(file));
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().replace('\\', "/"))
}

fn expand_ports(spec: &str, game: &Option<(String, String)>) -> String {
    let mut out: Vec<String> = Vec::new();
    for part in spec.split(',').filter(|p| !p.is_empty()) {
        match part {
            "{GT}" => {
                if let Some((tcp, _)) = game {
                    out.push(tcp.clone());
                }
            }
            "{GU}" => {
                if let Some((_, udp)) = game {
                    out.push(udp.clone());
                }
            }
            p => out.push(p.to_owned()),
        }
    }
    out.join(",")
}

pub fn build_args(s: &Fs2Strategy, inputs: &BuildInputs) -> Result<Vec<String>, String> {
    let parsed = s.parsed.as_ref().map_err(|e| format!("{}: {e}", s.name))?;
    let ws = if parsed.youtube_ws_at.is_some() { inputs.youtube_ws } else { YoutubeWs::Disabled };
    let table = blob_table(s.downloaded);

    let mut args: Vec<String> = Vec::new();
    let tcp = expand_ports(&parsed.wf_tcp, &inputs.game);
    let udp = expand_ports(&parsed.wf_udp, &inputs.game);
    if !tcp.is_empty() {
        args.push(format!("--wf-tcp-out={tcp}"));
    }
    if !udp.is_empty() {
        args.push(format!("--wf-udp-out={udp}"));
    }
    if parsed.wf_tcp_empty || ws != YoutubeWs::Disabled {
        args.push("--wf-tcp-empty=1".into());
    }
    let mut globals = parsed.globals.clone();
    if ws != YoutubeWs::Disabled && !globals.iter().any(|g| g.starts_with("--ipcache-hostname")) {
        globals.push("--ipcache-hostname=1".into());
    }

    let mut lua: Vec<String> = vec!["zapret-lib.lua".into(), "zapret-antidpi.lua".into()];
    for extra in &parsed.lua_extras {
        if !lua.contains(extra) {
            lua.push(extra.clone());
        }
    }
    if ws != YoutubeWs::Disabled {
        for extra in ["wssize-compensate.lua", "wssize-retry.lua"] {
            if !lua.iter().any(|l| l == extra) {
                lua.push(extra.into());
            }
        }
    }
    for file in &lua {
        let path = support_file(inputs.bin_dir, file).ok_or_else(|| format!("нет файла {file} рядом с движком"))?;
        args.push(format!("--lua-init=@{path}"));
    }
    for code in &parsed.lua_inline {
        args.push(format!("--lua-init={code}"));
    }
    args.extend(parsed.inline_blobs.iter().cloned());
    if ws == YoutubeWs::Fake && !parsed.inline_blobs.iter().any(|b| b.starts_with("--blob=gz:")) {
        args.push("--blob=gz:0x00000000".into());
    }
    for name in &parsed.blobs {
        let file = table.get(name).ok_or_else(|| format!("блоб {name} не описан"))?;
        let path = support_file(inputs.bin_dir, file).ok_or_else(|| format!("нет файла {file}: обновите стратегии Flowseal"))?;
        args.push(format!("--blob={name}:@{path}"));
    }
    args.extend(globals);

    let mut auto_done = false;
    for (index, profile) in parsed.profiles.iter().enumerate() {
        if parsed.youtube_ws_at == Some(index) && ws != YoutubeWs::Disabled {
            push_youtube_ws(&mut args, ws);
        }
        if profile.game && inputs.game.is_none() {
            continue;
        }
        args.push(format!("--new={}", profile.slug));
        for arg in &profile.args {
            match arg {
                Arg::Plain(t) => args.push(t.clone()),
                Arg::List { prefix, file } => {
                    args.push(format!("{prefix}{}", (inputs.list_path)(file)));
                    // Auto-hostlist goes into the TCP section gated on
                    // list-general, like in the other builders.
                    if !auto_done && prefix == "--hostlist=" && file == "list-general.txt" {
                        let tcp_section = profile.args.iter().any(|a| matches!(a, Arg::Ports { prefix, .. } if prefix == "--filter-tcp="));
                        if let (true, Some(auto)) = (tcp_section, &inputs.auto_hostlist) {
                            args.push(format!("--hostlist-auto={auto}"));
                            auto_done = true;
                        }
                    }
                }
                Arg::Ports { prefix, spec } => {
                    let ports = expand_ports(spec, &inputs.game);
                    if ports.is_empty() {
                        return Err(format!("{}: пустой список портов в профиле {}", s.name, profile.name));
                    }
                    args.push(format!("{prefix}{ports}"));
                }
            }
        }
    }
    if parsed.youtube_ws_at == Some(parsed.profiles.len()) && ws != YoutubeWs::Disabled {
        push_youtube_ws(&mut args, ws);
    }
    open_first_profile(&mut args);
    Ok(args)
}

/// Every profile above starts with `--new=<name>`, but the engine already
/// has profile 1 open from the start: a leading `--new` would leave it
/// empty, and an empty profile matches all traffic, so every real profile
/// after it is unreachable ("Profile 1 has empty filter" in the engine
/// output). The first profile therefore only takes its name.
fn open_first_profile(args: &mut Vec<String>) {
    if let Some(first) = args.iter().position(|a| a == "--new" || a.starts_with("--new=")) {
        match args[first].strip_prefix("--new=") {
            Some(name) => args[first] = format!("--name={name}"),
            None => {
                args.remove(first);
            }
        }
    }
}

fn push_youtube_ws(args: &mut Vec<String>, ws: YoutubeWs) {
    args.push("--new=googlevideo_ws".into());
    for a in [
        "--filter-tcp=443",
        "--hostlist-domains=googlevideo.com",
        "--payload=all",
        "--in-range=-s1",
        "--lua-desync=wssize_first_retry",
        "--lua-desync=wssize_compensate",
        "--in-range=x",
        "--lua-desync=wssize:wsize=1:scale=1",
        "--payload=tls_client_hello",
    ] {
        args.push(a.into());
    }
    args.extend(ws.actions().iter().map(|s| (*s).to_owned()));
}

// ----------------------------------------------------------------------
// Source info and the GitHub update
// ----------------------------------------------------------------------

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct DownloadMeta {
    /// Release tag or "main".
    pub version: String,
    pub source: String,
    pub fetched_at: u64,
    pub files: usize,
}

#[derive(Debug, Clone, Default)]
pub struct SourceInfo {
    pub bundled_version: String,
    pub downloaded: Option<DownloadMeta>,
    pub total: usize,
    pub broken: usize,
}

pub fn source_info() -> SourceInfo {
    let all = catalog();
    let downloaded = std::fs::read_to_string(download_dir().join("meta.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok());
    SourceInfo {
        bundled_version: BUNDLED_VERSION.trim().to_owned(),
        downloaded,
        total: all.len(),
        broken: all.iter().filter(|s| s.parsed.is_err()).count(),
    }
}

#[derive(Debug, Clone, Default)]
pub struct UpdateReport {
    pub version: String,
    pub strategies: usize,
    pub blobs: usize,
    /// (file, reason) for files that did not parse.
    pub rejected: Vec<(String, String)>,
}

const MAX_ARCHIVE: usize = 64 * 1024 * 1024;
const MAX_BIN: u64 = 256 * 1024;

fn http() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("zapret2-gui-flowseal-sync")
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())
}

/// Latest release zip url and tag; None when there is no release.
async fn latest_release(client: &reqwest::Client) -> Option<(String, String)> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let resp = client.get(url).header("Accept", "application/vnd.github+json").send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body = resp.bytes().await.ok()?;
    let json: serde_json::Value = serde_json::from_slice(&body).ok()?;
    let tag = json.get("tag_name")?.as_str()?.to_owned();
    let asset = json
        .get("assets")?
        .as_array()?
        .iter()
        .find(|a| a.get("name").and_then(|n| n.as_str()).is_some_and(|n| n.ends_with(".zip")))?;
    let url = asset.get("browser_download_url")?.as_str()?.to_owned();
    Some((url, tag))
}

/// Downloads the collection (latest release, or the main branch when
/// `main` is true or there is no release) into `configs/flowseal`.
/// Only `general*.bat`, `lua/blobs.lua` and `bin/*.bin` are taken; every
/// .bat is parsed and kept only if it passes the same checks as the
/// bundled ones. The old download is replaced only after the new one is
/// complete.
pub async fn update_from_github(main: bool) -> Result<UpdateReport, String> {
    let client = http()?;
    let (url, version, source) = match (main, latest_release(&client).await) {
        (false, Some((url, tag))) => (url, tag, "release".to_owned()),
        _ => (
            format!("https://codeload.github.com/{REPO}/zip/refs/heads/main"),
            "main".to_owned(),
            "main".to_owned(),
        ),
    };
    let resp = client.get(&url).send().await.map_err(|e| format!("GitHub недоступен: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("GitHub ответил {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| format!("загрузка прервалась: {e}"))?;
    if bytes.len() > MAX_ARCHIVE {
        return Err("архив слишком большой".into());
    }
    let report = tokio::task::spawn_blocking(move || install_archive(&bytes, &version, &source))
        .await
        .map_err(|e| e.to_string())??;
    Ok(report)
}

fn install_archive(bytes: &[u8], version: &str, source: &str) -> Result<UpdateReport, String> {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("архив повреждён: {e}"))?;
    let mut bats: Vec<(String, String)> = Vec::new();
    let mut bins: Vec<(String, Vec<u8>)> = Vec::new();
    let mut blobs_lua: Option<String> = None;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).map_err(|e| e.to_string())?;
        if !file.is_file() {
            continue;
        }
        let name = file.name().replace('\\', "/");
        // Strip the top folder ("zapret-discord-youtube-2.0.0/").
        let rel = match name.split_once('/') {
            Some((_, rest)) => rest.to_owned(),
            None => name.clone(),
        };
        let lower = rel.to_ascii_lowercase();
        if !rel.contains('/') && lower.starts_with("general") && lower.ends_with(".bat") {
            if file.size() > 256 * 1024 || rel.contains("..") {
                continue;
            }
            let mut text = String::new();
            if file.read_to_string(&mut text).is_ok() {
                bats.push((rel, text));
            }
        } else if lower == "lua/blobs.lua" {
            let mut text = String::new();
            if file.size() < 256 * 1024 && file.read_to_string(&mut text).is_ok() {
                blobs_lua = Some(text);
            }
        } else if let Some(bin) = rel.strip_prefix("bin/") {
            if valid_bin_file(bin) && file.size() <= MAX_BIN {
                let mut data = Vec::new();
                if file.read_to_end(&mut data).is_ok() {
                    bins.push((bin.to_owned(), data));
                }
            }
        }
    }
    if bats.is_empty() {
        return Err("в архиве нет файлов general*.bat".into());
    }
    let blobs_lua = blobs_lua.ok_or("в архиве нет lua/blobs.lua")?;
    let mut table = parse_blob_table(BUNDLED_BLOBS_LUA);
    table.extend(parse_blob_table(&blobs_lua));
    let needed: HashSet<&String> = table.values().collect();

    let mut report = UpdateReport { version: version.to_owned(), ..Default::default() };
    let mut accepted = Vec::new();
    for (name, text) in bats {
        match parse_bat(&text, &table) {
            Ok(_) => accepted.push((name, text)),
            Err(e) => report.rejected.push((name, e)),
        }
    }
    if accepted.is_empty() {
        return Err("ни один файл не прошёл проверку".into());
    }

    let dir = download_dir();
    let staging = dir.with_file_name("flowseal.new");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(staging.join("bin")).map_err(|e| format!("не удалось создать папку: {e}"))?;
    for (name, text) in &accepted {
        std::fs::write(staging.join(name), text).map_err(|e| e.to_string())?;
    }
    std::fs::write(staging.join("blobs.lua"), &blobs_lua).map_err(|e| e.to_string())?;
    for (name, data) in &bins {
        if needed.contains(name) {
            std::fs::write(staging.join("bin").join(name), data).map_err(|e| e.to_string())?;
            report.blobs += 1;
        }
    }
    report.strategies = accepted.len();
    let meta = DownloadMeta {
        version: version.to_owned(),
        source: source.to_owned(),
        fetched_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        files: accepted.len(),
    };
    std::fs::write(staging.join("meta.json"), serde_json::to_vec_pretty(&meta).unwrap_or_default())
        .map_err(|e| e.to_string())?;
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("не удалось убрать старую копию: {e}"))?;
    }
    std::fs::rename(&staging, &dir).map_err(|e| format!("не удалось сохранить: {e}"))?;
    Ok(report)
}

/// Removes the downloaded copy: back to the bundled strategies.
pub fn reset_download() -> Result<(), String> {
    let dir = download_dir();
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundled_table() -> HashMap<String, String> {
        parse_blob_table(BUNDLED_BLOBS_LUA)
    }

    #[test]
    fn blob_table_parses() {
        let t = bundled_table();
        assert_eq!(t.get("tls_google").map(String::as_str), Some("tls_clienthello_www_google_com.bin"));
        assert_eq!(t.get("quic_google3").map(String::as_str), Some("quic_initial_www_google_com_3.bin"));
        assert!(t.len() >= 25);
    }

    #[test]
    fn every_bundled_strategy_parses() {
        let table = bundled_table();
        for (name, text) in BUNDLED {
            let parsed = parse_bat(text, &table).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(parsed.profiles.len() >= 4, "{name}");
            assert!(parsed.youtube_ws_at.is_some(), "{name}");
            assert!(parsed.profiles.iter().any(|p| p.slug == "domain_tls"), "{name}");
        }
    }

    #[test]
    fn ids_and_names() {
        assert_eq!(id_and_name("general.bat"), ("fs2-general".into(), "Flowseal general".into()));
        assert_eq!(id_and_name("general (ALT11).bat").0, "fs2-alt11");
        assert_eq!(id_and_name("general (FAKE TLS AUTO ALT2).bat").0, "fs2-fake-tls-auto-alt2");
        let mut ids: Vec<String> = BUNDLED.iter().map(|(f, _)| id_and_name(f).0).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), BUNDLED.len());
    }

    #[test]
    fn natural_order() {
        let mut names = vec!["general (ALT10).bat", "general (ALT2).bat", "general.bat", "general (ALT).bat"];
        names.sort_by_key(|n| natural_key(n));
        assert_eq!(names, vec!["general.bat", "general (ALT).bat", "general (ALT2).bat", "general (ALT10).bat"]);
    }

    fn build(file: &str, game: bool, ws: YoutubeWs) -> Vec<String> {
        let (_, text) = BUNDLED.iter().find(|(f, _)| *f == file).unwrap();
        let s = Fs2Strategy {
            id: "x".into(),
            name: "x".into(),
            filename: file.into(),
            size_bytes: 0,
            downloaded: false,
            parsed: parse_bat(text, &bundled_table()),
        };
        let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bin");
        let l = |f: &str| format!("lists/{f}");
        build_args(
            &s,
            &BuildInputs {
                bin_dir: &bin,
                list_path: &l,
                game: game.then(|| ("1024-65535".to_owned(), "1024-65535".to_owned())),
                youtube_ws: ws,
                auto_hostlist: Some({
                    let p = std::env::temp_dir().join("fs2-list-auto.txt");
                    let _ = std::fs::write(&p, "");
                    p.to_string_lossy().replace('\\', "/")
                }),
            },
        )
        .unwrap()
    }

    #[test]
    fn general_builds_like_the_bat() {
        let args = build("general.bat", false, YoutubeWs::Disabled);
        assert_eq!(args[0], "--wf-tcp-out=80,443,2053,2083,2087,2096,8443");
        assert_eq!(args[1], "--wf-udp-out=443,19294-19344,50000-50100");
        assert!(args.contains(&"--lua-init=@zapret-lib.lua".to_owned()));
        assert!(args.contains(&"--blob=tls_google:@tls_clienthello_www_google_com.bin".to_owned()));
        assert!(args.contains(&"--blob=quic_google:@quic_initial_www_google_com.bin".to_owned()));
        assert!(!args.iter().any(|a| a.contains("gamefilter")));
        assert!(!args.iter().any(|a| a.contains('{')));
        assert!(!args.iter().any(|a| a.starts_with("--import") || a.starts_with("--template")));
        // The first profile is named, not opened with --new: a leading --new
        // would leave the engine's profile 1 empty and swallow all traffic.
        let first = args.iter().position(|a| a.starts_with("--name=") || a.starts_with("--new")).unwrap();
        assert_eq!(args[first], "--name=domain_quic");
        assert_eq!(args.iter().filter(|a| a.starts_with("--name=")).count(), 1);
        // The template h was expanded into Domain TLS, with the nested i.
        let dt = args.iter().position(|a| a == "--new=domain_tls").unwrap();
        let next = args[dt + 1..].iter().position(|a| a.starts_with("--new=")).unwrap() + dt + 1;
        let section = &args[dt..next];
        assert!(section.contains(&"--hostlist-exclude=lists/list-exclude.txt".to_owned()));
        assert!(section.contains(&"--ipset-exclude=lists/ipset-exclude-user.txt".to_owned()));
        assert!(section.iter().any(|a| a.starts_with("--hostlist-auto=") && a.ends_with("fs2-list-auto.txt")));
        assert_eq!(args.iter().filter(|a| a.starts_with("--hostlist-auto")).count(), 1);
    }

    #[test]
    fn game_and_youtube_ws() {
        let args = build("general.bat", true, YoutubeWs::Fake);
        assert!(args[0].ends_with(",1024-65535"));
        assert!(args.contains(&"--new=gamefilter_tcp".to_owned()));
        assert!(args.contains(&"--filter-udp=1024-65535".to_owned()));
        assert!(args.contains(&"--wf-tcp-empty=1".to_owned()));
        assert!(args.contains(&"--blob=gz:0x00000000".to_owned()));
        assert!(args.contains(&"--lua-init=@wssize-retry.lua".to_owned()));
        let ws = args.iter().position(|a| a == "--name=googlevideo_ws").unwrap();
        let quic = args.iter().position(|a| a == "--new=domain_quic").unwrap();
        assert!(ws < quic, "YouTube WS goes where the bat puts it");
    }

    #[test]
    fn extras_and_inline() {
        let exp = build("general (EXP).bat", false, YoutubeWs::Disabled);
        assert!(exp.contains(&"--blob=zero4:0x00000000".to_owned()));
        assert!(exp.contains(&"--lua-init=zero256=string.rep(string.char(0),256)".to_owned()));
        assert!(exp.iter().any(|a| a.starts_with("--blob=quic_google2:@")));
        let alt5 = build("general (ALT5).bat", false, YoutubeWs::Disabled);
        assert!(alt5.contains(&"--ipcache-hostname=1".to_owned()));
        let alt13 = build("general (ALT13).bat", false, YoutubeWs::Disabled);
        assert!(alt13.contains(&"--lua-init=@quic-upgrade.lua".to_owned()));
    }

    #[test]
    fn rejects_untrusted_content() {
        let t = bundled_table();
        let wrap = |body: &str| format!("start \"x\" /min \"%BIN%winws2.exe\" --wf-tcp-out=443 ^\n{body}\n");
        assert!(parse_bat(&wrap("--lua-init=@\"%LUA%evil.lua\" --filter-tcp=443 --lua-desync=fake"), &t).is_err());
        assert!(parse_bat(&wrap("--lua-init=\"os.execute('x')\" --filter-tcp=443 --lua-desync=fake"), &t).is_err());
        assert!(parse_bat(&wrap("--filter-tcp=443 --hostlist=C:\\Windows\\x.txt"), &t).is_err());
        assert!(parse_bat(&wrap("--filter-tcp=443 --hostlist=\"%LISTS%..\\x.txt\""), &t).is_err());
        assert!(parse_bat(&wrap("--filter-tcp=443 --wf-raw=foo --lua-desync=fake"), &t).is_err());
        assert!(parse_bat(&wrap("--filter-tcp=443 --lua-desync=fake:blob=nosuchblob"), &t).is_err());
        assert!(parse_bat(&wrap("--filter-tcp=443 --lua-desync=fake:blob=tls_google"), &t).is_ok());
    }

    #[test]
    fn unknown_option_is_rejected() {
        let t = bundled_table();
        let text = "start \"x\" /min \"%BIN%winws2.exe\" --wf-tcp-out=443 ^\n--filter-tcp=443 --dpi-desync=fake\n";
        assert!(parse_bat(text, &t).is_err());
    }

    /// Manual: every bundled strategy in every YouTube WS mode, with and
    /// without the game filter, passes `winws2-split.exe --dry-run`
    /// (arguments are parsed, the driver is not opened).
    #[test]
    #[ignore]
    fn engine_accepts_every_strategy() {
        let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bin");
        let exe = bin.join("winws2-split.exe");
        assert!(exe.is_file());
        let mut failed = Vec::new();
        let mut checked = 0;
        for (file, _) in BUNDLED {
            for ws in YoutubeWs::ALL {
                for game in [false, true] {
                    let mut args = build(file, game, ws);
                    // As the supervisor starts it: the auto list behind the
                    // other profiles.
                    assert!(crate::engine::supervisor::Supervisor::defer_auto_hostlist(&mut args), "{file}: no auto list to move");
                    let run = || {
                        std::process::Command::new(&exe)
                            .arg("--dry-run")
                            .args(&args)
                            .current_dir(&bin)
                            .env("__COMPAT_LAYER", "RunAsInvoker")
                            .output()
                            .expect("engine did not start")
                    };
                    let mut out = run();
                    if !out.status.success() {
                        out = run();
                    }
                    checked += 1;
                    let text = String::from_utf8_lossy(&out.stdout).into_owned()
                        + &String::from_utf8_lossy(&out.stderr);
                    if !out.status.success() {
                        let tail: Vec<&str> = text.lines().rev().take(3).collect();
                        failed.push(format!("{file} {ws:?} game={game}: {}", tail.join(" | ")));
                    } else if let Some(line) = text.lines().find(|l| l.contains("empty filter")) {
                        // Accepted, but a profile swallows the ones after it.
                        failed.push(format!("{file} {ws:?} game={game}: {}", line.trim()));
                    } else {
                        // An extra (empty) profile matches all traffic and
                        // hides the real ones: the engine must count
                        // exactly the profiles we built.
                        let ours = args.iter().filter(|a| a.starts_with("--name=") || a.starts_with("--new")).count();
                        let engine = text
                            .lines()
                            .find_map(|l| l.trim().strip_prefix("we have "))
                            .and_then(|rest| rest.split_whitespace().next())
                            .and_then(|n| n.parse::<usize>().ok());
                        if engine != Some(ours) {
                            failed.push(format!("{file} {ws:?} game={game}: engine counts {engine:?} profiles, we built {ours}"));
                        }
                    }
                }
            }
        }
        println!("checked {checked}, rejected {}", failed.len());
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    #[test]
    fn inline_lua_whitelist() {
        assert_eq!(inline_lua_blob("zero256=string.rep(string.char(0),256)").as_deref(), Some("zero256"));
        assert!(inline_lua_blob("x=string.rep(string.char(0),256);os.exit()").is_none());
        assert!(inline_lua_blob("x=io.open('a')").is_none());
    }
}

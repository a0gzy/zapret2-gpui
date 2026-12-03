//! Records which remote addresses the chosen programs connect to.
//!
//! The user picks programs, the service watches new connections for a
//! while, and the addresses found are offered for a site group
//! (`native/site_groups.rs`). Two read-only WinDivert handles do the
//! watching:
//!
//! * the FLOW layer reports every new connection with the id of the
//!   process that owns it. The handle is opened with `SNIFF | RECV_ONLY`
//!   (the only combination the layer accepts): it sees events, carries no
//!   packets and cannot block or change anything;
//! * the NETWORK layer in sniff mode gets a copy of every DNS response
//!   (UDP, source port 53). The answers build an address -> name table,
//!   which gives the recorded addresses their domains.
//!
//! Limits that come from the approach itself:
//!
//! * a connection opened before the recording started is not reported by
//!   the FLOW layer: start the recording first, then the program;
//! * a name is known only when its DNS response was seen during the
//!   recording. Names taken from the Windows DNS cache, DNS over HTTPS and
//!   hard-coded addresses leave the address without a name;
//! * the DNS observer is system-wide, so an address shared by several
//!   sites gets the name that was resolved last before the connection.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

/// A forgotten recording must not keep the driver loaded forever.
pub const MAX_RECORDING: Duration = Duration::from_secs(30 * 60);
/// Distinct address/port pairs kept in one recording.
pub const MAX_ADDRESSES: usize = 1000;
/// Programs watched by one recording.
pub const MAX_APPS: usize = 32;
/// Addresses the name table remembers.
const MAX_NAMED_ADDRESSES: usize = 20_000;
/// Names kept for one address (shared hosting, CDN).
const NAMES_PER_ADDRESS: usize = 6;
/// Other names of an address reported next to the chosen one.
const ALIASES_SHOWN: usize = 3;

// ----------------------------------------------------------------------
// What the service reports
// ----------------------------------------------------------------------

/// One remote endpoint the watched programs connected to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedAddress {
    pub ip: String,
    pub port: u16,
    /// "tcp", "udp" or the IP protocol number.
    pub proto: String,
    /// Connections opened to this endpoint.
    pub count: u32,
    /// Name the address was resolved from, when a DNS response was seen.
    #[serde(default)]
    pub domain: Option<String>,
    /// Other names seen for the same address.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// File names of the programs that connected.
    #[serde(default)]
    pub apps: Vec<String>,
    /// Name of the large CDN the address belongs to, if recognized.
    #[serde(default)]
    pub cdn: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecorderStatus {
    pub recording: bool,
    /// Executable paths of the current (or the last) recording.
    #[serde(default)]
    pub apps: Vec<String>,
    /// Length of the current (or the last) recording.
    #[serde(default)]
    pub elapsed_secs: u64,
    /// The recording stops by itself after this many seconds.
    #[serde(default)]
    pub limit_secs: u64,
    /// New connections of the watched programs, local ones included.
    #[serde(default)]
    pub flows_seen: u64,
    /// DNS responses with addresses seen so far.
    #[serde(default)]
    pub dns_answers: u64,
    /// Why the recording stopped or could not start.
    #[serde(default)]
    pub error: Option<String>,
    /// Why addresses get no names (the DNS observer did not open).
    #[serde(default)]
    pub dns_error: Option<String>,
    /// More endpoints were seen than one recording keeps.
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub entries: Vec<RecordedAddress>,
}

// ----------------------------------------------------------------------
// DNS responses
// ----------------------------------------------------------------------

/// What one DNS response says: the name that was asked and its addresses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DnsAnswer {
    /// The question name: the host the program asked for.
    pub name: String,
    /// End of the CNAME chain, when the answer has one.
    pub cname: Option<String>,
    pub addrs: Vec<IpAddr>,
}

/// Reads a possibly compressed name at `start`. Returns the name in lower
/// case and the offset right after it in the record stream.
fn read_name(msg: &[u8], start: usize) -> Option<(String, usize)> {
    let mut name = String::new();
    let mut pos = start;
    let mut after = None;
    let mut jumps = 0;
    loop {
        let len = usize::from(*msg.get(pos)?);
        match len & 0xc0 {
            0xc0 => {
                let low = usize::from(*msg.get(pos + 1)?);
                after.get_or_insert(pos + 2);
                pos = ((len & 0x3f) << 8) | low;
                // A pointer loop must not hang the observer.
                jumps += 1;
                if jumps > 16 {
                    return None;
                }
            }
            0 => {
                if len == 0 {
                    after.get_or_insert(pos + 1);
                    break;
                }
                let label = msg.get(pos + 1..pos + 1 + len)?;
                if !name.is_empty() {
                    name.push('.');
                }
                for byte in label {
                    if !(byte.is_ascii_alphanumeric() || *byte == b'-' || *byte == b'_') {
                        return None;
                    }
                    name.push(char::from(byte.to_ascii_lowercase()));
                }
                if name.len() > 253 {
                    return None;
                }
                pos += 1 + len;
            }
            _ => return None,
        }
    }
    Some((name, after?))
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]))
}

/// Parses a DNS message. `None` unless it is a successful response to one
/// question with at least one A or AAAA record. A truncated answer section
/// yields the records that fit.
pub fn parse_dns_response(msg: &[u8]) -> Option<DnsAnswer> {
    let flags = be16(msg, 2)?;
    let is_response = flags & 0x8000 != 0;
    let rcode = flags & 0x000f;
    if !is_response || rcode != 0 || be16(msg, 4)? != 1 {
        return None;
    }
    let answers = be16(msg, 6)?;
    let (name, after_name) = read_name(msg, 12)?;
    if name.is_empty() {
        return None;
    }
    // QTYPE and QCLASS follow the question name.
    let mut pos = after_name + 4;
    let mut addrs = Vec::new();
    let mut cname = None;
    for _ in 0..answers.min(64) {
        let Some((_owner, head)) = read_name(msg, pos) else { break };
        let (Some(kind), Some(class), Some(len)) = (be16(msg, head), be16(msg, head + 2), be16(msg, head + 8))
        else {
            break;
        };
        let data_at = head + 10;
        let Some(data) = msg.get(data_at..data_at + usize::from(len)) else { break };
        // Class IN only.
        if class == 1 {
            match (kind, data.len()) {
                (1, 4) => addrs.push(IpAddr::V4(Ipv4Addr::new(data[0], data[1], data[2], data[3]))),
                (28, 16) => {
                    let mut octets = [0u8; 16];
                    octets.copy_from_slice(data);
                    addrs.push(IpAddr::V6(Ipv6Addr::from(octets)));
                }
                (5, _) => {
                    if let Some((target, _)) = read_name(msg, data_at) {
                        cname = Some(target);
                    }
                }
                _ => {}
            }
        }
        pos = data_at + data.len();
    }
    if addrs.is_empty() {
        return None;
    }
    Some(DnsAnswer { name, cname, addrs })
}

/// Payload of a UDP datagram sent from port 53, cut out of a raw IP
/// packet (IPv4 or IPv6 without extension headers).
pub fn dns_payload(packet: &[u8]) -> Option<&[u8]> {
    let udp = match packet.first()? >> 4 {
        4 => {
            let header = usize::from(packet[0] & 0x0f) * 4;
            if header < 20 || *packet.get(9)? != 17 {
                return None;
            }
            // Only the first fragment carries the UDP header.
            if be16(packet, 6)? & 0x1fff != 0 {
                return None;
            }
            packet.get(header..)?
        }
        6 => {
            if *packet.get(6)? != 17 {
                return None;
            }
            packet.get(40..)?
        }
        _ => return None,
    };
    if be16(udp, 0)? != 53 {
        return None;
    }
    udp.get(8..)
}

/// One name an address was resolved from.
#[derive(Clone, Debug)]
struct NameHit {
    name: String,
    cname: Option<String>,
    /// Position in the order responses arrived: larger is later.
    seen: u64,
}

/// Address -> names, built from the DNS responses seen on the wire.
#[derive(Default)]
pub struct DnsTable {
    by_ip: HashMap<IpAddr, Vec<NameHit>>,
    clock: u64,
}

impl DnsTable {
    pub fn insert(&mut self, answer: &DnsAnswer) {
        self.clock += 1;
        let seen = self.clock;
        for ip in &answer.addrs {
            if !self.by_ip.contains_key(ip) && self.by_ip.len() >= MAX_NAMED_ADDRESSES {
                continue;
            }
            let hits = self.by_ip.entry(*ip).or_default();
            if let Some(hit) = hits.iter_mut().find(|hit| hit.name == answer.name) {
                hit.seen = seen;
                hit.cname = answer.cname.clone();
                continue;
            }
            if hits.len() >= NAMES_PER_ADDRESS {
                if let Some(oldest) = (0..hits.len()).min_by_key(|&index| hits[index].seen) {
                    hits.remove(oldest);
                }
            }
            hits.push(NameHit {
                name: answer.name.clone(),
                cname: answer.cname.clone(),
                seen,
            });
        }
    }

    /// The name resolved to this address most recently.
    pub fn latest(&self, ip: &IpAddr) -> Option<&str> {
        self.by_ip
            .get(ip)?
            .iter()
            .max_by_key(|hit| hit.seen)
            .map(|hit| hit.name.as_str())
    }

    /// Every name seen for the address, the latest first.
    pub fn names(&self, ip: &IpAddr) -> Vec<&str> {
        let mut hits: Vec<&NameHit> = self.by_ip.get(ip).map(|hits| hits.iter().collect()).unwrap_or_default();
        hits.sort_by(|a, b| b.seen.cmp(&a.seen));
        hits.into_iter().map(|hit| hit.name.as_str()).collect()
    }

    /// CNAME target the name pointed to when it resolved to the address.
    fn cname(&self, ip: &IpAddr, name: &str) -> Option<&str> {
        self.by_ip
            .get(ip)?
            .iter()
            .find(|hit| hit.name == name)
            .and_then(|hit| hit.cname.as_deref())
    }
}

// ----------------------------------------------------------------------
// Large CDNs
// ----------------------------------------------------------------------

/// Host name endings of the big shared edges. A name that ends with one
/// of these (usually the CNAME target) is served from addresses shared
/// with thousands of other sites.
const CDN_SUFFIXES: &[(&str, &str)] = &[
    ("cloudfront.net", "CloudFront"),
    ("akamaiedge.net", "Akamai"),
    ("akamai.net", "Akamai"),
    ("akamaized.net", "Akamai"),
    ("akamaihd.net", "Akamai"),
    ("edgekey.net", "Akamai"),
    ("edgesuite.net", "Akamai"),
    ("fastly.net", "Fastly"),
    ("fastlylb.net", "Fastly"),
    ("cloudflare.net", "Cloudflare"),
    ("cloudflare.com", "Cloudflare"),
    ("azureedge.net", "Azure CDN"),
    ("azurefd.net", "Azure CDN"),
    ("msecnd.net", "Azure CDN"),
    ("t-msedge.net", "Azure CDN"),
    ("1e100.net", "Google"),
    ("googleusercontent.com", "Google"),
    ("b-cdn.net", "Bunny CDN"),
    ("cdn77.org", "CDN77"),
    ("llnwd.net", "Edgio"),
    ("edgecastcdn.net", "Edgio"),
    ("gcdn.co", "G-Core"),
    ("kxcdn.com", "KeyCDN"),
];

/// IPv4 ranges of the big shared edges: (network, prefix length, name).
/// Hand-picked from the published lists of the providers; it is a hint
/// for the user, not a complete registry.
const CDN_V4: &[([u8; 4], u8, &str)] = &[
    // Cloudflare (cloudflare.com/ips).
    ([173, 245, 48, 0], 20, "Cloudflare"),
    ([103, 21, 244, 0], 22, "Cloudflare"),
    ([103, 22, 200, 0], 22, "Cloudflare"),
    ([103, 31, 4, 0], 22, "Cloudflare"),
    ([141, 101, 64, 0], 18, "Cloudflare"),
    ([108, 162, 192, 0], 18, "Cloudflare"),
    ([190, 93, 240, 0], 20, "Cloudflare"),
    ([188, 114, 96, 0], 20, "Cloudflare"),
    ([197, 234, 240, 0], 22, "Cloudflare"),
    ([198, 41, 128, 0], 17, "Cloudflare"),
    ([162, 158, 0, 0], 15, "Cloudflare"),
    ([104, 16, 0, 0], 13, "Cloudflare"),
    ([104, 24, 0, 0], 14, "Cloudflare"),
    ([172, 64, 0, 0], 13, "Cloudflare"),
    ([131, 0, 72, 0], 22, "Cloudflare"),
    // Fastly (api.fastly.com/public-ip-list).
    ([23, 235, 32, 0], 20, "Fastly"),
    ([104, 156, 80, 0], 20, "Fastly"),
    ([140, 248, 64, 0], 18, "Fastly"),
    ([140, 248, 128, 0], 17, "Fastly"),
    ([146, 75, 0, 0], 17, "Fastly"),
    ([151, 101, 0, 0], 16, "Fastly"),
    ([157, 52, 64, 0], 18, "Fastly"),
    ([167, 82, 0, 0], 17, "Fastly"),
    ([185, 31, 16, 0], 22, "Fastly"),
    ([199, 27, 72, 0], 21, "Fastly"),
    ([199, 232, 0, 0], 16, "Fastly"),
    // Akamai (address blocks registered to Akamai).
    ([23, 0, 0, 0], 12, "Akamai"),
    ([23, 32, 0, 0], 11, "Akamai"),
    ([23, 64, 0, 0], 14, "Akamai"),
    ([23, 72, 0, 0], 13, "Akamai"),
    ([23, 192, 0, 0], 11, "Akamai"),
    ([104, 64, 0, 0], 10, "Akamai"),
    ([184, 24, 0, 0], 13, "Akamai"),
    ([184, 50, 0, 0], 15, "Akamai"),
    ([184, 84, 0, 0], 14, "Akamai"),
    ([2, 16, 0, 0], 13, "Akamai"),
    ([95, 100, 0, 0], 15, "Akamai"),
    // Amazon CloudFront (the larger blocks of ip-ranges.json).
    ([13, 32, 0, 0], 15, "CloudFront"),
    ([13, 224, 0, 0], 14, "CloudFront"),
    ([13, 249, 0, 0], 16, "CloudFront"),
    ([18, 64, 0, 0], 14, "CloudFront"),
    ([18, 154, 0, 0], 15, "CloudFront"),
    ([18, 160, 0, 0], 15, "CloudFront"),
    ([18, 164, 0, 0], 15, "CloudFront"),
    ([18, 172, 0, 0], 15, "CloudFront"),
    ([52, 84, 0, 0], 15, "CloudFront"),
    ([54, 182, 0, 0], 16, "CloudFront"),
    ([54, 192, 0, 0], 16, "CloudFront"),
    ([54, 230, 0, 0], 16, "CloudFront"),
    ([99, 84, 0, 0], 16, "CloudFront"),
    ([99, 86, 0, 0], 16, "CloudFront"),
    ([108, 138, 0, 0], 15, "CloudFront"),
    ([108, 156, 0, 0], 14, "CloudFront"),
    ([143, 204, 0, 0], 16, "CloudFront"),
    // Google front ends, shared by every Google service.
    ([142, 250, 0, 0], 15, "Google"),
    ([172, 217, 0, 0], 16, "Google"),
    ([216, 58, 192, 0], 19, "Google"),
    ([74, 125, 0, 0], 16, "Google"),
    ([173, 194, 0, 0], 16, "Google"),
    ([64, 233, 160, 0], 19, "Google"),
];

/// IPv6 ranges: (first 32 bits of the network, prefix length, name).
const CDN_V6: &[(u32, u8, &str)] = &[
    (0x2400_cb00, 32, "Cloudflare"),
    (0x2606_4700, 32, "Cloudflare"),
    (0x2803_f800, 32, "Cloudflare"),
    (0x2405_b500, 32, "Cloudflare"),
    (0x2405_8100, 32, "Cloudflare"),
    (0x2a06_98c0, 29, "Cloudflare"),
    (0x2c0f_f248, 32, "Cloudflare"),
    (0x2a04_4e40, 32, "Fastly"),
    (0x2a04_4e42, 32, "Fastly"),
    (0x2a02_26f0, 29, "Akamai"),
    (0x2600_1400, 24, "Akamai"),
    (0x2600_9000, 28, "CloudFront"),
    (0x2a00_1450, 32, "Google"),
    (0x2607_f8b0, 32, "Google"),
];

fn prefix_matches(value: u32, network: u32, bits: u8) -> bool {
    let mask = if bits == 0 { 0 } else { u32::MAX << (32 - u32::from(bits.min(32))) };
    value & mask == network & mask
}

fn cdn_by_name(name: &str) -> Option<&'static str> {
    CDN_SUFFIXES.iter().find_map(|(suffix, label)| {
        let rest = name.strip_suffix(suffix)?;
        (rest.is_empty() || rest.ends_with('.')).then_some(*label)
    })
}

/// Name of the large CDN an address belongs to. `names` are the host
/// names known for it (the CNAME target tells more than the address).
pub fn cdn_for(ip: &IpAddr, names: &[&str]) -> Option<&'static str> {
    if let Some(label) = names.iter().find_map(|name| cdn_by_name(name)) {
        return Some(label);
    }
    match ip {
        IpAddr::V4(v4) => {
            let value = u32::from(*v4);
            CDN_V4
                .iter()
                .find(|(network, bits, _)| prefix_matches(value, u32::from(Ipv4Addr::from(*network)), *bits))
                .map(|(_, _, label)| *label)
        }
        IpAddr::V6(v6) => {
            let octets = v6.octets();
            let value = u32::from_be_bytes([octets[0], octets[1], octets[2], octets[3]]);
            CDN_V6
                .iter()
                .find(|(network, bits, _)| prefix_matches(value, *network, *bits))
                .map(|(_, _, label)| *label)
        }
    }
}

// ----------------------------------------------------------------------
// The recording
// ----------------------------------------------------------------------

/// A connection event as the FLOW layer reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlowEvent {
    pub pid: u32,
    pub remote: IpAddr,
    pub remote_port: u16,
    pub protocol: u8,
}

/// Converts a WinDivert flow address to an IP address. The driver gives
/// four host-order words with the most significant one last; an IPv4
/// address arrives as an IPv4-mapped IPv6 one (`::ffff:a.b.c.d`).
pub fn flow_addr(words: [u32; 4]) -> IpAddr {
    let mut octets = [0u8; 16];
    for (index, word) in words.iter().rev().enumerate() {
        octets[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    let v6 = Ipv6Addr::from(octets);
    match v6.to_ipv4_mapped() {
        Some(v4) => IpAddr::V4(v4),
        None => IpAddr::V6(v6),
    }
}

/// Reads `WINDIVERT_DATA_FLOW` out of the 64-byte union of the address:
/// EndpointId (8), ParentEndpointId (8), ProcessId (4), LocalAddr (16),
/// RemoteAddr (16), LocalPort (2), RemotePort (2), Protocol (1).
pub fn parse_flow(data: &[u8; 64]) -> FlowEvent {
    let word = |at: usize| u32::from_ne_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
    FlowEvent {
        pid: word(16),
        remote: flow_addr([word(36), word(40), word(44), word(48)]),
        remote_port: u16::from_ne_bytes([data[54], data[55]]),
        protocol: data[56],
    }
}

/// False for endpoints that are useless in a site group: the machine
/// itself, the local network, multicast, and DNS servers.
pub fn worth_recording(ip: &IpAddr, port: u16) -> bool {
    if port == 53 || port == 5353 || port == 5355 {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => {
            !(v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_unspecified()
                // Carrier-grade NAT, 100.64.0.0/10.
                || (v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 64))
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // Unique local fc00::/7 and link-local fe80::/10.
                || first & 0xfe00 == 0xfc00
                || first & 0xffc0 == 0xfe80)
        }
    }
}

fn proto_name(protocol: u8) -> String {
    match protocol {
        6 => "tcp".to_owned(),
        17 => "udp".to_owned(),
        other => other.to_string(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct FlowKey {
    ip: IpAddr,
    port: u16,
    protocol: u8,
}

struct FlowStat {
    count: u32,
    /// Name the address had when the program first connected to it.
    name: Option<String>,
    apps: BTreeSet<String>,
}

/// Everything one recording has collected. Both observer threads write
/// here; the status request reads it.
#[derive(Default)]
pub struct Book {
    flows: HashMap<FlowKey, FlowStat>,
    pub dns: DnsTable,
    flows_seen: u64,
    dns_answers: u64,
    truncated: bool,
    /// Set by an observer thread that had to give up.
    fault: Option<String>,
}

impl Book {
    /// Counts a new connection of a watched program (`app` is the file
    /// name of its executable).
    pub fn record(&mut self, event: &FlowEvent, app: &str) {
        self.flows_seen += 1;
        if !worth_recording(&event.remote, event.remote_port) {
            return;
        }
        let key = FlowKey {
            ip: event.remote,
            port: event.remote_port,
            protocol: event.protocol,
        };
        if !self.flows.contains_key(&key) && self.flows.len() >= MAX_ADDRESSES {
            self.truncated = true;
            return;
        }
        let name = self.dns.latest(&event.remote).map(str::to_owned);
        let stat = self.flows.entry(key).or_insert_with(|| FlowStat {
            count: 0,
            name: None,
            apps: BTreeSet::new(),
        });
        stat.count = stat.count.saturating_add(1);
        if stat.name.is_none() {
            stat.name = name;
        }
        if !stat.apps.contains(app) {
            stat.apps.insert(app.to_owned());
        }
    }

    pub fn learn(&mut self, answer: &DnsAnswer) {
        self.dns_answers += 1;
        self.dns.insert(answer);
    }

    /// The recorded endpoints: named ones first, busiest first.
    pub fn entries(&self) -> Vec<RecordedAddress> {
        let mut out: Vec<RecordedAddress> = self
            .flows
            .iter()
            .map(|(key, stat)| {
                // A response that arrived after the connection event still
                // names the address.
                let domain = stat
                    .name
                    .clone()
                    .or_else(|| self.dns.latest(&key.ip).map(str::to_owned));
                let all = self.dns.names(&key.ip);
                let aliases: Vec<String> = all
                    .iter()
                    .filter(|name| Some(**name) != domain.as_deref())
                    .take(ALIASES_SHOWN)
                    .map(|name| (*name).to_owned())
                    .collect();
                let mut hints: Vec<&str> = all.clone();
                hints.extend(all.iter().filter_map(|name| self.dns.cname(&key.ip, name)));
                RecordedAddress {
                    ip: key.ip.to_string(),
                    port: key.port,
                    proto: proto_name(key.protocol),
                    count: stat.count,
                    cdn: cdn_for(&key.ip, &hints).map(str::to_owned),
                    domain,
                    aliases,
                    apps: stat.apps.iter().cloned().collect(),
                }
            })
            .collect();
        out.sort_by(|a, b| {
            a.domain
                .is_none()
                .cmp(&b.domain.is_none())
                .then(b.count.cmp(&a.count))
                .then_with(|| a.ip.cmp(&b.ip))
                .then(a.port.cmp(&b.port))
        });
        out
    }
}

// ----------------------------------------------------------------------
// Rows for the screen
// ----------------------------------------------------------------------

/// What can be added to a site group: a domain, or an address that has
/// no name. Several recorded endpoints fold into one target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The domain or the bare address.
    pub value: String,
    pub named: bool,
    /// Distinct addresses behind the target.
    pub addresses: usize,
    /// Ports by protocol, e.g. "TCP 443 · UDP 27015-27030".
    pub ports: String,
    pub count: u32,
    pub apps: Vec<String>,
    pub cdn: Option<String>,
    /// At least one connection was TCP: a site group acts on TCP only.
    pub tcp: bool,
}

fn port_list(ports: &BTreeSet<u16>) -> String {
    let all: Vec<u16> = ports.iter().copied().collect();
    match all.as_slice() {
        [] => String::new(),
        [one] => one.to_string(),
        few if few.len() <= 3 => few.iter().map(u16::to_string).collect::<Vec<_>>().join(", "),
        many => format!("{}-{} ({})", many[0], many[many.len() - 1], many.len()),
    }
}

/// Folds the recorded endpoints into group targets, keeping their order.
#[allow(dead_code)]
pub fn targets(entries: &[RecordedAddress]) -> Vec<Target> {
    struct Acc {
        named: bool,
        ips: BTreeSet<String>,
        ports: BTreeMap<String, BTreeSet<u16>>,
        count: u32,
        apps: BTreeSet<String>,
        cdn: Option<String>,
    }
    let mut order: Vec<String> = Vec::new();
    let mut by_value: HashMap<String, Acc> = HashMap::new();
    for entry in entries {
        let value = entry.domain.clone().unwrap_or_else(|| entry.ip.clone());
        let acc = by_value.entry(value.clone()).or_insert_with(|| {
            order.push(value);
            Acc {
                named: entry.domain.is_some(),
                ips: BTreeSet::new(),
                ports: BTreeMap::new(),
                count: 0,
                apps: BTreeSet::new(),
                cdn: None,
            }
        });
        acc.ips.insert(entry.ip.clone());
        acc.ports.entry(entry.proto.clone()).or_default().insert(entry.port);
        acc.count = acc.count.saturating_add(entry.count);
        acc.apps.extend(entry.apps.iter().cloned());
        if acc.cdn.is_none() {
            acc.cdn = entry.cdn.clone();
        }
    }
    order
        .into_iter()
        .filter_map(|value| {
            let acc = by_value.remove(&value)?;
            let ports = acc
                .ports
                .iter()
                .map(|(proto, ports)| format!("{} {}", proto.to_uppercase(), port_list(ports)))
                .collect::<Vec<_>>()
                .join(" · ");
            Some(Target {
                value,
                named: acc.named,
                addresses: acc.ips.len(),
                ports,
                count: acc.count,
                apps: acc.apps.into_iter().collect(),
                cdn: acc.cdn,
                tcp: acc.ports.contains_key("tcp"),
            })
        })
        .collect()
}

// ----------------------------------------------------------------------
// The recorder
// ----------------------------------------------------------------------

type LogFn = dyn Fn(&str, &str) + Send + Sync;

struct State {
    /// Live capture; `None` when nothing is being recorded.
    session: Option<capture::Session>,
    /// Bumped on every start so a late timer cannot stop a newer recording.
    serial: u64,
    apps: Vec<String>,
    started: Option<Instant>,
    /// Length of the finished recording.
    elapsed: Duration,
    book: Arc<Mutex<Book>>,
    error: Option<String>,
    dns_error: Option<String>,
}

struct Inner {
    state: Mutex<State>,
    log: Box<LogFn>,
}

/// Owns the recording. Lives in the service, so a recording goes on while
/// the window is closed.
#[derive(Clone)]
pub struct FlowRecorder {
    inner: Arc<Inner>,
}

impl FlowRecorder {
    /// `log(level, message)` receives the few lines the recorder writes
    /// to the service log.
    pub fn new(log: impl Fn(&str, &str) + Send + Sync + 'static) -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    session: None,
                    serial: 0,
                    apps: Vec::new(),
                    started: None,
                    elapsed: Duration::ZERO,
                    book: Arc::new(Mutex::new(Book::default())),
                    error: None,
                    dns_error: None,
                }),
                log: Box::new(log),
            }),
        }
    }

    /// Starts a new recording for the given executable paths; the result
    /// of the previous one is dropped. Blocks while the driver opens.
    pub fn start(&self, paths: Vec<String>) -> Result<(), String> {
        let mut targets: Vec<String> = paths
            .iter()
            .map(|path| path.trim().to_lowercase())
            .filter(|path| !path.is_empty())
            .collect();
        targets.sort();
        targets.dedup();
        if targets.is_empty() {
            return Err("no programs to record".to_owned());
        }
        if targets.len() > MAX_APPS {
            return Err(format!("too many programs: {} (the limit is {MAX_APPS})", targets.len()));
        }

        let mut state = self.inner.state.lock();
        if state.session.is_some() {
            return Err("a recording is already running".to_owned());
        }
        let book = Arc::new(Mutex::new(Book::default()));
        let opened = capture::Session::open(&targets, Arc::clone(&book))?;
        state.serial += 1;
        state.apps = targets;
        state.started = Some(Instant::now());
        state.elapsed = Duration::ZERO;
        state.book = book;
        state.error = None;
        state.dns_error = opened.dns_error.clone();
        state.session = Some(opened);
        let serial = state.serial;
        let count = state.apps.len();
        let dns_note = state
            .dns_error
            .as_ref()
            .map_or_else(String::new, |error| format!("; no domain names: {error}"));
        drop(state);

        (self.inner.log)(
            "info",
            &format!("[flow-recorder] recording started for {count} program(s){dns_note}"),
        );

        // Stops a recording nobody came back for. Without the thread the
        // recording still works, it just has no time limit.
        let recorder = self.clone();
        let _ = std::thread::Builder::new()
            .name("flow-recorder-limit".to_owned())
            .spawn(move || {
                let deadline = Instant::now() + MAX_RECORDING;
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    let state = recorder.inner.state.lock();
                    if state.serial != serial || state.session.is_none() {
                        return;
                    }
                    drop(state);
                    if Instant::now() >= deadline {
                        recorder.finish(Some(serial), Some("the time limit was reached".to_owned()));
                        return;
                    }
                }
            });
        Ok(())
    }

    /// Stops the recording; the result stays available. Blocks until the
    /// observer threads have left the driver (a few seconds at most).
    pub fn stop(&self) {
        self.finish(None, None);
    }

    fn finish(&self, only_serial: Option<u64>, reason: Option<String>) {
        let mut state = self.inner.state.lock();
        if only_serial.is_some_and(|serial| serial != state.serial) {
            return;
        }
        let Some(session) = state.session.take() else { return };
        state.elapsed = state.started.map_or(Duration::ZERO, |at| at.elapsed());
        if state.error.is_none() {
            state.error = reason.clone();
        }
        let found = state.book.lock().flows.len();
        drop(state);
        // Outside the lock: status requests keep answering meanwhile.
        session.close();
        (self.inner.log)(
            "info",
            &format!(
                "[flow-recorder] recording stopped{}: {found} address(es)",
                reason.map_or_else(String::new, |reason| format!(" ({reason})"))
            ),
        );
    }

    pub fn status(&self) -> RecorderStatus {
        // An observer that gave up ends the recording.
        let fault = {
            let state = self.inner.state.lock();
            let fault = state.book.lock().fault.clone();
            fault.filter(|_| state.session.is_some()).map(|fault| (state.serial, fault))
        };
        if let Some((serial, fault)) = fault {
            self.finish(Some(serial), Some(fault));
        }

        let state = self.inner.state.lock();
        let book = state.book.lock();
        let recording = state.session.is_some();
        let elapsed = if recording {
            state.started.map_or(Duration::ZERO, |at| at.elapsed())
        } else {
            state.elapsed
        };
        RecorderStatus {
            recording,
            apps: state.apps.clone(),
            elapsed_secs: elapsed.as_secs(),
            limit_secs: MAX_RECORDING.as_secs(),
            flows_seen: book.flows_seen,
            dns_answers: book.dns_answers,
            error: state.error.clone(),
            dns_error: state.dns_error.clone(),
            truncated: book.truncated,
            entries: book.entries(),
        }
    }
}

// ----------------------------------------------------------------------
// WinDivert
// ----------------------------------------------------------------------

#[cfg(windows)]
mod capture {
    //! The two WinDivert handles and the threads that read them.
    //!
    //! `WinDivert.dll` is loaded at run time from the engine folder: the
    //! same file the engine uses, so the handle goes to the driver that is
    //! already loaded (stock or the hidden one, by the current mode).

    use std::collections::{HashMap, HashSet};
    use std::ffi::{c_char, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use parking_lot::Mutex;
    use windows::core::{PCSTR, PCWSTR};
    use windows::Win32::Foundation::GetLastError;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    use super::{dns_payload, parse_dns_response, parse_flow, Book};

    const LAYER_NETWORK: i32 = 0;
    const LAYER_FLOW: i32 = 2;
    const FLAG_SNIFF: u64 = 0x0001;
    const FLAG_RECV_ONLY: u64 = 0x0004;
    const SHUTDOWN_RECV: i32 = 0x1;
    const EVENT_FLOW_ESTABLISHED: u8 = 1;
    /// Bit of the flag byte of `WINDIVERT_ADDRESS`: the Loopback field.
    const ADDR_LOOPBACK: u8 = 0x04;
    /// `WinDivertRecv` after a shutdown, once the queue is empty.
    const ERROR_NO_DATA: u32 = 232;
    const INVALID_HANDLE: isize = -1;
    /// Priority of the DNS sniffer among NETWORK handles. It only copies
    /// packets, so the value just has to differ from the engine's (0 by
    /// default; test runs use 2000).
    const DNS_PRIORITY: i16 = 1500;
    /// How long a process id is trusted to mean the same program.
    const PID_TTL: Duration = Duration::from_secs(15);

    /// `WINDIVERT_ADDRESS`: 80 bytes. The bit fields after the timestamp
    /// are Layer:8, Event:8, then one byte of flags (Sniffed, Outbound,
    /// Loopback, Impostor, IPv6, three checksum bits).
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Address {
        timestamp: i64,
        layer: u8,
        event: u8,
        flags: u8,
        reserved1: u8,
        reserved2: u32,
        data: [u8; 64],
    }

    const _: () = assert!(std::mem::size_of::<Address>() == 80);

    type OpenFn = unsafe extern "C" fn(*const c_char, i32, i16, u64) -> isize;
    type RecvFn = unsafe extern "C" fn(isize, *mut c_void, u32, *mut u32, *mut Address) -> i32;
    type ShutdownFn = unsafe extern "C" fn(isize, i32) -> i32;
    type CloseFn = unsafe extern "C" fn(isize) -> i32;

    #[derive(Clone, Copy)]
    struct Api {
        open: OpenFn,
        recv: RecvFn,
        shutdown: ShutdownFn,
        close: CloseFn,
    }

    impl Api {
        /// Loads the library and resolves the four calls. The library
        /// stays loaded for the life of the process.
        fn load(dll: &std::path::Path) -> Result<Self, String> {
            let wide: Vec<u16> = dll.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
            unsafe {
                let module = LoadLibraryW(PCWSTR(wide.as_ptr()))
                    .map_err(|error| format!("cannot load {}: {error}", dll.display()))?;
                let symbol = |name: &'static [u8]| {
                    GetProcAddress(module, PCSTR(name.as_ptr())).ok_or_else(|| {
                        format!(
                            "{} has no {}",
                            dll.display(),
                            String::from_utf8_lossy(&name[..name.len() - 1])
                        )
                    })
                };
                Ok(Self {
                    open: std::mem::transmute::<_, OpenFn>(symbol(b"WinDivertOpen\0")?),
                    recv: std::mem::transmute::<_, RecvFn>(symbol(b"WinDivertRecv\0")?),
                    shutdown: std::mem::transmute::<_, ShutdownFn>(symbol(b"WinDivertShutdown\0")?),
                    close: std::mem::transmute::<_, CloseFn>(symbol(b"WinDivertClose\0")?),
                })
            }
        }

        fn open_handle(&self, filter: &'static [u8], layer: i32, priority: i16) -> Result<isize, String> {
            let handle = unsafe {
                (self.open)(filter.as_ptr().cast(), layer, priority, FLAG_SNIFF | FLAG_RECV_ONLY)
            };
            if handle == INVALID_HANDLE || handle == 0 {
                let code = unsafe { GetLastError() }.0;
                return Err(open_error(code));
            }
            Ok(handle)
        }
    }

    fn open_error(code: u32) -> String {
        let hint = match code {
            2 => "the driver file is missing next to WinDivert.dll",
            5 => "administrator rights are required",
            87 => "the driver rejected the filter or the flags",
            577 => "the driver signature was rejected by Windows",
            654 => "an incompatible driver version is already loaded",
            1060 => "the driver is not installed",
            1275 => "the driver is blocked by Windows or security software",
            1753 => "the Base Filtering Engine service is not running",
            _ => "WinDivertOpen failed",
        };
        format!("{hint} (error {code})")
    }

    /// A handle shared between its reader thread and the stopper: the
    /// thread takes it out before closing, so a shutdown never reaches a
    /// closed handle.
    type Slot = Arc<Mutex<Option<isize>>>;

    pub struct Session {
        api: Api,
        slots: Vec<Slot>,
        threads: Vec<JoinHandle<()>>,
        pub dns_error: Option<String>,
    }

    impl Session {
        pub fn open(targets: &[String], book: Arc<Mutex<Book>>) -> Result<Self, String> {
            let binaries = crate::platform::process::resolve_binaries().map_err(|error| error.to_string())?;
            let api = Api::load(&binaries.windivert_dll)?;

            // Every new connection; the choice by program is made here in
            // user mode, so programs started later are caught too.
            let flow = api.open_handle(b"true\0", LAYER_FLOW, 0)?;
            let flow_slot: Slot = Arc::new(Mutex::new(Some(flow)));
            let mut slots = vec![Arc::clone(&flow_slot)];
            let mut threads = Vec::new();

            let targets: HashSet<String> = targets.iter().cloned().collect();
            let flow_book = Arc::clone(&book);
            let spawned = std::thread::Builder::new()
                .name("flow-recorder-flows".to_owned())
                .spawn(move || flow_loop(api, flow, &flow_slot, &targets, &flow_book));
            match spawned {
                Ok(thread) => threads.push(thread),
                Err(error) => {
                    unsafe { (api.close)(flow) };
                    return Err(format!("cannot start the reader thread: {error}"));
                }
            }

            // Names are optional: without the DNS observer the recording
            // still collects addresses.
            let mut dns_error = None;
            match api.open_handle(b"udp.SrcPort == 53\0", LAYER_NETWORK, DNS_PRIORITY) {
                Ok(dns) => {
                    let dns_slot: Slot = Arc::new(Mutex::new(Some(dns)));
                    slots.push(Arc::clone(&dns_slot));
                    let spawned = std::thread::Builder::new()
                        .name("flow-recorder-dns".to_owned())
                        .spawn(move || dns_loop(api, dns, &dns_slot, &book));
                    match spawned {
                        Ok(thread) => threads.push(thread),
                        Err(error) => {
                            unsafe { (api.close)(dns) };
                            slots.pop();
                            dns_error = Some(format!("cannot start the reader thread: {error}"));
                        }
                    }
                }
                Err(error) => dns_error = Some(error),
            }

            Ok(Self {
                api,
                slots,
                threads,
                dns_error,
            })
        }

        /// Asks the driver to stop feeding the handles and waits for the
        /// threads: each one closes its handle when its queue is empty.
        pub fn close(self) {
            for slot in &self.slots {
                if let Some(handle) = *slot.lock() {
                    unsafe { (self.api.shutdown)(handle, SHUTDOWN_RECV) };
                }
            }
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline && self.threads.iter().any(|thread| !thread.is_finished()) {
                std::thread::sleep(Duration::from_millis(20));
            }
            // A thread still inside the driver is woken by closing its
            // handle under it.
            for slot in &self.slots {
                if let Some(handle) = slot.lock().take() {
                    unsafe { (self.api.close)(handle) };
                }
            }
            for thread in self.threads {
                let _ = thread.join();
            }
        }
    }

    /// Closes the handle unless the stopper already did.
    fn release(api: Api, slot: &Slot) {
        if let Some(handle) = slot.lock().take() {
            unsafe { (api.close)(handle) };
        }
    }

    /// Process id -> file name of a watched program, or `None` for any
    /// other process. Answers are cached for a short time: ids are reused.
    struct Pids<'a> {
        targets: &'a HashSet<String>,
        known: HashMap<u32, (Option<String>, Instant)>,
    }

    impl Pids<'_> {
        fn app(&mut self, pid: u32) -> Option<String> {
            if let Some((app, at)) = self.known.get(&pid) {
                if at.elapsed() < PID_TTL {
                    return app.clone();
                }
            }
            if self.known.len() > 4096 {
                self.known.retain(|_, (_, at)| at.elapsed() < PID_TTL);
            }
            let app = crate::platform::app_split::process_path(pid)
                .map(|path| path.to_lowercase())
                .filter(|path| self.targets.contains(path))
                .map(|path| path.rsplit('\\').next().unwrap_or(&path).to_owned());
            self.known.insert(pid, (app.clone(), Instant::now()));
            app
        }
    }

    fn flow_loop(api: Api, handle: isize, slot: &Slot, targets: &HashSet<String>, book: &Mutex<Book>) {
        let mut pids = Pids {
            targets,
            known: HashMap::new(),
        };
        let mut failures = 0u32;
        loop {
            let mut addr = Address {
                timestamp: 0,
                layer: 0,
                event: 0,
                flags: 0,
                reserved1: 0,
                reserved2: 0,
                data: [0; 64],
            };
            let ok = unsafe { (api.recv)(handle, std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut addr) };
            if ok == 0 {
                let code = unsafe { GetLastError() }.0;
                if code == ERROR_NO_DATA || slot.lock().is_none() {
                    break;
                }
                failures += 1;
                if failures > 50 {
                    book.lock().fault = Some(format!("the connection observer failed (error {code})"));
                    break;
                }
                continue;
            }
            failures = 0;
            if addr.event != EVENT_FLOW_ESTABLISHED || addr.flags & ADDR_LOOPBACK != 0 {
                continue;
            }
            let event = parse_flow(&addr.data);
            if let Some(app) = pids.app(event.pid) {
                book.lock().record(&event, &app);
            }
        }
        release(api, slot);
    }

    fn dns_loop(api: Api, handle: isize, slot: &Slot, book: &Mutex<Book>) {
        // The largest packet WinDivert hands out.
        let mut packet = vec![0u8; 40 + 0xffff];
        let mut failures = 0u32;
        loop {
            let mut len = 0u32;
            let ok = unsafe {
                (api.recv)(
                    handle,
                    packet.as_mut_ptr().cast(),
                    packet.len() as u32,
                    &mut len,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                let code = unsafe { GetLastError() }.0;
                if code == ERROR_NO_DATA || slot.lock().is_none() {
                    break;
                }
                // Names are optional: a broken observer ends quietly.
                failures += 1;
                if failures > 50 {
                    break;
                }
                continue;
            }
            failures = 0;
            let data = &packet[..(len as usize).min(packet.len())];
            if let Some(answer) = dns_payload(data).and_then(parse_dns_response) {
                book.lock().learn(&answer);
            }
        }
        release(api, slot);
    }
}

#[cfg(not(windows))]
mod capture {
    //! Recording is built on WinDivert; other systems have no observer yet.

    use std::sync::Arc;

    use parking_lot::Mutex;

    use super::Book;

    pub struct Session {
        pub dns_error: Option<String>,
    }

    impl Session {
        pub fn open(_targets: &[String], _book: Arc<Mutex<Book>>) -> Result<Self, String> {
            Err("recording connections is available on Windows only".to_owned())
        }

        pub fn close(self) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes a name as plain labels.
    fn labels(name: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for label in name.split('.').filter(|label| !label.is_empty()) {
            out.push(label.len() as u8);
            out.extend_from_slice(label.as_bytes());
        }
        out.push(0);
        out
    }

    /// A record whose owner is a pointer to the question name.
    fn record(kind: u16, data: &[u8]) -> Vec<u8> {
        let mut out = vec![0xc0, 0x0c];
        out.extend_from_slice(&kind.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&300u32.to_be_bytes());
        out.extend_from_slice(&(data.len() as u16).to_be_bytes());
        out.extend_from_slice(data);
        out
    }

    fn response(flags: u16, name: &str, records: &[Vec<u8>]) -> Vec<u8> {
        let mut out = vec![0x12, 0x34];
        out.extend_from_slice(&flags.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&(records.len() as u16).to_be_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&labels(name));
        out.extend_from_slice(&[0, 1, 0, 1]);
        for record in records {
            out.extend_from_slice(record);
        }
        out
    }

    fn v4(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn a_and_aaaa_records_are_read() {
        let v6: Ipv6Addr = "2a00:1450:4010:c0f::5e".parse().unwrap();
        let msg = response(
            0x8180,
            "Lobby.Example.com",
            &[record(1, &[93, 184, 216, 34]), record(28, &v6.octets()), record(1, &[93, 184, 216, 35])],
        );
        let answer = parse_dns_response(&msg).unwrap();
        assert_eq!(answer.name, "lobby.example.com");
        assert_eq!(answer.cname, None);
        assert_eq!(answer.addrs, vec![v4("93.184.216.34"), IpAddr::V6(v6), v4("93.184.216.35")]);
    }

    #[test]
    fn the_question_name_wins_over_the_cname_chain() {
        // game.example.com CNAME d1.cloudfront.net; the A record is owned
        // by the CNAME target, written with a pointer into the CNAME data.
        let cname_data = labels("d1.cloudfront.net");
        let mut msg = response(0x8180, "game.example.com", &[record(5, &cname_data)]);
        // The CNAME data starts 12 bytes into its record.
        let target_at = (msg.len() - cname_data.len()) as u16;
        let mut a = vec![0xc0 | (target_at >> 8) as u8, target_at as u8];
        a.extend_from_slice(&[0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 13, 32, 1, 2]);
        msg.extend_from_slice(&a);
        msg[7] = 2;
        let answer = parse_dns_response(&msg).unwrap();
        assert_eq!(answer.name, "game.example.com");
        assert_eq!(answer.cname.as_deref(), Some("d1.cloudfront.net"));
        assert_eq!(answer.addrs, vec![v4("13.32.1.2")]);
    }

    #[test]
    fn queries_errors_and_empty_answers_are_ignored() {
        let a = record(1, &[1, 2, 3, 4]);
        // A query, not a response.
        assert_eq!(parse_dns_response(&response(0x0100, "example.com", &[a.clone()])), None);
        // NXDOMAIN.
        assert_eq!(parse_dns_response(&response(0x8183, "example.com", &[a.clone()])), None);
        // A response without addresses (only a TXT record).
        assert_eq!(parse_dns_response(&response(0x8180, "example.com", &[record(16, b"\x03abc")])), None);
        // Too short and empty input.
        assert_eq!(parse_dns_response(&[0x12, 0x34, 0x81]), None);
        assert_eq!(parse_dns_response(&[]), None);
        // The good one, for contrast.
        assert!(parse_dns_response(&response(0x8180, "example.com", &[a])).is_some());
    }

    #[test]
    fn broken_messages_do_not_hang_or_panic() {
        // A name that points at itself.
        let mut looped = vec![0x12, 0x34, 0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0];
        looped.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1]);
        assert_eq!(parse_dns_response(&looped), None);

        // A label with bytes that are not a host name.
        let mut odd = response(0x8180, "example.com", &[record(1, &[1, 2, 3, 4])]);
        odd[13] = b' ';
        assert_eq!(parse_dns_response(&odd), None);

        // The answer section is cut in the middle of the second record:
        // the first one is still used.
        let full = response(0x8180, "example.com", &[record(1, &[1, 2, 3, 4]), record(1, &[5, 6, 7, 8])]);
        let cut = &full[..full.len() - 3];
        assert_eq!(parse_dns_response(cut).unwrap().addrs, vec![v4("1.2.3.4")]);

        // Every prefix of a valid message is safe to parse.
        for len in 0..full.len() {
            let _ = parse_dns_response(&full[..len]);
        }
    }

    #[test]
    fn the_dns_payload_is_cut_out_of_ip_packets() {
        let dns = response(0x8180, "example.com", &[record(1, &[1, 2, 3, 4])]);
        let mut udp = Vec::new();
        udp.extend_from_slice(&53u16.to_be_bytes());
        udp.extend_from_slice(&50000u16.to_be_bytes());
        udp.extend_from_slice(&((8 + dns.len()) as u16).to_be_bytes());
        udp.extend_from_slice(&[0, 0]);
        udp.extend_from_slice(&dns);

        // IPv4 with a 24-byte header (one option word).
        let mut ip4 = vec![0x46, 0, 0, 0, 0, 0, 0, 0, 64, 17, 0, 0, 8, 8, 8, 8, 192, 168, 1, 2, 0, 0, 0, 0];
        ip4.extend_from_slice(&udp);
        assert_eq!(dns_payload(&ip4), Some(dns.as_slice()));

        // The same datagram over IPv6.
        let mut ip6 = vec![0x60, 0, 0, 0, 0, 0, 17, 64];
        ip6.extend_from_slice(&[0; 32]);
        ip6.extend_from_slice(&udp);
        assert_eq!(dns_payload(&ip6), Some(dns.as_slice()));

        // Not from port 53.
        let mut other = ip4.clone();
        other[24] = 0x01;
        assert_eq!(dns_payload(&other), None);
        // TCP.
        let mut tcp = ip4.clone();
        tcp[9] = 6;
        assert_eq!(dns_payload(&tcp), None);
        // A later fragment has no UDP header.
        let mut fragment = ip4.clone();
        fragment[7] = 0x10;
        assert_eq!(dns_payload(&fragment), None);
        // Cut packets.
        assert_eq!(dns_payload(&ip4[..20]), None);
        assert_eq!(dns_payload(&[]), None);
    }

    fn answer(name: &str, cname: Option<&str>, addrs: &[&str]) -> DnsAnswer {
        DnsAnswer {
            name: name.to_owned(),
            cname: cname.map(str::to_owned),
            addrs: addrs.iter().map(|ip| v4(ip)).collect(),
        }
    }

    fn flow(ip: &str, port: u16, protocol: u8) -> FlowEvent {
        FlowEvent {
            pid: 100,
            remote: v4(ip),
            remote_port: port,
            protocol,
        }
    }

    #[test]
    fn an_address_gets_the_name_resolved_last() {
        let mut table = DnsTable::default();
        table.insert(&answer("a.example.com", None, &["1.1.1.1", "2.2.2.2"]));
        table.insert(&answer("b.example.com", None, &["2.2.2.2"]));
        assert_eq!(table.latest(&v4("1.1.1.1")), Some("a.example.com"));
        assert_eq!(table.latest(&v4("2.2.2.2")), Some("b.example.com"));
        assert_eq!(table.names(&v4("2.2.2.2")), vec!["b.example.com", "a.example.com"]);
        assert_eq!(table.latest(&v4("3.3.3.3")), None);
        // A repeated response makes its name the latest again, without a
        // duplicate.
        table.insert(&answer("a.example.com", None, &["2.2.2.2"]));
        assert_eq!(table.names(&v4("2.2.2.2")), vec!["a.example.com", "b.example.com"]);
        // The oldest name leaves when an address has too many.
        for n in 0..NAMES_PER_ADDRESS {
            table.insert(&answer(&format!("n{n}.example.com"), None, &["2.2.2.2"]));
        }
        let names = table.names(&v4("2.2.2.2"));
        assert_eq!(names.len(), NAMES_PER_ADDRESS);
        assert!(!names.contains(&"a.example.com") && !names.contains(&"b.example.com"));
    }

    #[test]
    fn connections_are_matched_with_names() {
        let mut book = Book::default();
        book.learn(&answer("lobby.game.com", None, &["45.10.20.30"]));
        // Named at the moment of the first connection.
        book.record(&flow("45.10.20.30", 443, 6), "game.exe");
        // Another site resolves to the same address later: the endpoint
        // keeps the name it was opened with.
        book.learn(&answer("other.site.org", None, &["45.10.20.30"]));
        book.record(&flow("45.10.20.30", 443, 6), "launcher.exe");
        // No DNS response at all.
        book.record(&flow("162.249.72.5", 5000, 17), "game.exe");
        // The response arrives after the connection event.
        book.record(&flow("77.88.55.60", 443, 6), "game.exe");
        book.learn(&answer("late.game.com", None, &["77.88.55.60"]));
        // Local and DNS endpoints are counted but not kept.
        book.record(&flow("192.168.1.1", 80, 6), "game.exe");
        book.record(&flow("127.0.0.1", 9000, 6), "game.exe");
        book.record(&flow("8.8.8.8", 53, 17), "game.exe");

        let entries = book.entries();
        assert_eq!(entries.len(), 3);
        assert_eq!(book.flows_seen, 7);
        // Named entries first, the busiest first.
        assert_eq!(entries[0].domain.as_deref(), Some("lobby.game.com"));
        assert_eq!(entries[0].count, 2);
        assert_eq!(entries[0].aliases, vec!["other.site.org"]);
        assert_eq!(entries[0].apps, vec!["game.exe", "launcher.exe"]);
        assert_eq!(entries[0].proto, "tcp");
        assert_eq!(entries[1].domain.as_deref(), Some("late.game.com"));
        assert_eq!(entries[2].domain, None);
        assert_eq!((entries[2].ip.as_str(), entries[2].port, entries[2].proto.as_str()), ("162.249.72.5", 5000, "udp"));
    }

    #[test]
    fn a_recording_keeps_a_bounded_number_of_addresses() {
        let mut book = Book::default();
        for n in 0..(MAX_ADDRESSES as u32 + 10) {
            let ip = IpAddr::V4(Ipv4Addr::from(0x2d00_0000 + n));
            book.record(
                &FlowEvent {
                    pid: 1,
                    remote: ip,
                    remote_port: 443,
                    protocol: 6,
                },
                "a.exe",
            );
        }
        assert_eq!(book.entries().len(), MAX_ADDRESSES);
        assert!(book.truncated);
        // A known endpoint is still counted when the book is full.
        book.record(&flow("45.0.0.0", 443, 6), "a.exe");
        assert_eq!(book.entries().iter().find(|e| e.ip == "45.0.0.0").unwrap().count, 2);
    }

    #[test]
    fn flow_addresses_are_decoded() {
        // ::ffff:93.184.216.34 the way the driver stores it.
        assert_eq!(flow_addr([0x5db8_d822, 0x0000_ffff, 0, 0]), v4("93.184.216.34"));
        let v6: IpAddr = "2a00:1450:4010:c0f::5e".parse().unwrap();
        assert_eq!(flow_addr([0x0000_005e, 0, 0x4010_0c0f, 0x2a00_1450]), v6);

        let mut data = [0u8; 64];
        data[16..20].copy_from_slice(&4321u32.to_ne_bytes());
        data[36..40].copy_from_slice(&0x5db8_d822u32.to_ne_bytes());
        data[40..44].copy_from_slice(&0x0000_ffffu32.to_ne_bytes());
        data[52..54].copy_from_slice(&50123u16.to_ne_bytes());
        data[54..56].copy_from_slice(&443u16.to_ne_bytes());
        data[56] = 6;
        assert_eq!(
            parse_flow(&data),
            FlowEvent {
                pid: 4321,
                remote: v4("93.184.216.34"),
                remote_port: 443,
                protocol: 6,
            }
        );
    }

    #[test]
    fn local_and_service_endpoints_are_skipped() {
        for (ip, port) in [
            ("127.0.0.1", 443),
            ("10.1.2.3", 443),
            ("192.168.0.10", 443),
            ("172.16.5.5", 443),
            ("169.254.1.1", 443),
            ("100.64.0.1", 443),
            ("224.0.0.251", 443),
            ("255.255.255.255", 443),
            ("0.0.0.0", 443),
            ("::1", 443),
            ("fe80::1", 443),
            ("fd00::1", 443),
            ("ff02::fb", 443),
            ("8.8.8.8", 53),
        ] {
            assert!(!worth_recording(&ip.parse().unwrap(), port), "kept: {ip}:{port}");
        }
        for ip in ["8.8.8.8", "100.128.0.1", "2a00:1450::200e", "172.32.0.1"] {
            assert!(worth_recording(&ip.parse().unwrap(), 443), "skipped: {ip}");
        }
    }

    #[test]
    fn large_cdns_are_recognized() {
        assert_eq!(cdn_for(&v4("104.16.1.1"), &[]), Some("Cloudflare"));
        assert_eq!(cdn_for(&v4("172.67.10.10"), &[]), Some("Cloudflare"));
        assert_eq!(cdn_for(&v4("151.101.65.140"), &[]), Some("Fastly"));
        assert_eq!(cdn_for(&v4("23.45.67.89"), &[]), Some("Akamai"));
        assert_eq!(cdn_for(&v4("13.33.0.1"), &[]), Some("CloudFront"));
        assert_eq!(cdn_for(&"2606:4700::6810:1".parse().unwrap(), &[]), Some("Cloudflare"));
        assert_eq!(cdn_for(&"2a06:98c1::1".parse().unwrap(), &[]), Some("Cloudflare"));
        assert_eq!(cdn_for(&v4("45.10.20.30"), &[]), None);
        assert_eq!(cdn_for(&v4("172.72.0.1"), &[]), None);
        assert_eq!(cdn_for(&"2a02:6b8::1".parse().unwrap(), &[]), None);
        // The CNAME target tells it even for an unknown address.
        assert_eq!(cdn_for(&v4("45.10.20.30"), &["d1.cloudfront.net"]), Some("CloudFront"));
        assert_eq!(cdn_for(&v4("45.10.20.30"), &["e1.a.akamaiedge.net"]), Some("Akamai"));
        // A look-alike ending is not a CDN.
        assert_eq!(cdn_for(&v4("45.10.20.30"), &["notcloudfront.net", "cloudfront.net.evil.com"]), None);

        let mut book = Book::default();
        book.learn(&answer("cdn.game.com", Some("d1.cloudfront.net"), &["45.10.20.30"]));
        book.record(&flow("45.10.20.30", 443, 6), "game.exe");
        book.record(&flow("104.18.5.5", 443, 6), "game.exe");
        let entries = book.entries();
        assert_eq!(entries[0].cdn.as_deref(), Some("CloudFront"));
        assert_eq!(entries[1].cdn.as_deref(), Some("Cloudflare"));
    }

    #[test]
    fn endpoints_fold_into_group_targets() {
        let entry = |ip: &str, port: u16, proto: &str, count: u32, domain: Option<&str>, cdn: Option<&str>| RecordedAddress {
            ip: ip.to_owned(),
            port,
            proto: proto.to_owned(),
            count,
            domain: domain.map(str::to_owned),
            aliases: Vec::new(),
            apps: vec!["game.exe".to_owned()],
            cdn: cdn.map(str::to_owned),
        };
        let mut udp: Vec<RecordedAddress> =
            (0..5).map(|n| entry("162.249.72.5", 5000 + n, "udp", 1, None, None)).collect();
        let mut entries = vec![
            entry("45.10.20.30", 443, "tcp", 3, Some("lobby.game.com"), None),
            entry("45.10.20.31", 443, "tcp", 2, Some("lobby.game.com"), None),
            entry("45.10.20.30", 8443, "tcp", 1, Some("lobby.game.com"), None),
            entry("104.18.5.5", 443, "tcp", 4, None, Some("Cloudflare")),
        ];
        entries.append(&mut udp);

        let rows = targets(&entries);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].value, "lobby.game.com");
        assert!(rows[0].named && rows[0].tcp);
        assert_eq!((rows[0].addresses, rows[0].count), (2, 6));
        assert_eq!(rows[0].ports, "TCP 443, 8443");
        assert_eq!(rows[1].value, "104.18.5.5");
        assert_eq!(rows[1].cdn.as_deref(), Some("Cloudflare"));
        assert!(!rows[1].named);
        assert_eq!(rows[2].value, "162.249.72.5");
        assert_eq!(rows[2].ports, "UDP 5000-5004 (5)");
        assert!(!rows[2].tcp);
        assert_eq!(rows[2].count, 5);
    }

    #[test]
    fn a_recording_needs_programs() {
        let recorder = FlowRecorder::new(|_, _| {});
        assert!(recorder.start(Vec::new()).is_err());
        assert!(recorder.start(vec!["  ".to_owned()]).is_err());
        let many: Vec<String> = (0..=MAX_APPS).map(|n| format!(r"c:\apps\{n}.exe")).collect();
        assert!(recorder.start(many).is_err());
        // Nothing was started: the status is idle and stopping is a no-op.
        recorder.stop();
        let status = recorder.status();
        assert!(!status.recording && status.entries.is_empty() && status.error.is_none());
    }
}

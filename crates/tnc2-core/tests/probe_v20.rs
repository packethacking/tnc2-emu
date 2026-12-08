//! AX.25 v2.0 behaviour probes for the "Implications of a lost UA" thread
//! on the AX.25 working group list (groups.io ax25, topic 122599601).
//!
//! Each probe powers up a fresh board running either the TAPR TNC-2
//! firmware 1.1.9 or TheNet X1J, plays the far station from a script
//! (hand built AX.25 frames into the radio port), and records every frame
//! the TNC transmits and everything it prints on its console, stamped
//! with emulated time. Nothing here depends on the host's clock, so every
//! run gives the same transcript.
//!
//! The assertions pin down what the two firmwares were seen to do, so a
//! change in the emulator that alters their link layer behaviour fails
//! here. They are records of behaviour, not claims about what is right.
//!
//! Run with evidence written out:
//!
//! ```sh
//! PROBE_V20_OUT=evidence/probe-v20-2026-12-08 cargo test -p tnc2-core --test probe_v20
//! ```

use std::fmt::Write as _;
use tnc2_core::{Board, BoardConfig, NodeConfig};

static TAPR: &[u8] = include_bytes!("../../../rom/TAPR119.256");
static ROM1: &[u8] = include_bytes!("../../../rom/THENET1.X1J");
static ROM2: &[u8] = include_bytes!("../../../rom/THENET2.X1J");

/// The script's own callsign.
const ME: &str = "G9PRB";
/// TAPR's MYCALL, set from its console.
const TAPR_CALL: &str = "G9TAP";
/// TheNet's node callsign and alias, patched into the ROM.
const TN_CALL: &str = "G9TNT-1";
const TN_ALIAS: &str = "TNET";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Fw {
    Tapr,
    TheNet,
}

impl Fw {
    fn dir(self) -> &'static str {
        match self {
            Fw::Tapr => "tapr-1.1.9",
            Fw::TheNet => "thenet-x1j",
        }
    }
}

// ---------------------------------------------------------------- frames

fn enc_addr(call: &str, c_bit: bool, last: bool) -> [u8; 7] {
    let (c, ssid) = match call.split_once('-') {
        Some((c, s)) => (c, s.parse::<u8>().unwrap()),
        None => (call, 0),
    };
    let mut a = [b' ' << 1; 7];
    for (i, ch) in c.bytes().enumerate() {
        a[i] = ch << 1;
    }
    a[6] = 0x60 | (ssid << 1) | if c_bit { 0x80 } else { 0 } | if last { 1 } else { 0 };
    a
}

fn dec_addr(b: &[u8]) -> String {
    let call: String = b[..6].iter().map(|c| (c >> 1) as char).collect::<String>().trim_end().to_string();
    let ssid = (b[6] >> 1) & 0x0f;
    if ssid == 0 { call } else { format!("{call}-{ssid}") }
}

/// A v2.0 frame: command sets the destination C bit, response the source.
/// `body` is everything after the control field (PID and info for an I
/// frame, the info field alone for XID).
fn frame(dst: &str, src: &str, command: bool, ctl: u8, body: &[u8]) -> Vec<u8> {
    let mut f = Vec::new();
    f.extend(enc_addr(dst, command, false));
    f.extend(enc_addr(src, !command, true));
    f.push(ctl);
    f.extend(body);
    f
}

fn pf(p: bool) -> u8 {
    if p { 0x10 } else { 0 }
}
fn c_i(ns: u8, nr: u8, p: bool) -> u8 {
    (nr << 5) | pf(p) | (ns << 1)
}
const RR: u8 = 0x01;
fn c_s(kind: u8, nr: u8, p: bool) -> u8 {
    (nr << 5) | pf(p) | kind
}
const SABM: u8 = 0x2f;
const SABME: u8 = 0x6f;
const DISC: u8 = 0x43;
const DM: u8 = 0x0f;
const UA: u8 = 0x63;
const FRMR: u8 = 0x87;
const XID: u8 = 0xaf;

/// An XID information field as a v2.2 station sends it before connecting
/// with modulo 8: half duplex, REJ and SREJ, 256 octet I fields, window 4,
/// T1 3000 ms, 10 retries.
const XID_INFO: &[u8] = &[
    0x82, 0x80, 0x00, 0x17, // FI, GI, GL = 23
    0x02, 0x02, 0x00, 0x21, // classes of procedures: balanced ABM, half duplex
    0x03, 0x03, 0x86, 0xa8, 0x02, // HDLC optional functions: REJ, SREJ, modulo 8, ...
    0x06, 0x02, 0x08, 0x00, // I field length RX: 2048 bits
    0x08, 0x01, 0x04, // window size RX: 4
    0x09, 0x02, 0x0b, 0xb8, // ack timer: 3000 ms
    0x0a, 0x01, 0x0a, // retries: 10
];

#[derive(Debug, Clone)]
struct Dec {
    dst: String,
    src: String,
    /// Some(true) command, Some(false) response, None old version
    cmd: Option<bool>,
    ctl: u8,
    info: Vec<u8>,
}

impl Dec {
    fn parse(f: &[u8]) -> Option<Dec> {
        let mut i = 0;
        let mut addrs = Vec::new();
        loop {
            if i + 7 > f.len() {
                return None;
            }
            addrs.push(&f[i..i + 7]);
            let last = f[i + 6] & 1 != 0;
            i += 7;
            if last {
                break;
            }
        }
        if addrs.len() < 2 || i >= f.len() {
            return None;
        }
        let (d, s) = (addrs[0][6] & 0x80 != 0, addrs[1][6] & 0x80 != 0);
        let cmd = match (d, s) {
            (true, false) => Some(true),
            (false, true) => Some(false),
            _ => None,
        };
        let ctl = f[i];
        i += 1;
        let has_pid = ctl & 1 == 0 || (ctl & !0x10) == 0x03;
        let info = if has_pid && i < f.len() { f[i + 1..].to_vec() } else { f[i..].to_vec() };
        Some(Dec { dst: dec_addr(addrs[0]), src: dec_addr(addrs[1]), cmd, ctl, info })
    }
    fn is_i(&self) -> bool {
        self.ctl & 1 == 0
    }
    fn is_s(&self) -> bool {
        self.ctl & 3 == 1
    }
    fn u(&self) -> Option<u8> {
        if self.ctl & 3 == 3 { Some(self.ctl & !0x10) } else { None }
    }
    fn p(&self) -> bool {
        self.ctl & 0x10 != 0
    }
    fn ns(&self) -> u8 {
        (self.ctl >> 1) & 7
    }
    fn nr(&self) -> u8 {
        (self.ctl >> 5) & 7
    }
    fn name(&self) -> String {
        let c = self.ctl;
        if self.is_i() {
            format!("I ns={} nr={}", self.ns(), self.nr())
        } else if self.is_s() {
            let k = match c & 0x0f {
                0x01 => "RR",
                0x05 => "RNR",
                0x09 => "REJ",
                0x0d => "SREJ",
                _ => "S?",
            };
            format!("{k} nr={}", self.nr())
        } else {
            match c & !0x10 {
                0x03 => "UI".into(),
                0x2f => "SABM".into(),
                0x6f => "SABME".into(),
                0x43 => "DISC".into(),
                0x0f => "DM".into(),
                0x63 => "UA".into(),
                0x87 => "FRMR".into(),
                0xaf => "XID".into(),
                0xe3 => "TEST".into(),
                _ => format!("U?{c:02x}"),
            }
        }
    }
}

fn printable(b: &[u8]) -> String {
    b.iter()
        .map(|&c| match c {
            b'\r' => "\\r".to_string(),
            b'\n' => "\\n".to_string(),
            0x20..=0x7e => (c as char).to_string(),
            _ => format!("<{c:02x}>"),
        })
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|c| format!("{c:02x}")).collect::<Vec<_>>().join(" ")
}

/// One line for a frame, with the FRMR fields spelt out.
fn describe(f: &[u8]) -> String {
    let Some(d) = Dec::parse(f) else {
        return format!("unparsed {} bytes", f.len());
    };
    let cr = match d.cmd {
        Some(true) => "C",
        Some(false) => "R",
        None => "v1",
    };
    let pfs = if d.p() {
        if d.cmd == Some(true) { " P" } else { " F" }
    } else {
        ""
    };
    let mut s = format!("{}>{} <{} {cr}{pfs}>", d.src, d.dst, d.name());
    if d.u() == Some(FRMR) && d.info.len() == 3 {
        let (b0, b1, b2) = (d.info[0], d.info[1], d.info[2]);
        let rej = Dec { ctl: b0, ..d.clone() };
        let _ = write!(
            s,
            " info={} rejected ctl {b0:02x} ({}) V(S)={} CR={} V(R)={} W={} X={} Y={} Z={}",
            hex(&d.info),
            rej.name(),
            (b1 >> 1) & 7,
            (b1 >> 4) & 1,
            (b1 >> 5) & 7,
            b2 & 1,
            (b2 >> 1) & 1,
            (b2 >> 2) & 1,
            (b2 >> 3) & 1
        );
    } else if d.is_i() || d.u() == Some(0x03) {
        let _ = write!(s, " pid={:02x} len={} \"{}\"", f[f.len() - d.info.len() - 1], d.info.len(), printable(&d.info));
    } else if !d.info.is_empty() {
        let _ = write!(s, " info={}", hex(&d.info));
    }
    s
}

// --------------------------------------------------------------- harness

struct Peer {
    vr: u8,
    need_ack: bool,
    poll: bool,
    last_rx_ms: u64,
}

struct H {
    fw: Fw,
    name: String,
    b: Board,
    con: Vec<u8>,
    con_pending: Vec<u8>,
    con_pending_at: String,
    typed: Vec<u8>,
    log: String,
    /// Frames the TNC sent: (ms, bytes).
    rx: Vec<(u64, Vec<u8>)>,
    /// The TNC's address as seen in its frames to us (TheNet's downlinks
    /// come from its callsign with the SSID inverted).
    tnc: String,
    peer: Option<Peer>,
    notes: Vec<String>,
}

impl H {
    fn new(fw: Fw, name: &str) -> H {
        let b = match fw {
            Fw::Tapr => Board::from_rom(TAPR, TAPR, &NodeConfig::default(), &BoardConfig::default()).unwrap(),
            Fw::TheNet => {
                let node = NodeConfig { call: Some(TN_CALL), alias: Some(TN_ALIAS), pokes: &[] };
                Board::from_rom(ROM1, ROM2, &node, &BoardConfig::default()).unwrap()
            }
        };
        let tnc = match fw {
            Fw::Tapr => TAPR_CALL,
            Fw::TheNet => TN_CALL,
        };
        let mut h = H {
            fw,
            name: name.into(),
            b,
            con: Vec::new(),
            con_pending: Vec::new(),
            con_pending_at: String::new(),
            typed: Vec::new(),
            log: String::new(),
            rx: Vec::new(),
            tnc: tnc.into(),
            peer: None,
            notes: Vec::new(),
        };
        h.setup();
        h
    }

    fn ms(&self) -> u64 {
        self.b.cycles() * 1000 / self.b.clock_hz()
    }

    fn stamp(&self) -> String {
        let t = self.ms();
        format!("{:5}.{:03}", t / 1000, t % 1000)
    }

    /// Console output goes in the timeline a line at a time, stamped when
    /// its first byte arrived (console.txt has the bytes as they came).
    fn flush_con(&mut self) {
        if !self.con_pending.is_empty() {
            let line = format!("{} CON< \"{}\"\n", self.con_pending_at, printable(&self.con_pending));
            self.log.push_str(&line);
            self.con_pending.clear();
        }
    }

    fn note(&mut self, s: &str) {
        self.flush_con();
        let line = format!("{} ---- {s}\n", self.stamp());
        self.log.push_str(&line);
    }

    /// 10 ms of emulated time, then collect what came out.
    fn step(&mut self) {
        if !self.typed.is_empty() {
            let n = self.b.push_console(&self.typed);
            self.typed.drain(..n);
        }
        self.b.run(self.b.clock_hz() / 100);
        let now = self.ms();
        while let Some(f) = self.b.pop_radio_frame() {
            self.flush_con();
            let line = format!("{} TNC> {}\n{:>9}       {}\n", self.stamp(), describe(&f), "", hex(&f));
            self.log.push_str(&line);
            self.on_frame(&f, now);
            self.rx.push((now, f));
        }
        let mut buf = [0u8; 512];
        let mut chunk = Vec::new();
        loop {
            let n = self.b.read_console(&mut buf);
            if n == 0 {
                break;
            }
            chunk.extend_from_slice(&buf[..n]);
        }
        if !chunk.is_empty() {
            if self.con_pending.is_empty() {
                self.con_pending_at = self.stamp();
            }
            self.con_pending.extend(&chunk);
            self.con.extend(chunk);
            if self.con_pending.ends_with(b"\n") {
                self.flush_con();
            }
        }
        self.peer_act(now);
    }

    fn on_frame(&mut self, f: &[u8], now: u64) {
        let Some(d) = Dec::parse(f) else { return };
        if d.dst != ME {
            return;
        }
        self.tnc = d.src.clone();
        let Some(p) = self.peer.as_mut() else { return };
        p.last_rx_ms = now;
        if d.is_i() {
            if d.ns() == p.vr {
                p.vr = (p.vr + 1) & 7;
            }
            p.need_ack = true;
            if d.p() {
                p.poll = true;
            }
        } else if d.is_s() {
            if d.cmd == Some(true) && d.p() {
                p.poll = true;
            }
        } else if d.u() == Some(SABM) || d.u() == Some(DISC) {
            if d.u() == Some(SABM) {
                p.vr = 0;
            } else {
                self.peer = None;
            }
            let fr = frame(&d.src, ME, false, UA | pf(d.p()), &[]);
            self.send_raw(fr, "auto peer");
        }
    }

    /// The well behaved far end, once switched on: acknowledges in order
    /// I frames with RR after 300 ms, answers polls at once.
    fn peer_act(&mut self, now: u64) {
        let Some(p) = self.peer.as_mut() else { return };
        let send = if p.poll {
            Some(true)
        } else if p.need_ack && now >= p.last_rx_ms + 300 {
            Some(false)
        } else {
            None
        };
        if let Some(fbit) = send {
            p.poll = false;
            p.need_ack = false;
            let ctl = c_s(RR, p.vr, fbit);
            let fr = frame(&self.tnc.clone(), ME, false, ctl, &[]);
            self.send_raw(fr, "auto peer");
        }
    }

    fn peer_on(&mut self, vr: u8) {
        self.note(&format!("script now acts as a well behaved peer (acks I frames, answers polls), its V(R)={vr}"));
        self.peer = Some(Peer { vr, need_ack: false, poll: false, last_rx_ms: 0 });
    }

    fn send_raw(&mut self, f: Vec<u8>, why: &str) {
        self.flush_con();
        let tag = if why.is_empty() { String::new() } else { format!("  [{why}]") };
        let line = format!("{} PRB> {}{tag}\n{:>9}       {}\n", self.stamp(), describe(&f), "", hex(&f));
        self.log.push_str(&line);
        assert!(self.b.push_radio_frame(&f), "radio queue full");
    }

    /// Send a frame from the script to the TNC.
    fn send(&mut self, command: bool, ctl: u8, body: &[u8]) {
        let f = frame(&self.tnc.clone(), ME, command, ctl, body);
        self.send_raw(f, "");
    }

    fn send_i(&mut self, ns: u8, nr: u8, p: bool, text: &str) {
        let mut body = vec![0xf0];
        body.extend(text.as_bytes());
        self.send(true, c_i(ns, nr, p), &body);
    }

    fn type_(&mut self, s: &str) {
        self.flush_con();
        let line = format!("{} KEY> \"{}\"\n", self.stamp(), printable(s.as_bytes()));
        self.log.push_str(&line);
        self.typed.extend_from_slice(s.as_bytes());
    }

    fn run_for(&mut self, secs: f64) {
        let steps = (secs * 100.0).round() as u64;
        for _ in 0..steps {
            self.step();
        }
    }

    /// Run until a frame from the TNC to us matches, at most `secs`.
    fn wait_frame(&mut self, secs: f64, what: impl Fn(&Dec) -> bool) -> Option<Dec> {
        let from = self.rx.len();
        for _ in 0..(secs * 100.0) as u64 {
            self.step();
            for (_, f) in &self.rx[from..] {
                if let Some(d) = Dec::parse(f)
                    && d.dst == ME
                    && what(&d)
                {
                    return Some(d);
                }
            }
        }
        None
    }

    fn wait_con(&mut self, secs: f64, want: &str) -> bool {
        let from = self.con.len();
        self.wait_con_from(from, secs, want)
    }

    /// As `wait_con`, counting console output from `from` on.
    fn wait_con_from(&mut self, from: usize, secs: f64, want: &str) -> bool {
        if String::from_utf8_lossy(&self.con[from..]).contains(want) {
            return true;
        }
        for _ in 0..(secs * 100.0) as u64 {
            self.step();
            if String::from_utf8_lossy(&self.con[from..]).contains(want) {
                return true;
            }
        }
        false
    }

    /// Run until the TNC has sent nothing to us for `quiet` seconds, at
    /// most `max` seconds.
    fn run_until_quiet(&mut self, quiet: f64, max: f64) {
        let start = self.ms();
        loop {
            self.step();
            let now = self.ms();
            let last = self.to_me_since(0).last().map(|(t, _)| *t).unwrap_or(start).max(start);
            if now - last >= (quiet * 1000.0) as u64 || now - start >= (max * 1000.0) as u64 {
                break;
            }
        }
    }

    /// Frames to us from index `from` of `rx`.
    fn to_me_since(&self, from: usize) -> Vec<(u64, Dec)> {
        self.rx[from..]
            .iter()
            .filter_map(|(t, f)| Dec::parse(f).map(|d| (*t, d)))
            .filter(|(_, d)| d.dst == ME)
            .collect()
    }

    fn console_since(&self, from: usize) -> String {
        String::from_utf8_lossy(&self.con[from..]).into_owned()
    }

    fn setup(&mut self) {
        match self.fw {
            Fw::Tapr => {
                assert!(self.wait_con(10.0, "cmd:"), "TAPR did not sign on");
                self.type_(&format!("MYCALL {TAPR_CALL}\r"));
                assert!(self.wait_con(5.0, "cmd:"));
                self.type_("DISPLAY LINK\r");
                assert!(self.wait_con(5.0, "cmd:"));
                self.type_("DISPLAY TIMING\r");
                assert!(self.wait_con(5.0, "cmd:"));
                self.type_("AX25L2V2\r");
                assert!(self.wait_con(5.0, "cmd:"));
            }
            Fw::TheNet => {
                self.run_for(1.0);
                self.type_("\x1b");
                assert!(self.wait_con(10.0, "* "), "TheNet console did not answer ESC");
                self.type_("C\r");
                assert!(self.wait_con(10.0, "CONNECTED to"), "TheNet console did not connect");
                self.run_for(0.5);
                self.type_("PARMS\r");
                self.run_for(2.0);
            }
        }
        self.note("setup done");
    }

    /// The script connects to the TNC (SABM P=1, waits for UA).
    fn script_connects(&mut self) {
        let cfrom = self.con.len();
        self.send(true, SABM | 0x10, &[]);
        let ua = self.wait_frame(5.0, |d| d.u() == Some(UA));
        assert!(ua.is_some(), "no UA to SABM");
        match self.fw {
            Fw::Tapr => assert!(self.wait_con_from(cfrom, 3.0, "*** CONNECTED to G9PRB")),
            Fw::TheNet => self.run_for(1.0),
        }
    }

    /// Make the TNC connect out to us; returns at its first SABM.
    fn tnc_connects_out(&mut self) {
        match self.fw {
            Fw::Tapr => self.type_(&format!("CONNECT {ME}\r")),
            Fw::TheNet => self.type_(&format!("C {ME}\r")),
        }
        let s = self.wait_frame(10.0, |d| d.u() == Some(SABM));
        assert!(s.is_some(), "TNC did not send SABM");
    }

    /// Ask for the TNC's V(R) with RR P=1; returns N(R) of its answer.
    fn read_vr(&mut self, nr: u8) -> Option<u8> {
        self.send(true, c_s(RR, nr, true), &[]);
        self.wait_frame(5.0, |d| d.is_s() && d.cmd == Some(false) && d.p()).map(|d| d.nr())
    }

    /// Ask the TNC's console for the link state: TAPR prints it for a
    /// bare CONNECT, TheNet lists its level 2 links with LINKS (call, call,
    /// state, port, retry count; the state numbers are not documented).
    fn link_state(&mut self) {
        self.note("console: what state does the TNC think the link is in?");
        match self.fw {
            Fw::Tapr => {
                self.type_("\x03");
                self.wait_con(3.0, "cmd:");
                self.type_("CONNECT\r");
                self.wait_con(3.0, "cmd:");
            }
            Fw::TheNet => {
                self.type_("LINKS\r");
                self.wait_con(3.0, "Links:");
                self.run_for(1.0);
            }
        }
    }

    fn finish(&mut self) {
        self.flush_con();
        let Ok(out) = std::env::var("PROBE_V20_OUT") else { return };
        // cargo runs tests from the crate directory
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dir = root.join(out).join(self.fw.dir()).join(&self.name);
        std::fs::create_dir_all(&dir).unwrap();
        let mut head = format!(
            "probe {} on {}\nscript callsign {ME}; TNC callsign {}\n\
             times are emulated seconds since power on. TNC> a frame the TNC sent, stamped when it had\n\
             finished on air (1200 bit/s, after its TXDELAY and channel access); PRB> a frame the script\n\
             sent, stamped when handed to the radio (it then takes its own air time to arrive); KEY> typed\n\
             on the TNC's console; CON< console output, a line at a time (console.txt has the raw bytes)\n",
            self.name,
            self.fw.dir(),
            match self.fw {
                Fw::Tapr => TAPR_CALL.to_string(),
                Fw::TheNet => format!("{TN_CALL} ({TN_ALIAS})"),
            }
        );
        for n in &self.notes {
            head.push_str(&format!("note: {n}\n"));
        }
        head.push('\n');
        std::fs::write(dir.join("timeline.txt"), head + &self.log).unwrap();
        std::fs::write(dir.join("console.txt"), &self.con).unwrap();
    }
}

impl Drop for H {
    fn drop(&mut self) {
        self.finish();
    }
}

fn both(f: impl Fn(Fw)) {
    f(Fw::Tapr);
    f(Fw::TheNet);
}

/// Frames to us since `from`, as "name C/R P/F" strings.
fn kinds(h: &H, from: usize) -> Vec<String> {
    h.to_me_since(from)
        .iter()
        .map(|(_, d)| {
            let cr = if d.cmd == Some(true) { "C" } else { "R" };
            let pfs = if d.p() { if d.cmd == Some(true) { " P" } else { " F" } } else { "" };
            format!("{} {cr}{pfs}", d.name())
        })
        .collect()
}

/// The info fields of the I frames the TNC sent us since `from`, with N(S).
fn i_texts(h: &H, from: usize) -> Vec<(u8, String)> {
    h.to_me_since(from)
        .iter()
        .filter(|(_, d)| d.is_i())
        .map(|(_, d)| (d.ns(), String::from_utf8_lossy(&d.info).into_owned()))
        .collect()
}

fn count(v: &[String], what: &str) -> usize {
    v.iter().filter(|k| k.starts_with(what)).count()
}

// ---------------------------------------------------------------- probes

/// Q1: SABME to an idle station, with and without P.
#[test]
fn q1_sabme_idle() {
    both(|fw| {
        for p in [true, false] {
            let mut h = H::new(fw, if p { "q1-sabme-p1" } else { "q1-sabme-p0" });
            let from = h.rx.len();
            h.send(true, SABME | pf(p), &[]);
            h.run_for(15.0);
            h.link_state();
            let k = kinds(&h, from);
            match (fw, p) {
                (Fw::Tapr, true) => assert_eq!(k, ["DM R F"]),
                _ => assert!(k.is_empty(), "{k:?}"),
            }
        }
    });
}

/// Q2: XID command to an idle and to a connected station.
#[test]
fn q2_xid() {
    both(|fw| {
        for p in [true, false] {
            let mut h = H::new(fw, &format!("q2-xid-idle-p{}", p as u8));
            let from = h.rx.len();
            h.send(true, XID | pf(p), XID_INFO);
            h.run_for(15.0);
            h.link_state();
            let k = kinds(&h, from);
            match (fw, p) {
                (Fw::Tapr, true) => {
                    assert_eq!(k, ["DM R F"]);
                    // the DM carries the XID's information field back
                    assert_eq!(h.to_me_since(from)[0].1.info, XID_INFO);
                }
                _ => assert!(k.is_empty(), "{k:?}"),
            }
        }
        for p in [true, false] {
            let mut h = H::new(fw, &format!("q2-xid-connected-p{}", p as u8));
            h.script_connects();
            let from = h.rx.len();
            h.send(true, XID | pf(p), XID_INFO);
            h.run_for(15.0);
            h.note("is the link still up? poll it");
            let vr = h.read_vr(0);
            h.run_until_quiet(20.0, 120.0);
            h.link_state();
            let k = kinds(&h, from);
            let con = h.console_since(0);
            match fw {
                Fw::Tapr => {
                    assert_eq!(k[..2], ["RR nr=0 C P", "REJ nr=0 R F"]);
                    assert_eq!(count(&k, "FRMR"), 0);
                    assert_eq!(vr, Some(0));
                    assert!(con.contains("Link state is: CONNECTED to G9PRB"));
                }
                Fw::TheNet => {
                    let d = &h.to_me_since(from)[0].1;
                    assert_eq!(d.u(), Some(FRMR));
                    assert_eq!(d.p(), p);
                    assert_eq!(d.info, [XID | pf(p), 0x00, 0x03], "W and X set");
                    assert_eq!(vr, None, "the poll gets FRMR, not RR");
                    assert_eq!(count(&k, "SABM"), 0);
                    assert!(con.ends_with("Links:\r\n"), "link gone");
                }
            }
        }
    });
}

/// Q3: the TNC connects out; the script never sends UA but sends an I
/// frame, an RR or an I frame with P=1 instead, then answers the TNC's
/// next SABM with UA. "none" is the baseline: no answer at all.
#[test]
fn q3_lost_ua_connecting() {
    both(|fw| {
        for v in ["none", "i", "rr", "i-p1"] {
            let mut h = H::new(fw, &format!("q3-lost-ua-connecting-{v}"));
            h.tnc_connects_out();
            let (from, cfrom) = (h.rx.len() - 1, h.con.len());
            if v == "none" {
                h.run_until_quiet(30.0, 300.0);
                let k = kinds(&h, from);
                assert_eq!(k, vec!["SABM C P"; 10]);
                // indicative only: T1 plus channel access, loose bounds
                let t: Vec<u64> = h.to_me_since(from).iter().map(|(t, _)| *t).collect();
                let (lo, hi) = if fw == Fw::Tapr { (2900, 7000) } else { (5500, 11000) };
                assert!(t.windows(2).all(|w| (lo..hi).contains(&(w[1] - w[0]))), "{t:?}");
                let con = h.console_since(cfrom);
                match fw {
                    Fw::Tapr => assert!(con.contains("*** retry count exceeded\r\n*** DISCONNECTED")),
                    Fw::TheNet => assert!(con.contains("Failure with G9PRB")),
                }
                continue;
            }
            h.run_for(0.3);
            match v {
                "i" => h.send_i(0, 0, false, "hello from G9PRB\r"),
                "rr" => h.send(false, c_s(RR, 0, false), &[]),
                _ => h.send_i(0, 0, true, "hello from G9PRB\r"),
            }
            h.note("script waits for the TNC's next SABM, then answers it with UA");
            let next = h.wait_frame(40.0, |d| d.u() == Some(SABM));
            if let Some(d) = &next {
                h.send(false, UA | pf(d.p()), &[]);
            }
            h.run_for(3.0);
            h.note("read the TNC's V(R)");
            let vr = h.read_vr(0);
            h.run_for(1.0);
            h.note("does data reach the TNC's user now?");
            h.send_i(0, 0, false, "second line\r");
            h.peer_on(0);
            h.run_for(4.0);
            if fw == Fw::Tapr {
                h.link_state();
            }
            let k = kinds(&h, from);
            assert_eq!(k[..2], ["SABM C P", "SABM C P"], "nothing but a second SABM after the script's frame");
            assert!(next.is_some());
            assert_eq!(vr, Some(0));
            let con = h.console_since(cfrom);
            assert!(!con.contains("hello"), "the early I frame's data never reaches the user");
            assert!(con.contains("second line"));
            match fw {
                Fw::Tapr => assert_eq!(con.matches("*** CONNECTED to G9PRB").count(), 1),
                Fw::TheNet => assert_eq!(con.matches("Connected to G9PRB").count(), 1),
            }
        }
    });
}

/// Q4: the script connects, ignores the UA and sends SABM again; with
/// and without data from the TNC in between.
#[test]
fn q4_lost_ua_answering() {
    both(|fw| {
        let mut h = H::new(fw, "q4-lost-ua-answering-nodata");
        let (from, cfrom) = (h.rx.len(), h.con.len());
        h.send(true, SABM | 0x10, &[]);
        h.wait_frame(5.0, |d| d.u() == Some(UA)).expect("UA");
        h.note("script ignores the UA");
        h.run_for(5.0);
        h.send(true, SABM | 0x10, &[]);
        h.wait_frame(5.0, |d| d.u() == Some(UA));
        h.run_for(5.0);
        h.note("read the TNC's V(R)");
        let vr = h.read_vr(0);
        h.run_for(3.0);
        h.link_state();
        assert_eq!(kinds(&h, from), ["UA R F", "UA R F", "RR nr=0 R F"]);
        assert_eq!(vr, Some(0));
        let con = h.console_since(cfrom);
        match fw {
            Fw::Tapr => {
                assert_eq!(con.matches("*** CONNECTED to G9PRB").count(), 1);
                assert!(con.contains("Link state is: CONNECTED to G9PRB"));
            }
            Fw::TheNet => assert!(con.contains("G9TNT-1 G9PRB  4 0 0")),
        }

        let mut h = H::new(fw, "q4-lost-ua-answering-data");
        let (from, cfrom) = (h.rx.len(), h.con.len());
        h.send(true, SABM | 0x10, &[]);
        h.wait_frame(5.0, |d| d.u() == Some(UA)).expect("UA");
        h.note("script ignores the UA");
        match fw {
            Fw::Tapr => {
                assert!(h.wait_con_from(cfrom, 3.0, "*** CONNECTED"));
                h.type_("line one\r");
                h.type_("line two\r");
            }
            Fw::TheNet => {
                h.notes.push(
                    "TheNet sends nothing of its own after a connect (see q4-lost-ua-answering-nodata), \
                     so the script sends a command (I frame) to get data out of it. That tells the node \
                     the UA arrived, so this is the SABM-mid-connection case (Q5) rather than a lost UA"
                        .into(),
                );
                h.send_i(0, 0, false, "?\r");
            }
        }
        h.wait_frame(10.0, |d| d.is_i()).expect("I frame from TNC");
        h.run_for(1.0);
        let mark = h.rx.len();
        h.note("data unacknowledged; script sends SABM again");
        h.send(true, SABM | 0x10, &[]);
        h.peer_on(0);
        h.run_until_quiet(15.0, 120.0);
        h.link_state();
        let before = i_texts(&h, from).len() - i_texts(&h, mark).len();
        let after = i_texts(&h, mark);
        assert_eq!(kinds(&h, mark)[0], "UA R F");
        assert_eq!(after[..before], i_texts(&h, from)[..before], "same data again, from N(S)=0");
        let con = h.console_since(cfrom);
        if fw == Fw::Tapr {
            assert_eq!(con.matches("*** CONNECTED to G9PRB").count(), 1);
            assert_eq!(after.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(), ["line one\r", "line two\r"]);
        }
    });
}

/// Q5: SABM with unacknowledged I frames in flight and more queued
/// behind them. "one-in-flight": SABM a second after the TNC's first I
/// frame; "window-in-flight": the script acknowledges the first I frame,
/// lets the TNC send more, and sends SABM with those unacknowledged.
#[test]
fn q5_sabm_with_data_in_flight() {
    both(|fw| {
        for v in ["one-in-flight", "window-in-flight"] {
            let mut h = H::new(fw, &format!("q5-sabm-{v}"));
            h.script_connects();
            let (from, cfrom) = (h.rx.len(), h.con.len());
            match fw {
                Fw::Tapr => {
                    for i in 1..=6 {
                        h.type_(&format!("message {i}\r"));
                    }
                }
                Fw::TheNet => {
                    for (i, c) in ["INFO\r", "USERS\r", "ROUTES\r", "NODES\r"].iter().enumerate() {
                        h.send_i(i as u8, 0, false, c);
                    }
                }
            }
            h.wait_frame(10.0, |d| d.is_i()).expect("I frame from TNC");
            if v == "window-in-flight" {
                h.run_for(0.3);
                h.note("script acknowledges the first I frame only");
                h.send(false, c_s(RR, 1, false), &[]);
                let mark = h.rx.len();
                for _ in 0..1000 {
                    h.step();
                    let got = h.to_me_since(mark);
                    if got.iter().filter(|(_, d)| d.is_i()).count() >= 3 || got.iter().any(|(_, d)| d.is_s() && d.p()) {
                        break;
                    }
                }
                h.run_for(0.2);
            } else {
                h.run_for(1.0);
            }
            let mark = h.rx.len();
            h.note("TNC's I frames unacknowledged; script sends SABM");
            h.send(true, SABM | 0x10, &[]);
            h.peer_on(0);
            h.run_until_quiet(20.0, 180.0);
            h.link_state();
            let before = i_texts(&h, from);
            let after = i_texts(&h, mark);
            let unacked: Vec<String> = before[..before.len() - after.len()]
                .iter()
                .filter(|(ns, _)| v == "one-in-flight" || *ns >= 1)
                .map(|(_, t)| t.clone())
                .collect();
            assert_eq!(kinds(&h, mark)[0], "UA R F");
            let resent: Vec<String> = after.iter().map(|(_, t)| t.clone()).collect();
            assert_eq!(resent[..unacked.len()], unacked[..], "unacknowledged data sent again after the reset");
            assert!(after.iter().enumerate().all(|(i, (ns, _))| *ns as usize == i % 8), "renumbered from 0");
            let con = h.console_since(cfrom);
            match fw {
                Fw::Tapr => {
                    let all: Vec<String> = (if v == "one-in-flight" { 1 } else { 2 }..=6).map(|i| format!("message {i}\r")).collect();
                    assert_eq!(resent, all);
                    assert!(con.contains("Link state is: CONNECTED to G9PRB"));
                    assert!(!con.contains("***"), "nothing reported to the user: {con:?}");
                }
                Fw::TheNet => assert!(con.contains("G9TNT-1 G9PRB  4 0 0")),
            }
        }
    });
}

/// Q6: sequence errors on a connected link, then silence from the script.
#[test]
fn q6_sequence_errors() {
    both(|fw| {
        for v in ["nr-in-i", "nr-in-rr", "nr-in-rr-poll", "ns-out-of-window", "nr-beyond-vs-with-data"] {
            let mut h = H::new(fw, &format!("q6-{v}"));
            h.script_connects();
            let (from, cfrom) = (h.rx.len(), h.con.len());
            match v {
                "nr-in-i" => h.send_i(0, 5, false, "x\r"),
                "nr-in-rr" => h.send(false, c_s(RR, 5, false), &[]),
                "nr-in-rr-poll" => h.send(true, c_s(RR, 5, true), &[]),
                "ns-out-of-window" => h.send_i(4, 0, false, "y\r"),
                _ => {
                    match fw {
                        Fw::Tapr => {
                            h.type_("one\r");
                            h.type_("two\r");
                        }
                        Fw::TheNet => h.send_i(0, 0, false, "?\r"),
                    }
                    h.wait_frame(10.0, |d| d.is_i()).expect("I frame");
                    h.run_for(1.0);
                    let vs = h.to_me_since(from).iter().filter(|(_, d)| d.is_i()).map(|(_, d)| d.ns() + 1).max().unwrap();
                    h.note(&format!("TNC has sent N(S) 0 to {}; script sends RR with N(R)={}", vs - 1, (vs + 2) & 7));
                    let ctl = c_s(RR, (vs + 2) & 7, false);
                    h.send(false, ctl, &[]);
                }
            }
            h.note("script now stays silent");
            if fw == Fw::Tapr && v.starts_with("nr-in-") {
                // longer than T3 (CHECK 12 = 120 s), with a line typed half
                // way: does anything ever go out?
                h.run_for(200.0);
                h.type_("still there?\r");
                h.run_for(200.0);
            } else {
                h.run_until_quiet(40.0, 400.0);
            }
            h.note("script polls: is the link still up?");
            let vr = h.read_vr(0);
            h.run_for(5.0);
            h.link_state();
            if fw == Fw::Tapr {
                h.note("console: the user disconnects");
                h.type_("DISCONNECT\r");
                h.run_for(30.0);
            }
            let k = kinds(&h, from);
            let con = h.console_since(cfrom);
            match (fw, v) {
                (Fw::Tapr, "nr-in-i" | "nr-in-rr" | "nr-in-rr-poll") => {
                    // FRMR state entered, but no FRMR (or anything) sent, polls unanswered
                    assert!(k.is_empty(), "{k:?}");
                    assert_eq!(vr, None);
                    assert!(con.contains("Link state is: FRMR in progress"));
                    assert!(!con.contains("x\r"));
                    assert!(con.contains("*** retry count exceeded"));
                }
                (Fw::Tapr, "ns-out-of-window") | (Fw::TheNet, "ns-out-of-window") => {
                    assert_eq!(k[0], "REJ nr=0 R");
                    assert_eq!(vr, Some(0));
                }
                (Fw::Tapr, _) => {
                    let frmrs: Vec<_> = h.to_me_since(from).into_iter().filter(|(_, d)| d.u() == Some(FRMR)).collect();
                    assert_eq!(frmrs.len(), 11);
                    assert!(frmrs.iter().all(|(_, d)| d.info == [0x61, 0x14, 0x08]));
                    assert_eq!(count(&k, "SABM"), 0);
                    assert_eq!(con.matches("FRMR sent:611408").count(), 11);
                    assert!(con.contains("*** retry count exceeded\r\n*** DISCONNECTED"));
                    // the unacknowledged and the unsent line go out as UI
                    let ui: Vec<String> = h.rx[from..]
                        .iter()
                        .filter_map(|(_, f)| Dec::parse(f))
                        .filter(|d| d.dst == "CQ" && d.u() == Some(0x03))
                        .map(|d| String::from_utf8_lossy(&d.info).into_owned())
                        .collect();
                    assert_eq!(ui, ["one\r", "two\r"]);
                    assert_eq!(k.last().unwrap(), "DM R F");
                }
                (Fw::TheNet, "nr-in-i") => {
                    // the I frame is taken (the node answers the command)
                    let t = i_texts(&h, from);
                    assert!(t[0].1.contains("Invalid Command"));
                    assert_eq!(count(&k, "FRMR"), 0);
                    assert_eq!(count(&k, "RR nr=1 C P"), 9);
                    assert_eq!(count(&k, "SABM"), 0);
                    assert_eq!(vr, None);
                    assert_eq!(k.last().unwrap(), "DM R F");
                }
                (Fw::TheNet, "nr-in-rr") => assert_eq!(k, ["RR nr=0 R F"]),
                (Fw::TheNet, "nr-in-rr-poll") => assert_eq!(k, ["RR nr=0 R F", "RR nr=0 R F"]),
                (Fw::TheNet, _) => {
                    let frmrs: Vec<_> = h.to_me_since(from).into_iter().filter(|(_, d)| d.u() == Some(FRMR)).collect();
                    assert_eq!(frmrs.len(), 8);
                    assert!(frmrs.iter().all(|(_, d)| d.info == [0x61, 0x32, 0x08]));
                    assert_eq!(count(&k, "SABM"), 0);
                    assert_eq!(k.last().unwrap(), "DM R F");
                }
            }
        }
    });
}

/// Q7: DM while connected, DISC while the TNC awaits UA, I and RR frames
/// in the disconnected state.
#[test]
fn q7_misc() {
    both(|fw| {
        let mut h = H::new(fw, "q7-dm-while-connected");
        h.script_connects();
        let (from, cfrom) = (h.rx.len(), h.con.len());
        h.send(false, DM, &[]);
        h.run_until_quiet(15.0, 120.0);
        h.note("script polls: is the link still up?");
        h.read_vr(0);
        h.run_for(5.0);
        h.link_state();
        assert_eq!(kinds(&h, from), ["DM R F"]);
        let con = h.console_since(cfrom);
        match fw {
            Fw::Tapr => assert!(con.starts_with("*** DISCONNECTED")),
            Fw::TheNet => assert!(con.ends_with("Links:\r\n")),
        }

        let mut h = H::new(fw, "q7-disc-while-awaiting-ua");
        h.tnc_connects_out();
        let (from, cfrom) = (h.rx.len() - 1, h.con.len());
        h.run_for(0.3);
        h.send(true, DISC | 0x10, &[]);
        h.run_until_quiet(30.0, 300.0);
        assert_eq!(kinds(&h, from), ["SABM C P", "DM R F"]);
        let con = h.console_since(cfrom);
        match fw {
            Fw::Tapr => assert!(con.contains("*** G9PRB busy\r\n*** DISCONNECTED")),
            Fw::TheNet => assert!(con.contains("Busy from G9PRB")),
        }

        let mut h = H::new(fw, "q7-frames-while-disconnected");
        let from = h.rx.len();
        h.send_i(0, 0, false, "z\r");
        h.run_for(5.0);
        h.send_i(0, 0, true, "z\r");
        h.run_for(5.0);
        h.send(true, c_s(RR, 0, true), &[]);
        h.run_for(5.0);
        h.send(true, DISC | 0x10, &[]);
        h.run_for(5.0);
        assert_eq!(kinds(&h, from), ["DM R F", "DM R F", "DM R F"]);
        let first = &h.to_me_since(from)[0].1;
        match fw {
            // the DM answering the I frame carries its PID and info field
            Fw::Tapr => assert_eq!(first.info, [0xf0, b'z', b'\r']),
            Fw::TheNet => assert!(first.info.is_empty()),
        }
    });
}

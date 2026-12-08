//! The TAPR TNC-2 firmware, release 1.1.9, on the same board as TheNet:
//! it signs on, takes commands, and makes an AX.25 connection over the air
//! to a TheNet node on a second board.
//!
//! Everything runs on the emulated clock; the radio between the two
//! boards is a queue of frames moved every 10 ms.

use tnc2_core::{Board, BoardConfig, NodeConfig, ax25};

static TAPR: &[u8] = include_bytes!("../../../rom/TAPR119.256");
static ROM1: &[u8] = include_bytes!("../../../rom/THENET1.X1J");
static ROM2: &[u8] = include_bytes!("../../../rom/THENET2.X1J");

/// The TAPR image is a 27256: the same 32 KB in both halves.
fn tapr() -> Board {
    Board::from_rom(TAPR, TAPR, &NodeConfig::default(), &BoardConfig::default()).unwrap()
}

fn thenet() -> Board {
    let node = NodeConfig { call: Some("N0CALL-7"), alias: Some("TEST"), pokes: &[] };
    Board::from_rom(ROM1, ROM2, &node, &BoardConfig::default()).unwrap()
}

fn console(b: &mut Board, out: &mut String) {
    let mut buf = [0u8; 256];
    loop {
        let n = b.read_console(&mut buf);
        if n == 0 {
            break;
        }
        out.extend(buf[..n].iter().map(|&c| c as char));
    }
}

/// Run until the console shows `want` after `from`, at most `secs`
/// emulated seconds. Returns the console text from `from` on.
fn run_until(b: &mut Board, out: &mut String, from: usize, want: &str, secs: u64) -> String {
    for _ in 0..secs * 100 {
        b.run(b.clock_hz() / 100);
        console(b, out);
        if out[from..].contains(want) {
            return out[from..].to_string();
        }
    }
    panic!("did not see {want:?}; got {:?}", &out[from..]);
}

/// Type a line and wait for the next prompt.
fn command(b: &mut Board, out: &mut String, line: &str) -> String {
    let from = out.len();
    assert_eq!(b.push_console(line.as_bytes()), line.len());
    assert_eq!(b.push_console(b"\r"), 1);
    run_until(b, out, from, "cmd:", 5)
}

#[test]
fn signs_on_and_takes_commands() {
    let mut b = tapr();
    let mut out = String::new();
    let sign_on = run_until(&mut b, &mut out, 0, "cmd:", 5);
    assert!(sign_on.contains("bbRAM loaded with defaults"), "{sign_on:?}");
    assert!(sign_on.contains("Tucson Amateur Packet Radio TNC-2"), "{sign_on:?}");
    assert!(sign_on.contains("AX.25 Level 2 Version 2.0"), "{sign_on:?}");
    assert!(sign_on.contains("Release 1.1.9 12/26/94 - 32K RAM"), "{sign_on:?}");
    assert!(sign_on.contains("Checksum $2D"), "{sign_on:?}");

    let r = command(&mut b, &mut out, "MYCALL N0TAP-1");
    assert!(r.contains("MYCALL   was NOCALL"), "{r:?}");
    let r = command(&mut b, &mut out, "DISPLAY");
    assert!(r.contains("MYCALL   N0TAP-1"), "{r:?}");
    assert!(r.contains("AX25L2V2 ON"), "{r:?}");
    assert!(r.contains("Link state is: DISCONNECTED"), "{r:?}");
    let r = command(&mut b, &mut out, "TXDELAY");
    assert!(r.contains("TXDELAY  33"), "{r:?}");
}

/// The settings live in the battery backed RAM: a second power on with
/// the same RAM keeps MYCALL and does not reload the defaults.
#[test]
fn keeps_settings_across_power_cycles() {
    let mut b = tapr();
    let mut out = String::new();
    run_until(&mut b, &mut out, 0, "cmd:", 5);
    command(&mut b, &mut out, "MYCALL N0TAP-1");
    let ram = *b.ram();

    let mut b = tapr();
    b.load_ram(&ram);
    let mut out = String::new();
    let sign_on = run_until(&mut b, &mut out, 0, "cmd:", 5);
    assert!(!sign_on.contains("bbRAM loaded with defaults"), "{sign_on:?}");
    let r = command(&mut b, &mut out, "MYCALL");
    assert!(r.contains("MYCALL   N0TAP-1"), "{r:?}");
}

/// TAPR connects to a TheNet node over the radio, gets the node's answer
/// to a command, and disconnects.
#[test]
fn connects_to_thenet_over_the_air() {
    let mut t = tapr();
    let mut n = thenet();
    let (mut tout, mut nout) = (String::new(), String::new());
    let mut air = Vec::new();
    let mut step = |t: &mut Board, n: &mut Board, tout: &mut String, nout: &mut String| {
        t.run(t.clock_hz() / 100);
        n.run(n.clock_hz() / 100);
        while let Some(f) = t.pop_radio_frame() {
            air.push(format!("TAPR    {}", ax25::describe(&f)));
            eprintln!("{}", air.last().unwrap());
            assert!(n.push_radio_frame(&f));
        }
        while let Some(f) = n.pop_radio_frame() {
            air.push(format!("TheNet  {}", ax25::describe(&f)));
            eprintln!("{}", air.last().unwrap());
            assert!(t.push_radio_frame(&f));
        }
        console(t, tout);
        console(n, nout);
    };
    let mut wait = |t: &mut Board, n: &mut Board, tout: &mut String, nout: &mut String, from: usize, want: &str| {
        for _ in 0..3000 {
            step(t, n, tout, nout);
            if tout[from..].contains(want) {
                return;
            }
        }
        panic!("did not see {want:?}; TAPR console {:?}", &tout[from..]);
    };
    wait(&mut t, &mut n, &mut tout, &mut nout, 0, "cmd:");
    for line in ["MYCALL N0TAP-1\r", "CONNECT N0CALL-7\r"] {
        let from = tout.len();
        assert_eq!(t.push_console(line.as_bytes()), line.len());
        let want = if line.starts_with('C') { "*** CONNECTED to N0CALL-7" } else { "cmd:" };
        wait(&mut t, &mut n, &mut tout, &mut nout, from, want);
    }
    // converse mode: the line goes to the node, which answers with its
    // command list
    let from = tout.len();
    assert_eq!(t.push_console(b"?\r"), 2);
    wait(&mut t, &mut n, &mut tout, &mut nout, from, "TEST:N0CALL-7}");
    // back to command mode (Ctrl-C) and disconnect
    let from = tout.len();
    assert_eq!(t.push_console(b"\x03"), 1);
    wait(&mut t, &mut n, &mut tout, &mut nout, from, "cmd:");
    assert_eq!(t.push_console(b"DISCONNECT\r"), 11);
    wait(&mut t, &mut n, &mut tout, &mut nout, from, "*** DISCONNECTED");
    let air = air.join("\n");
    assert!(air.contains("TAPR    N0TAP-1>N0CALL-7 <SABM C P>"), "{air}");
    assert!(air.contains("TheNet  N0CALL-7>N0TAP-1 <UA R F>"), "{air}");
    assert!(air.contains("TAPR    N0TAP-1>N0CALL-7 <DISC C P>"), "{air}");
}

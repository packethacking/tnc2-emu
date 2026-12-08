#!/usr/bin/env python3
"""Cross-check a few of the AX.25 v2.0 probes over the emulator's TCP ports.

The probes themselves are crates/tnc2-core/tests/probe_v20.rs: they drive
the board in process, on its emulated clock, and are the record. This
script repeats three of them against the real tnc2-emu binary at real
time (--speed 1), over KISS TCP (radio) and the console port, to show the
TCP path gives the same answers:

  1. SABME P=1 to an idle station
  2. XID P=1 to a connected station
  3. I frame P=1 to a disconnected station

Usage:
  cargo build
  python3 interop/probe_v20_kiss.py [--bin target/debug/tnc2-emu] [--out DIR]

Exit status is 0 when every check matches what the in-process probes saw.
"""

import argparse
import os
import socket
import subprocess
import sys
import tempfile
import time

ME = "G9PRB"
TAPR_CALL = "G9TAP"
TN_CALL = "G9TNT-1"
XID_INFO = bytes.fromhex("8280001702020021030386a8020602080008010409020bb80a010a")


def enc_addr(call, c_bit, last):
    c, _, ssid = call.partition("-")
    a = bytearray((ord(ch) << 1) for ch in c.ljust(6))
    a.append(0x60 | (int(ssid or 0) << 1) | (0x80 if c_bit else 0) | (1 if last else 0))
    return bytes(a)


def frame(dst, src, command, ctl, body=b""):
    return enc_addr(dst, command, False) + enc_addr(src, not command, True) + bytes([ctl]) + body


def dec_addr(b):
    call = "".join(chr(c >> 1) for c in b[:6]).strip()
    ssid = (b[6] >> 1) & 15
    return f"{call}-{ssid}" if ssid else call


def describe(f):
    i = 0
    addrs = []
    while i + 7 <= len(f):
        addrs.append(f[i:i + 7])
        i += 7
        if addrs[-1][6] & 1:
            break
    if len(addrs) < 2 or i >= len(f):
        return f"unparsed {f.hex(' ')}"
    dst, src = addrs[0], addrs[1]
    cr = "C" if dst[6] & 0x80 and not src[6] & 0x80 else "R" if src[6] & 0x80 and not dst[6] & 0x80 else "v1"
    c = f[i]
    p = " P" if c & 0x10 and cr == "C" else " F" if c & 0x10 else ""
    if c & 1 == 0:
        name = f"I ns={(c >> 1) & 7} nr={c >> 5}"
    elif c & 3 == 1:
        name = {1: "RR", 5: "RNR", 9: "REJ", 13: "SREJ"}.get(c & 15, "S?") + f" nr={c >> 5}"
    else:
        name = {0x03: "UI", 0x2F: "SABM", 0x6F: "SABME", 0x43: "DISC", 0x0F: "DM", 0x63: "UA",
                0x87: "FRMR", 0xAF: "XID"}.get(c & ~0x10, f"U?{c:02x}")
    rest = f[i + 1:]
    s = f"{dec_addr(src)}>{dec_addr(dst)} <{name} {cr}{p}>"
    if rest:
        s += f" info={rest.hex(' ')}"
    return s


def kiss_encode(f):
    out = bytearray([0xC0, 0x00])
    for b in f:
        out += {0xC0: b"\xdb\xdc", 0xDB: b"\xdb\xdd"}.get(b, bytes([b]))
    out.append(0xC0)
    return bytes(out)


class Station:
    """One emulator process, its KISS and console sockets, and a log."""

    def __init__(self, binary, rom, kiss_port, con_port, log):
        self.log = log
        self.t0 = time.time()
        args = [binary, "--kiss-port", str(kiss_port), "--console-port", str(con_port), "--speed", "1",
                "--ram-file", os.path.join(tempfile.mkdtemp(), "ram")]
        if rom == "tapr":
            args += ["--rom", "rom/TAPR119.256"]
        else:
            args += ["--call", TN_CALL, "--alias", "TNET"]
        self.proc = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.kiss = self.connect(kiss_port)
        self.con = self.connect(con_port)
        self.kiss.setblocking(False)
        self.con.setblocking(False)
        self.kbuf = bytearray()
        self.frames = []
        self.console = bytearray()

    @staticmethod
    def connect(port):
        for _ in range(100):
            try:
                return socket.create_connection(("127.0.0.1", port))
            except OSError:
                time.sleep(0.1)
        raise RuntimeError(f"nothing listening on {port}")

    def stamp(self):
        return f"{time.time() - self.t0:8.3f}"

    def poll(self, secs):
        end = time.time() + secs
        while time.time() < end:
            time.sleep(0.02)
            for sock, sink in ((self.kiss, self.kbuf), (self.con, self.console)):
                try:
                    data = sock.recv(4096)
                except BlockingIOError:
                    continue
                if sink is self.console:
                    self.log.write(f"{self.stamp()} CON< {data!r}\n")
                sink += data
            while True:
                try:
                    a = self.kbuf.index(0xC0)
                    b = self.kbuf.index(0xC0, a + 1)
                except ValueError:
                    break
                raw = bytes(self.kbuf[a + 1:b])
                del self.kbuf[:b]
                if not raw:
                    continue
                body = raw[1:].replace(b"\xdb\xdc", b"\xc0").replace(b"\xdb\xdd", b"\xdb")
                self.frames.append(body)
                self.log.write(f"{self.stamp()} TNC> {describe(body)}\n")

    def send(self, f):
        self.log.write(f"{self.stamp()} PRB> {describe(f)}\n")
        self.kiss.sendall(kiss_encode(f))

    def type(self, s):
        self.log.write(f"{self.stamp()} KEY> {s!r}\n")
        self.con.sendall(s.encode())

    def wait_console(self, want, secs):
        end = time.time() + secs
        while time.time() < end:
            self.poll(0.1)
            if want.encode() in self.console:
                return True
        return False

    def close(self):
        self.proc.terminate()
        self.proc.wait()


def setup(st, fw):
    if fw == "tapr":
        st.poll(2)
        st.type("\r")
        st.wait_console("cmd:", 10)
        st.type(f"MYCALL {TAPR_CALL}\r")
        st.wait_console("was", 5)
        st.poll(0.5)
    else:
        st.poll(2)
        st.type("\x1b")
        st.wait_console("* ", 10)
        st.type("C\r")
        st.wait_console("CONNECTED to", 10)
        st.poll(0.5)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", default="target/debug/tnc2-emu")
    ap.add_argument("--out", default=None)
    ap.add_argument("--base-port", type=int, default=18301)
    a = ap.parse_args()
    out = a.out or tempfile.mkdtemp()
    os.makedirs(out, exist_ok=True)
    results = []
    port = a.base_port
    for fw in ("tapr", "thenet"):
        tnc = TAPR_CALL if fw == "tapr" else TN_CALL
        for probe in ("sabme-idle-p1", "xid-connected-p1", "i-disconnected-p1"):
            log = open(os.path.join(out, f"{fw}-{probe}.txt"), "w")
            st = Station(a.bin, fw, port, port + 1, log)
            port += 2
            try:
                setup(st, fw)
                log.write(f"{st.stamp()} ---- setup done\n")
                if probe == "xid-connected-p1":
                    st.send(frame(tnc, ME, True, 0x3F))
                    st.poll(3)
                mark = len(st.frames)
                if probe == "sabme-idle-p1":
                    st.send(frame(tnc, ME, True, 0x7F))
                elif probe == "xid-connected-p1":
                    st.send(frame(tnc, ME, True, 0xBF, XID_INFO))
                else:
                    st.send(frame(tnc, ME, True, 0x10, b"\xf0z\r"))
                st.poll(8)
                got = [describe(f) for f in st.frames[mark:] if dec_addr(f[0:7]) == ME]
                want = {
                    ("tapr", "sabme-idle-p1"): [f"{tnc}>{ME} <DM R F>"],
                    ("thenet", "sabme-idle-p1"): [],
                    ("tapr", "xid-connected-p1"): [f"{tnc}>{ME} <RR nr=0 C P>", f"{tnc}>{ME} <REJ nr=0 R F>"],
                    ("thenet", "xid-connected-p1"): [f"{tnc}>{ME} <FRMR R F> info=bf 00 03"],
                    ("tapr", "i-disconnected-p1"): [f"{tnc}>{ME} <DM R F> info=f0 7a 0d"],
                    ("thenet", "i-disconnected-p1"): [f"{tnc}>{ME} <DM R F>"],
                }[(fw, probe)]
                ok = got[:len(want)] == want and (bool(want) or not got)
                results.append(ok)
                line = f"{'PASS' if ok else 'FAIL'} {fw} {probe}: got {got}"
                print(line)
                log.write(f"---- {line}\n")
            finally:
                st.close()
                log.close()
    print(f"logs in {out}")
    sys.exit(0 if all(results) else 1)


if __name__ == "__main__":
    main()

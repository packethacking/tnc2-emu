# AX.25 v2.0 probes: TAPR TNC-2 1.1.9 and TheNet X1J

Experiments for the AX.25 working group thread "Implications of a lost UA" (groups.io ax25, topic 122599601). The group proposed the TAPR TNC-2 firmware as the reference AX.25 v2.0 implementation. Each probe below was run against TAPR 1.1.9 (`rom/TAPR119.256`) and, as a second independent v2.0 implementation, TheNet X1J release 2 (the default ROMs).

Spec references are to AX.25 Link-Layer Protocol Version 2.0, ARRL, October 1984.

## How it was done

`crates/tnc2-core/tests/probe_v20.rs` powers up a fresh emulated board for every probe, plays the far station (G9PRB) by putting hand-built AX.25 frames into the radio port, and records every frame the TNC sends and everything on its console, stamped in emulated time. Nothing depends on the host clock, so every run gives byte-identical transcripts. The assertions in the file pin down what is described here, so the probes run as ordinary tests in CI.

```sh
cargo test -p tnc2-core --test probe_v20                                   # check
PROBE_V20_OUT=evidence/probe-v20-2026-12-08 cargo test -p tnc2-core --test probe_v20   # rewrite this evidence
```

`interop/probe_v20_kiss.py` repeats three of the probes against the `tnc2-emu` binary in real time over the KISS TCP and console ports, to show the TCP path gives the same answers. Its logs and result are in `kiss-tcp-crosscheck/`.

Each probe directory holds `timeline.txt` (frames in and out, keystrokes and console output, in time order, with raw hex) and `console.txt` (the console bytes exactly as sent).

Settings, as each TNC reported them during setup (see the top of any timeline):

- TAPR 1.1.9, factory defaults plus `MYCALL G9TAP`: FRACK 3, RETRY 10, MAXFRAME 4, PACLEN 128, RESPTIME 0, CHECK 12, DWAIT 33, TXDELAY 33, PERSIST 8, PPERSIST ON, AX25L2V2 ON.
- TheNet X1J, G9TNT-1 (TNET), factory PARMS: FRACK (18) 5 s, window (19) 2, retries (20) 10, T2 (21) 1 s, T3 (22) 180 s.

User-visible side: TAPR's console is its user terminal (`*** CONNECTED to`, converse mode, received data). TheNet's console is the sysop port, logged into the node: it shows the result of a downlink the sysop starts (`Connected to`, `Failure with`, `Busy from`) and data received on it, but nothing for incoming level 2 connects. For those the node's user is the far station, so what the user sees is what TheNet sends it. TAPR prints its link state for a bare `CONNECT`; TheNet lists its level 2 links with `LINKS` (call, call, state, port, retries; state 4 was seen on a working link, 2 just after it sent FRMR; the numbers are not documented). Both are used at the end of most probes.

Timing: T1 intervals below include channel access (TXDELAY, DWAIT, persistence), so they vary from retry to retry. They are indicative; the test checks only loose bounds on the SABM retry intervals.

## Q1. SABME to an idle station

| | P=1 | P=0 |
|-|-|-|
| TAPR 1.1.9 | `DM` F=1 | nothing |
| TheNet X1J | nothing | nothing |

Neither sends FRMR. v2.0 has no SABME, so it is a command the station does not implement. In the disconnected state v2.0 does not call for FRMR (that is the information transfer state, 2.4.5). 2.4.3.4.3 says a command other than SABM or UI with P=1 "should" get DM F=1: TAPR does that and TheNet does not. 2.3.4.3.5 says DM to any such command, P or not; neither answers P=0.

So v2.2's assumption that an older station answers SABME (or XID) with FRMR does not hold for either reference implementation. TAPR matches what John WB2OSZ saw from a KPC-3+ (DM), TheNet what he saw from a TM-D710 (silence).

Probes: `*/q1-sabme-p1`, `*/q1-sabme-p0`.

## Q2. XID command

| | idle, P=1 | idle, P=0 | connected, P=1 or P=0 |
|-|-|-|-|
| TAPR 1.1.9 | `DM` F=1, carrying the XID's 27-octet information field back | nothing | `RR` C P=1 then `REJ nr=0` R F=1 (F set even when the XID had P=0); then polls with `RR` P=1 every 3 to 5 s until answered. No FRMR, link stays up. |
| TheNet X1J | nothing | nothing | `FRMR` (F = the XID's P), info `af 00 03` or `bf 00 03`: rejected control field, V(S)=0, V(R)=0, W=1, X=1. Repeats it about every 6 s, answers the script's poll with FRMR too, and after 10 FRMRs drops the link without sending anything (`LINKS` then lists no link). |

Spec: on a connected link an unknown control field should get FRMR with W set (2.3.4.3.3 item 1, 2.4.5, Fig. A3). TheNet does that (X is also set because the XID had an information field). TAPR answers with REJ instead. "The DM response does not have an information field" (2.3.4.3.5): TAPR's DM echoes the information field of the frame it answers (also seen in Q7). An independent review traced this in the firmware: it writes the DM control octet into the received frame's own buffer (`ld (hl),1Fh` at 0x4861; the UA path at 0x485D writes 63h), swaps the addresses and sends the whole received frame back, PID and information field included. The emulator ends a transmitted frame at the firmware's last data byte, so the extra octets are the firmware's, not padding. After N2 FRMRs "the link shall be reset" (2.4.5); TheNet drops it silently instead.

So v2.2's "it will respond with an FRMR of the XID command" holds only for TheNet, and only on a connected link.

Probes: `*/q2-xid-idle-p1`, `*/q2-xid-idle-p0`, `*/q2-xid-connected-p1`, `*/q2-xid-connected-p0`.

## Q3. Lost UA, connecting side

The TNC connects out to G9PRB (TAPR `CONNECT G9PRB`, TheNet `C G9PRB` from the sysop console). The script withholds the UA and sends an I frame N(S)=0, or an RR, or an I frame with P=1. It then answers the TNC's next SABM with UA, reads the TNC's V(R) with RR P=1, and sends a second I frame.

| | I, RR or I with P=1 while awaiting UA | at T1 | the early I frame's data |
|-|-|-|-|
| TAPR 1.1.9 | ignored: no answer, not even F=1 to the P=1 frame | sends SABM again, 3.1 s after the first | discarded: never shown, V(R)=0 after the UA; the second I frame is shown |
| TheNet X1J | ignored, as TAPR | sends SABM again, 6.0 s after the first | discarded, as TAPR |

Both report one connection to the user (`*** CONNECTED to G9PRB`; `Connected to G9PRB`), after the UA. With no answer at all, both send SABM 10 times in all and give up: TAPR `*** retry count exceeded` / `*** DISCONNECTED` 45 s after the first SABM, TheNet `Failure with G9PRB` after 72 s.

For the frames without P this is 2.4.3.1: "The DXE sending a SABM command will ignore and discard any frames except SABM, DISC, UA, and DM from the other DXE." For the I frame with P=1 the spec disagrees with itself: the state table (Fig. A1, row S2 Link Setup) gives DM for "I with Poll" and "RR with poll", and both firmwares differ from the table by ignoring it, following the prose instead. Neither does what David Platt's client does (take the I frame as proof of connection).

Probes: `*/q3-lost-ua-connecting-{i,rr,i-p1,none}`.

## Q4. Lost UA, answering side

The script sends SABM, the TNC answers UA, the script ignores the UA and sends SABM again.

| | no data in between | with data in between |
|-|-|-|
| TAPR 1.1.9 | `UA` F=1 again; V(R)=V(S)=0 (RR F nr=0); still connected; no second `*** CONNECTED` | two lines typed in converse mode went out as I frames N(S)=0,1. After the second SABM: UA, a poll (`RR` P=1), then the same two lines again as N(S)=0,1. Nothing printed to the user. |
| TheNet X1J | `UA` F=1 again; V(R)=0; link state 4; nothing on the console either time | TheNet sends nothing of its own on connect, so the script sent it a command to get data out; that is really Q5. The answer went out as N(S)=0, and after the second SABM it was sent again as N(S)=0 after the UA. |

Spec 2.4.3.2 and 2.4.6.3: SABM in the information transfer state means reset, UA, V(S)=V(R)=0. Both do that. The spec says nothing about the data; both keep it and send it again.

Taken with Q3, a lost UA heals without data loss between two of these implementations: the connecting side throws away the early I frame, and the answering side, reset by the repeated SABM, sends it again from N(S)=0.

Probes: `*/q4-lost-ua-answering-nodata`, `*/q4-lost-ua-answering-data`.

## Q5. SABM with unacknowledged data in flight

The script connects, makes the TNC send data (TAPR: six lines typed at once; TheNet: four commands), and sends SABM with the TNC's I frames unacknowledged. "one in flight": SABM a second after the TNC's first I frame. "window in flight": the script acknowledges the first I frame, lets the TNC send more, then sends SABM.

| | what happens to the data | V(S), V(R) | user |
|-|-|-|-|
| TAPR 1.1.9 | UA, then a poll, then every unacknowledged and every queued line is sent again from N(S)=0, in order. One in flight: messages 1 to 6. Window in flight (2 to 5 unacknowledged, 6 queued): messages 2 to 6; message 1, acknowledged before the reset, is not sent again. | both reset to 0 | nothing reported; still `CONNECTED to G9PRB` |
| TheNet X1J | the same: UA, then the unacknowledged answers and the queued ones from N(S)=0, in order; the acknowledged one is not sent again | both reset to 0 | the far user gets the unacknowledged answers again |

Neither discards, neither disconnects, neither tells the user. If the peer had in fact received some of those frames (David Platt's case: only the acknowledgement was lost), it gets them twice. 2.3.4.3.1 says only that outstanding I frames "will remain unacknowledged" when SABM is issued; the spec does not say whether they are discarded or sent again.

TAPR sets P on the last I frame of each burst and waits for the answer before sending more. Here the six lines were typed while it was getting the channel, and its first burst held one frame, so "window in flight" acknowledges that frame to let it send more. (A reviewer showed that with the channel held busy while the lines are typed, TAPR sends N(S) 0 to 3 in one burst, P on the fourth.) Whether TheNet's single first frame is the link layer or the node producing one answer at a time is not established.

Probes: `*/q5-sabm-one-in-flight`, `*/q5-sabm-window-in-flight`.

## Q6. Sequence errors

On a connected link with nothing outstanding (V(A)=V(S)=0) the script sends N(R)=5 in an I frame, in an RR response, or in an RR command with P=1; or an I frame with N(S)=4 when V(R)=0. Separately, with I frames outstanding, an RR whose N(R) is two beyond V(S). After the TNC's reaction the script stays silent, then polls, and (TAPR) the user disconnects.

| | N(R) out of range, nothing outstanding (I, RR, RR P=1) | N(S) out of sequence | N(R) beyond V(S), data outstanding | FRMR not answered |
|-|-|-|-|-|
| TAPR 1.1.9 | sends nothing at all. The link goes to "FRMR in progress" (bare `CONNECT`), but no FRMR is ever sent; the I frame's data is dropped; the P=1 frame and later polls get no answer. In 400 s of emulated time, well past T3 (CHECK 12 = 120 s), and with a line typed half way, it sent nothing on the link. Stuck until the user types `DISCONNECT`, which prints `*** retry count exceeded` / `*** DISCONNECTED` and sends nothing to G9PRB; the typed line then goes out as a UI response to CQ. | `REJ nr=0` R, data discarded, link stays up | `FRMR` info `61 14 08`: rejected `RR nr=3` response, V(S)=2 (it counts the queued, unsent line), V(R)=0, Z=1. Console prints `FRMR sent:611408` each time. | FRMR 11 times, 3 to 6 s apart; `*** retry count exceeded` / `*** DISCONNECTED` is printed just before the 11th goes out. No SABM, DISC or DM. The unacknowledged and the unsent line then go out as UI responses to CQ, the ordinary converse-mode unproto path. |
| TheNet X1J | no check: the I frame is accepted (the node answers the command); the RR is ignored; the RR P=1 gets RR F=1 nr=0 | `REJ nr=0` R, data discarded, link stays up | `FRMR` info `61 32 08`: rejected `RR nr=3` response, V(S)=1, V(R)=1, Z=1 | FRMR 8 times, about 7 s apart, then drops the link without sending anything (later poll gets DM) |

Spec: an invalid N(R) gets FRMR with Z set (2.3.4.3.3 item 3, 2.4.5), repeated on T1 (Fig. A3 row S3 also has FRMR on T3 expiry), and after N2 FRMRs "the link shall be reset" (SABM). Both get the FRMR format right when they send one. TAPR enters the frame reject condition without sending the FRMR when nothing is outstanding, and neither T1 nor T3 ever triggers one. Its silence to the polls is partly in line with 2.4.5 ("in the frame rejection condition ... received I frames and S frames will be discarded"), though the same section says any other command gets the FRMR again. TheNet checks N(R) only with frames outstanding. Neither re-establishes with SABM after N2 FRMRs; both just go to disconnected without telling the peer. N(S) errors get REJ in both (2.4.4.3).

Probes: `*/q6-nr-in-i`, `*/q6-nr-in-rr`, `*/q6-nr-in-rr-poll`, `*/q6-ns-out-of-window`, `*/q6-nr-beyond-vs-with-data`.

## Q7. DM while connected, DISC while awaiting UA, frames while disconnected

| | DM (F=0) while connected | DISC P=1 while awaiting UA | while disconnected: I P=0, I P=1, RR P=1, DISC P=1 |
|-|-|-|-|
| TAPR 1.1.9 | `*** DISCONNECTED`, sends nothing | `DM` F=1; `*** G9PRB busy` / `*** DISCONNECTED` | nothing, DM F, DM F, DM F. The DM to the I frame carries that frame's PID and information field. The console monitor shows both I frames. |
| TheNet X1J | disconnects, sends nothing, console silent | `DM` F=1; `Busy from G9PRB` | nothing, DM F, DM F, DM F |

Spec: the text does not point one way. Fig. A2 has a DM received in the information transfer state lead to SABM and link setup, and 2.4.6.4 calls DM a request to reset; 2.3.4.3.3 item 6 has an unexpected DM answered with FRMR (W set); 2.4.6.3 has a DM in answer to a reset SABM mean go to disconnected. Both firmwares simply disconnect, which is closest to 2.4.6.3. DISC while awaiting UA gets DM (Fig. A1, S2), as both do. Frames with P=1 in the disconnected state get DM F=1 (2.4.3.4.3), as both do; 2.3.4.3.5 would also answer P=0, which neither does, but Fig. A1 row S1 leaves "I without P" blank, which agrees with their silence.

Probes: `*/q7-dm-while-connected`, `*/q7-disc-while-awaiting-ua`, `*/q7-frames-while-disconnected`.

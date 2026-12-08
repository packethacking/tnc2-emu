# The TNC-2 hardware as the firmware sees it

Notes from disassembling TheNet X1J release 2 (THENET1.X1J and THENET2.X1J)
and from the documentation in its distribution archive, and from running
the TAPR TNC-2 firmware release 1.1.9 (rom/TAPR119.256). Addresses are in
the TheNet firmware unless marked as RAM or TAPR. The last section covers
what the TAPR firmware needs on top.

## Memory map

- 0x0000 to 0x7FFF: EPROM, 32 KB visible at a time out of a 27512 (64 KB).
- 0x8000 to 0xFFFF: 32 KB static RAM, battery backed on a real TNC-2.

The two ROM files are the two halves of the 27512. The distributed files are
32632 and 32580 bytes long because the trailing erased bytes were trimmed;
the emulator pads them with 0xFF to 32 KB.

## Bank switching

EPROM pin 1 (A15) is wired to the SIO channel A DTR pin (BANKSWIT.TXT). The
firmware switches banks in the routine at 0x0F3F by rewriting WR5 of
channel A:

- WR5A bit 7 set (DTR pin active, low) selects the lower half, THENET1.X1J.
- WR5A bit 7 clear (DTR pin high) selects the upper half, THENET2.X1J.

After reset WR5 is zero, so the CPU starts in the upper half. Both halves
carry identical reset, interrupt and driver code in their low pages, so
execution continues seamlessly across a switch. The CPU must see the switch
on the very next instruction fetch. Part 1 holds levels 2 to 4, part 2 holds
the command interpreter (the "switch").

## I/O ports

The SIO's chip enable is address line A5, its C/D select A0 and its B/A
select A1, with no other decoding: the SIO answers at every port with A5
low. Source: the MFJ-1270 schematic (MFJ's licensed TNC-2), sheet 2, where
A0, A1 and A5 go straight to SIO pins 33, 34 and 35 and /IORQ to pin 36,
as annotated by WB4KDI (https://www.qsl.net/w/wb4kdi/PacketRadio.html).
The original TAPR schematic has not been checked. The board's only other
decoder (a 74HCT139) is gated by /MREQ and selects the EPROM and RAM.

| Port | Device |
|------|--------|
| A5 low | SIO: bit 0 C/D, bit 1 B/A |
| 0x20 | ADC0844 on the optional deviation / S meter board |

TheNet uses ports 0x00 to 0x03 (channel A data, A control, B data, B
control); TAPR uses 0xDC to 0xDF, the same registers. The earlier scan's
hits at 0x0B, 0x18 and 0x28 are data being disassembled as code. There is
no CTC and no PIO. The ADC board has to decode its own select (A5 high
with /IORQ); how it does is not documented here. TheNet writes it a
channel command (0x04, 0x05) when a frame starts or ends and reads it in
the end of frame handler; the emulator returns 0 (board not fitted), which
only affects the deviation and S meter columns of MHEARD. TAPR does not
touch it.

## Interrupts

Interrupt mode 2, I = 0x80. At reset the eight vectors at ROM 0x0174 are
copied to RAM 0x8000. The SIO has "status affects vector" set (WR1B = 0x1F)
and base vector 0 (WR2B = 0), so the vector is (code << 1):

| Code | Source | Handler |
|------|--------|---------|
| 0 | B transmit buffer empty | 0x030F |
| 1 | B external/status | 0x03D1 |
| 2 | B receive character | 0x04CE |
| 3 | B special receive | 0x05A0 |
| 4 | A transmit buffer empty | 0x05C2 |
| 5 | A external/status | 0x0633 |
| 6 | A receive character | 0x069C |
| 7 | A special receive | 0x06CE |

The SIO is a daisy chained Z80 peripheral. Acknowledging an interrupt puts
its level under service, and the SIO then asks for no interrupt at that
level or below until it sees the RETI opcode on the bus (or WR0A "return
from interrupt"), even if the source is still pending and the CPU has
interrupts enabled. The levels, highest first, are channel A receive,
transmit, external/status, then the same for channel B (UM0081). TheNet
keeps interrupts disabled until the EI; RETI that ends each handler, so it
never notices. TAPR re-enables them near the top of its handlers, before
resetting the source (its channel B ext/status handler at TAPR 0x39F8 does
EI straight after reading RR0); without the under service latch it
re-enters itself until the stack runs over.

## Time base

There is no timer chip. The time base is a square wave on the SIO SYNCB
input: every edge changes RR0B bit 4 and raises a channel B external/status
interrupt. The handler at 0x03D1 counts edges in RAM 0x8228 and every 12
edges calls 0x0BEA, the 10 ms tick (CW keyer speed is set in 10 ms units,
"6 = 20 WPM", which confirms the 10 ms tick). So the firmware wants 1200
edges a second, a 600 Hz square wave, which is 4.9152 MHz / 8192 from the
TNC-2 clock divider. The emulator generates exactly that and never lets two
edges merge into one interrupt (a missed edge would be invisible to the
handler, which looks for changes).

## SIO channel A: radio, SDLC

Initialised from the table at 0x0168: WR4 = 0x20 (SDLC, x1 clock),
WR5 = 0xE1, WR3 = 0xD9 (8 bits, enter hunt, Rx CRC, Rx enable), WR7 = 0x7E,
WR1 = 0x1B (ext, Tx and all-character Rx interrupts).

Transmit (handler 0x05C2, state byte in RAM 0x8227):

- Channel access: p-persistence and slot time from the parameters, DCD
  (RR0A bit 3) holds off, then WR5 sets RTS and Tx enable, TXDELAY counts
  down in 10 ms ticks.
- A frame starts in 0x07FF: "reset Tx CRC generator" (WR0 = 0x80), write
  the first byte, then "reset Tx underrun/EOM latch" (WR0 = 0xC0).
- Each Tx buffer empty interrupt writes the next byte. When the queue is
  empty the handler writes nothing; the SIO underruns and sends the CRC and
  a closing flag, and the next Tx buffer empty interrupt either starts the
  next queued frame or sends three padding bytes (0x00) before dropping RTS
  and Tx enable. The padding bytes go out after the EOM latch has set, so
  they are not part of any frame.
- An underrun while still in the data state (ext/status interrupt with RR0A
  bit 6) makes the firmware send an abort.
- If a new frame is queued while the padding bytes are going out (state 8
  to 10), 0x028A sets the state back to 6 and sends an abort. Both aborts
  leave the firmware waiting in state 6 for a Tx buffer empty interrupt to
  start the next frame. The SIO gives one: an abort throws away the
  character waiting in the transmit buffer (in both cases the firmware has
  just written one), and the buffer becoming empty interrupts as usual. A
  "reset Tx interrupt pending" with nothing written since would hold that
  interrupt back, but TheNet always writes after it before it aborts.
  Without the interrupt the node stays keyed up in state 6 and never
  transmits again (issue 4). The 8 to 13 ones the abort puts on the line
  are not modelled in the transmit timing.

The emulator treats every byte written between "reset Tx CRC" and the
underrun as the frame, and sends it out as one KISS frame. A CRC with no
data before it is not sent at all.

RTSA keys the radio. TheNet sets and drops RTS and Tx enable together, but
TAPR leaves the transmitter enabled (sending flags to an unkeyed radio)
and switches RTS alone, so the emulator treats the channel as transmitting
only while RTS is set.

Receive (handlers 0x069C and 0x06CE): the character handler stores every
byte one character late, so the last byte before end of frame (the first
CRC byte) is dropped. The special receive handler reads RR1, expects bit 7
(end of frame), bit 6 clear (CRC good) and residue code 011 (RR1 & 0x0E =
0x06), and does not read the data register itself. The emulator therefore
delivers each frame as its data bytes, a dummy CRC byte as a normal
character, and a second dummy CRC byte flagged end of frame.

DCD (RR0A bit 3) is what stops the node keying up on top of a frame it is
receiving. The emulator raises it two character times before a received
frame starts and drops it after the closing flag, with the ext/status
interrupts the real chip gives; the rest of the time the channel looks
clear, so the node can key up straight away. Without DCD the node would
sometimes start transmitting mid frame (in half duplex it switches its
receiver off to transmit) and lose the frame. CTS is not used on channel A.

## SIO channel B: RS232, async

Initialised from 0x015C: WR4 = 0x44 (x16, 1 stop bit), WR5 = 0xEA,
WR3 = 0xC1, WR1 = 0x1F. The firmware does not program a baud rate; on a
TNC-2 that comes from jumpers.

DCDB (RR0B bit 3, RS232 pin 23) picks the port mode (routine 0x0867):

- DCD asserted: dumb terminal mode, the sysop console. Escape gives "* ",
  then C connects to the node.
- DCD not asserted: protocol mode, KISS or crosslink (a SLIP style framing
  with 0x02/0x03/0x10 for crosslink or 0xC0/0xDB for KISS).

CTSB is used for hardware handshake host mode only; the emulator holds it
asserted.

## Configuration

The configuration block is at 0x003B in both halves (CONFIGUR.TXT has the
full table) and must be patched identically in both. On a cold start the
firmware copies it to RAM; after that the sysop commands change the RAM
copy, which survives power cycles thanks to the battery. Warm start is
detected by the word "ZM" (0x4D5A) at RAM 0x8232.

- 0x003B: callsign, 6 ASCII characters, space padded.
- 0x0041: SSID as 0x60 | (ssid << 1). The distributed image has 0x6A, which
  the node shows as G8KBB-5.
- 0x0042: alias, 6 characters, space padded.
- 0x004C: radio port default quality (word, distribution default 10).
- 0x0054: NODES broadcast interval in seconds (word, default 1800).
- 0x0080: 80 character sysop password.

The emulator patches callsign and alias from the command line, applies any
--poke patches, and keeps the RAM in a file. If the patched ROM differs from
the one the RAM file was saved with, the RAM is discarded and the node cold
starts, so new settings take effect.

## What the TAPR firmware adds

TAPR TNC-2 release 1.1.9 (rom/TAPR119.256, a 27256 image) runs on the same
board model with these differences from TheNet. They are worked out from
running it; the image has not been disassembled in full.

- One 32 KB image, no bank switching. The emulator puts it in both halves,
  so DTRA does not matter (TAPR sets it). On the MFJ-1270 schematic DTRA
  goes only to the modem disconnect header; TheNet's bank switch is a
  modification (BANKSWIT.TXT).
- The SIO at ports 0xDC to 0xDF (see I/O ports).
- Interrupt mode 2 with I = 0xFF; the eight vectors are copied from TAPR
  0x4F75 to RAM 0xFF00. Its handlers re-enable interrupts early, which
  needs the SIO's interrupt under service latch (see Interrupts).
- The same 600 Hz time base on SYNCB.
- RAM is checked at power on; with no valid settings it prints "bbRAM
  loaded with defaults" and loads them. The settings then survive a power
  cycle in the battery backed RAM, as TheNet's do.
- Transmit, channel A:
  - TXDELAY is timed by writing one character per character time with WR5
    "send break" set (WR5 = 0xFB). Break holds the line at space, so none
    of them reaches the air; the emulator times them and drops them.
  - It then clears break, issues "reset Tx CRC" and "reset Tx
    underrun/EOM latch" with nothing to send, so the SIO sends an empty
    CRC and a flag (no frame).
  - From the next Tx buffer empty interrupt it writes the first byte of the
    frame and resets the EOM latch, without another "reset Tx CRC", and
    ends the frame by underrun as TheNet does. That frame still gets a
    good FCS because sending a CRC leaves the generator preset to all ones:
    MAME's z80sio shifts ones into the Tx CRC register as the CRC goes out
    in SDLC mode. This is why TAPR sends the empty CRC first. The emulator
    opens a frame on the first character after a reset Tx CRC or after a
    CRC, with the EOM latch reset; flags after Tx enable or after an
    underrun with the latch set do not preset the generator.
  - Padding characters after the CRC go out with the EOM latch set, as with
    TheNet, and form no frame.
- Receive, channel A: the special receive handler (TAPR 0x279D) accepts a
  frame only with end of frame, CRC good, residue 011, and DCD (RR0A bit 3)
  seen up at the last external/status interrupt, so the DCD the emulator
  raises around each received frame matters here too.
- The RS232 port: AWLEN 7 and PARITY even are the defaults. The emulator
  passes characters through as bytes and does not model character length
  or parity; the firmware sends 7 bit ASCII.
- The optional Dallas "Smartwatch" clock is not fitted.

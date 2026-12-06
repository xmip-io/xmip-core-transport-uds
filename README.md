# xmip-core-transport-uds

UDS (Unified Diagnostic Services, ISO 14229) transport over ISO-TP on a CAN
(Controller Area Network) bus. A Send Location writes each Message to a data
identifier as a tester would; a Receive Location serves a data identifier as
an ECU (electronic control unit) would, and each write a tester completes
there arrives as a Stream. A technology of
[xmip-core-transport](https://github.com/xmip-io/xmip-core-transport).

A Location's address is the bus, as the can-bus technology opens it: a CAN
interface of Linux's kernel, `can0`, where the build has `socketcan`, or a
simulated bus of that name. `xmip-service` links UDS on Linux alone.

Six services of ISO 14229-1 are spoken (`src/service.rs`):
`ReadDataByIdentifier`, `WriteDataByIdentifier`, `RoutineControl`, and
`RequestDownload`, `TransferData` and `RequestTransferExit` for a download.
A send gathers the Message, then writes it by `WriteDataByIdentifier` where
it fits one ISO-TP message, and otherwise as a download in the blocks the ECU
sizes; there is no ceiling. A send target may name the data identifier,
`uds://can0/0xf1a0`, a `0x` number read by `codec::hex::prefixed_number`;
the Location's `did` otherwise. An arrival's origin names the identifier
written, `uds://<bus>/0x<did>`.

## Acknowledgement

The tester is answered after the whole receive cycle. A Receive Location
serves as the ECU and answers every request as it comes but the one that
completes a write, `WriteDataByIdentifier` or `RequestTransferExit` after a
download, whose response waits for the verdict: the positive response on
Accepted. On Refused it is a negative response the tester does not repeat
(ISO 14229-1, Annex A.1): security access denied (0x33) for a tester not
identified or not permitted, request out of range (0x31) for content
refused; a write answered either fails as permanent. On Failed it is the
negative response busy, repeat request (0x21), which fails the tester's
write as retryable so it writes again. Each written Stream arrives whole.

## Security

- **The wire.** The host's both ways: the CAN bus the node is wired to,
  which ISO-TP crosses unprotected.
- **What it presents.** Nothing; naming a `secret` refuses the Location as
  the node starts.
- **Not spoken yet.** ISO 14229-1's `SecurityAccess` (0x27) and
  `Authentication` (0x29): a tester here asks neither of an ECU, and the
  ECU here demands neither of a tester (open problem 278).

## The declaration

`src/declaration.rs` declares the settings and the scheme `uds`, which
`Configured` reads; the crate builds with its `declaration` feature alone,
as the capability's guide says:
[The declaration](https://github.com/xmip-io/xmip-core-transport/blob/main/doc/adding-a-transport.md#the-declaration).
`DEFAULT_DID` is declared there too; the identifiers' and the wait's
defaults are the iso-tp technology's, taken through its own `declaration`
feature.

| setting | side | default | what it sets |
| --- | --- | --- | --- |
| `did` | both | `0xf190`, the vehicle identification number | the data identifier written or served |
| `tester_id` | send | `0x7e0` | the tester's CAN identifier |
| `ecu_id` | receive | `0x7e8` | the ECU's CAN identifier |
| `timeout` | both | 1 second, ISO-TP's | the wait on a peer that stops mid-transfer |

## Verification

The included workflow is manual-only and calls the versioned shared workflow at
`xmip-io/.github@v1`.

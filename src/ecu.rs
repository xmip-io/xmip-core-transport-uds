//! One electronic control unit's worth of ISO 14229: the identifiers it
//! holds, the routines it runs, and the download it has open.
//!
//! An ECU answers every request with exactly one response. A write to a
//! data identifier that fits one message lands at once; a longer one is
//! opened with `RequestDownload` to the identifier's address, arrives in
//! `TransferData` blocks the ECU sized, and lands on `RequestTransferExit`.
//! Either way the ECU says which identifier was written, so whoever serves
//! as it can hand the bytes on as a Stream.

use std::collections::HashMap;
use std::sync::Mutex;
use xcore::lock::Locked;

use iso_tp::diagnostic::code;

use crate::service::{Negative, Request, Response};

/// The block length an ECU takes unless told otherwise: what one ISO-TP
/// message holds, counting the service and the counter.
pub const MAX_BLOCK_LENGTH: u16 = 4095;

/// A download in progress.
#[derive(Debug)]
struct Download {
    address: u16,
    size: u32,
    expected: u8,
    bytes: Vec<u8>,
}

/// An ECU: what it holds by data identifier, and the download it has open.
#[derive(Debug)]
pub struct Ecu {
    identifiers: Mutex<HashMap<u16, Vec<u8>>>,
    block_length: u16,
    download: Mutex<Option<Download>>,
}

impl Default for Ecu {
    fn default() -> Self {
        Self::new()
    }
}

impl Ecu {
    /// An ECU holding nothing, taking blocks of [`MAX_BLOCK_LENGTH`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            identifiers: Mutex::new(HashMap::new()),
            block_length: MAX_BLOCK_LENGTH,
            download: Mutex::new(None),
        }
    }

    /// Hold `bytes` at `did`.
    #[must_use]
    pub fn holding(self, did: u16, bytes: Vec<u8>) -> Self {
        self.store(did, bytes);
        self
    }

    /// Take download blocks of `block_length`, service and counter counted;
    /// three is the least that carries a byte.
    #[must_use]
    pub const fn in_blocks_of(mut self, block_length: u16) -> Self {
        self.block_length = if block_length < 3 { 3 } else { block_length };
        self
    }

    /// What `did` holds.
    #[must_use]
    pub fn held(&self, did: u16) -> Option<Vec<u8>> {
        self.identifiers.locked().get(&did).cloned()
    }

    /// The one response to `request`, and the identifier a write to it has
    /// just completed, if one has.
    #[must_use]
    pub fn answer(&self, request: &[u8]) -> (Response, Option<u16>) {
        let request = match Request::parse(request) {
            Ok(request) => request,
            Err(negative) => return (Response::Negative(negative), None),
        };
        let service = request.service();
        let refuse = |code| (Response::Negative(Negative { service, code }), None);
        match request {
            Request::ReadDataByIdentifier { did } => {
                // Built under the lock, which is let go at the end of this
                // statement.
                let held = self
                    .identifiers
                    .locked()
                    .get(&did)
                    .map(|bytes| positive(service, &did.to_be_bytes(), bytes));
                held.map_or_else(
                    || refuse(code::REQUEST_OUT_OF_RANGE),
                    |response| (response, None),
                )
            }
            Request::WriteDataByIdentifier { did, data } => {
                self.store(did, data.to_vec());
                (positive(service, &did.to_be_bytes(), &[]), Some(did))
            }
            Request::RoutineControl {
                control, routine, ..
            } => (positive(service, &[control], &routine.to_be_bytes()), None),
            Request::RequestDownload { address, size } => {
                // Held as its blocks arrive (`take_block`), never to the
                // size the tester claimed: until 2026-12-06 one request of
                // a few bytes set four gibibytes aside.
                *self.download.locked() = Some(Download {
                    address,
                    size,
                    expected: 1,
                    bytes: Vec::new(),
                });
                (Response::download(self.block_length), None)
            }
            Request::TransferData { block, data } => match self.take_block(block, data) {
                Ok(()) => (positive(service, &[block], &[]), None),
                Err(code) => refuse(code),
            },
            Request::RequestTransferExit => match self.close_download() {
                Ok(address) => (positive(service, &[], &[]), Some(address)),
                Err(code) => refuse(code),
            },
        }
    }

    fn store(&self, did: u16, bytes: Vec<u8>) {
        self.identifiers.locked().insert(did, bytes);
    }

    fn take_block(&self, block: u8, data: &[u8]) -> Result<(), u8> {
        let mut open = self.download.locked();
        let download = open.as_mut().ok_or(code::REQUEST_SEQUENCE_ERROR)?;
        if block != download.expected {
            return Err(code::WRONG_BLOCK_SEQUENCE_COUNTER);
        }
        // The block's service and counter, two bytes, count toward its
        // length; a sum past usize is over any length.
        let length = data.len().checked_add(2);
        if length.is_none_or(|length| length > usize::from(self.block_length)) {
            return Err(code::INCORRECT_MESSAGE_LENGTH);
        }
        // A size no usize holds takes no block.
        let size = usize::try_from(download.size).unwrap_or(0);
        let arrived = download.bytes.len().checked_add(data.len());
        if arrived.is_none_or(|arrived| arrived > size) {
            return Err(code::REQUEST_OUT_OF_RANGE);
        }
        download.bytes.extend_from_slice(data);
        download.expected = download.expected.wrapping_add(1);
        drop(open);
        Ok(())
    }

    fn close_download(&self) -> Result<u16, u8> {
        let download = self
            .download
            .locked()
            .take()
            .ok_or(code::REQUEST_SEQUENCE_ERROR)?;
        if usize::try_from(download.size).ok() != Some(download.bytes.len()) {
            return Err(code::REQUEST_SEQUENCE_ERROR);
        }
        self.store(download.address, download.bytes);
        Ok(download.address)
    }
}

fn positive(service: u8, head: &[u8], tail: &[u8]) -> Response {
    Response::Positive {
        service,
        data: [head, tail].concat(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answered(ecu: &Ecu, request: &Request<'_>) -> (Vec<u8>, Option<u16>) {
        let (response, done) = ecu.answer(&request.encode());
        (response.encode(), done)
    }

    #[test]
    fn a_write_lands_at_once_and_reads_back() {
        let ecu = Ecu::new().holding(0xf190, b"WVW".to_vec());
        let read = Request::ReadDataByIdentifier { did: 0xf190 };
        assert_eq!(answered(&ecu, &read), (b"\x62\xf1\x90WVW".to_vec(), None));
        let write = Request::WriteDataByIdentifier {
            did: 0xf190,
            data: b"XYZ",
        };
        assert_eq!(
            answered(&ecu, &write),
            (vec![0x6e, 0xf1, 0x90], Some(0xf190))
        );
        assert_eq!(ecu.held(0xf190).expect("held"), b"XYZ");
        let unknown = Request::ReadDataByIdentifier { did: 0x0001 };
        assert_eq!(answered(&ecu, &unknown), (vec![0x7f, 0x22, 0x31], None));
        let routine = Request::RoutineControl {
            control: 1,
            routine: 0xff00,
            data: &[],
        };
        assert_eq!(answered(&ecu, &routine), (vec![0x71, 1, 0xff, 0x00], None));
        assert_eq!(ecu.answer(&[0x10, 1]).0.encode(), [0x7f, 0x10, 0x11]);
    }

    #[test]
    fn a_download_lands_on_exit_in_the_blocks_the_ecu_sized() {
        let ecu = Ecu::new().in_blocks_of(6);
        let open = Request::RequestDownload {
            address: 0x0100,
            size: 10,
        };
        assert_eq!(answered(&ecu, &open), (vec![0x74, 0x20, 0, 6], None));
        for (block, data) in [(1u8, &b"abcd"[..]), (2, b"efgh"), (3, b"ij")] {
            let transfer = Request::TransferData { block, data };
            assert_eq!(answered(&ecu, &transfer), (vec![0x76, block], None));
        }
        assert_eq!(
            answered(&ecu, &Request::RequestTransferExit),
            (vec![0x77], Some(0x0100))
        );
        assert_eq!(ecu.held(0x0100).expect("held"), b"abcdefghij");
    }

    #[test]
    fn a_download_out_of_order_is_refused_with_the_code_that_says_so() {
        let ecu = Ecu::default().in_blocks_of(6);
        let transfer = |block, data: &'static [u8]| Request::TransferData { block, data };
        assert_eq!(answered(&ecu, &transfer(1, b"ab")).0, [0x7f, 0x36, 0x24]);
        assert_eq!(
            answered(&ecu, &Request::RequestTransferExit).0,
            [0x7f, 0x37, 0x24]
        );
        let open = Request::RequestDownload {
            address: 0x0100,
            size: 4,
        };
        answered(&ecu, &open);
        assert_eq!(answered(&ecu, &transfer(2, b"ab")).0, [0x7f, 0x36, 0x73]);
        assert_eq!(answered(&ecu, &transfer(1, b"abcde")).0, [0x7f, 0x36, 0x13]);
        assert_eq!(answered(&ecu, &transfer(1, b"abc")).0, [0x76, 1]);
        assert_eq!(answered(&ecu, &transfer(2, b"de")).0, [0x7f, 0x36, 0x31]);
        assert_eq!(
            answered(&ecu, &Request::RequestTransferExit).0,
            [0x7f, 0x37, 0x24]
        );
        assert!(ecu.held(0x0100).is_none(), "a short download does not land");
    }

    #[test]
    fn a_download_claiming_four_gibibytes_holds_only_what_arrived() {
        let ecu = Ecu::new().in_blocks_of(6);
        // The room the open download holds, its bytes' capacity.
        let room = |ecu: &Ecu| {
            ecu.download
                .locked()
                .as_ref()
                .map(|open| open.bytes.capacity())
        };
        let open = Request::RequestDownload {
            address: 0x0100,
            size: u32::MAX,
        };
        assert_eq!(answered(&ecu, &open), (vec![0x74, 0x20, 0, 6], None));
        assert_eq!(room(&ecu), Some(0), "nothing set aside before a block");
        let block = Request::TransferData {
            block: 1,
            data: b"abcd",
        };
        assert_eq!(answered(&ecu, &block), (vec![0x76, 1], None));
        let held = room(&ecu).expect("open");
        assert!((4..64).contains(&held), "{held} bytes set aside for four");
        assert_eq!(
            answered(&ecu, &Request::RequestTransferExit).0,
            [0x7f, 0x37, 0x24],
            "short of what it claimed, it does not land"
        );
    }
}

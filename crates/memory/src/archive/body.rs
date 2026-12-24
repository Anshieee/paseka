//! The stored bodies of originals and of their parts: raw, or deflated when that is shorter. A long
//! body goes to and from SQLite through its incremental blob I/O, one block at a time, so that
//! no copy of it stands beside the caller's bytes.

use std::io::{Read, Write};

use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::deflate::core::{CompressorOxide, create_comp_flags_from_zip_params};
use miniz_oxide::deflate::stream::deflate;
use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};
use rusqlite::blob::{Blob, ZeroBlob};
use rusqlite::{Connection, MAIN_DB, ToSql, Transaction};
use sha2::{Digest, Sha256};

use super::{Error, hex};

const DEFLATE_LEVEL: u8 = 6;
/// Bytes read or written at a time.
const BLOCK: usize = 16 * 1024;
/// Longest original whose body is made in memory and bound as one value, in one pass.
const SHORT: usize = 64 * 1024;

/// Stores the body of `bytes` in the row `insert` adds to `table`: `insert` gets the codec and the
/// value to bind to the column `body`, which must be the last one. Answers the row's number.
pub(super) fn store(
    tx: &Transaction<'_>,
    table: &str,
    bytes: &[u8],
    insert: impl FnOnce(&'static str, &dyn ToSql) -> Result<(), Error>,
) -> Result<i64, Error> {
    if bytes.len() <= SHORT {
        let packed = compress_to_vec(bytes, DEFLATE_LEVEL);
        if packed.len() < bytes.len() {
            insert("deflate", &packed)?;
        } else {
            insert("none", &bytes)?;
        }
        return Ok(tx.last_insert_rowid());
    }
    // The row is added with room for its body, whose length SQLite must know first.
    let packed = packed_len(bytes)?;
    let (codec, len) = packed.map_or(("none", bytes.len()), |len| ("deflate", len));
    insert(codec, &ZeroBlob(len as u64))?;
    let row = tx.last_insert_rowid();
    let mut body = tx.blob_open(MAIN_DB, table, "body", row, false)?;
    if packed.is_some() {
        pack(bytes, |block| {
            body.write_all(block).map_err(Error::Io)?;
            Ok(true)
        })?;
    } else {
        for block in bytes.chunks(BLOCK) {
            body.write_all(block).map_err(Error::Io)?;
        }
    }
    body.close()?;
    Ok(row)
}

/// The length of the deflated `bytes` when that is shorter than them.
fn packed_len(bytes: &[u8]) -> Result<Option<usize>, Error> {
    let mut len = 0;
    pack(bytes, |block| {
        len += block.len();
        Ok(len < bytes.len())
    })?;
    Ok((len < bytes.len()).then_some(len))
}

/// Gives the deflated `bytes` to `sink` in blocks, the same ones for the same bytes, until it
/// answers `false`.
fn pack(mut bytes: &[u8], mut sink: impl FnMut(&[u8]) -> Result<bool, Error>) -> Result<(), Error> {
    let flags = create_comp_flags_from_zip_params(DEFLATE_LEVEL.into(), 0, 0);
    let mut state = CompressorOxide::new(flags);
    let mut block = vec![0; BLOCK];
    loop {
        let step = deflate(&mut state, bytes, &mut block, MZFlush::Finish);
        bytes = &bytes[step.bytes_consumed..];
        let status = step
            .status
            .map_err(|e| Error::Io(std::io::Error::other(format!("deflate: {e:?}"))))?;
        if !sink(&block[..step.bytes_written])? || status == MZStatus::StreamEnd {
            return Ok(());
        }
    }
}

/// A stored body: its row in `table`, its codec, and the length and SHA-256 of the bytes it must
/// give back.
pub(super) struct Stored<'a> {
    pub(super) table: &'a str,
    pub(super) row: i64,
    pub(super) codec: &'a str,
    pub(super) len: u64,
    pub(super) sha: &'a str,
}

impl Stored<'_> {
    /// Gives the bytes of the body to `sink` in blocks. They are checked at the end: on an error
    /// the caller drops what `sink` got, never more than `len` bytes.
    pub(super) fn read(&self, conn: &Connection, mut sink: impl FnMut(&[u8])) -> Result<(), Error> {
        let mut hasher = Sha256::new();
        let mut total = 0;
        let mut take = |block: &[u8]| {
            total += block.len() as u64;
            if total > self.len {
                return Err(self.corrupt(format!("more bytes than the stored length {}", self.len)));
            }
            hasher.update(block);
            sink(block);
            Ok(())
        };
        let mut body = conn.blob_open(MAIN_DB, self.table, "body", self.row, true)?;
        match self.codec {
            "none" => {
                let mut block = vec![0; BLOCK];
                loop {
                    match body.read(&mut block).map_err(Error::Io)? {
                        0 => break,
                        n => take(&block[..n])?,
                    }
                }
            }
            "deflate" => self.unpack(&mut body, take)?,
            other => return Err(self.corrupt(format!("unknown codec {other}"))),
        }
        if total != self.len {
            return Err(self.corrupt(format!("{total} bytes, stored length {}", self.len)));
        }
        if hex(&hasher.finalize()) != self.sha {
            return Err(self.corrupt("SHA-256 does not match"));
        }
        Ok(())
    }

    /// Gives the inflated `body` to `take` in blocks.
    fn unpack(
        &self,
        body: &mut Blob<'_>,
        mut take: impl FnMut(&[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut state = InflateState::new_boxed(DataFormat::Raw);
        let (mut packed, mut block) = (vec![0; BLOCK], vec![0; BLOCK]);
        let (mut at, mut end) = (0, 0);
        loop {
            let step = inflate(&mut state, &packed[at..end], &mut block, MZFlush::None);
            at += step.bytes_consumed;
            take(&block[..step.bytes_written])?;
            match step.status {
                Ok(MZStatus::StreamEnd) => return Ok(()),
                Ok(_) if step.bytes_consumed + step.bytes_written > 0 => {}
                // Nothing moved: it waits for more of the body.
                Ok(_) | Err(MZError::Buf) if at == end => {
                    at = 0;
                    end = body.read(&mut packed).map_err(Error::Io)?;
                    if end == 0 {
                        return Err(self.corrupt("inflate: the body ends early"));
                    }
                }
                Ok(_) => return Err(self.corrupt("inflate: no progress")),
                Err(e) => return Err(self.corrupt(format!("inflate: {e:?}"))),
            }
        }
    }

    fn corrupt(&self, why: impl std::fmt::Display) -> Error {
        Error::Corrupt(format!("item {}: {why}", self.sha))
    }
}

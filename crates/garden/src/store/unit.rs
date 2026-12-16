//! One unit of work: the outermost starts with `BEGIN IMMEDIATE`, one inside it is a savepoint.

use std::ops::Deref;

use rusqlite::Connection;

use super::StoreError;

/// Where a unit of work sits: the outermost one is a transaction that takes the write lock at
/// `BEGIN IMMEDIATE`, an inner one a savepoint. A deferred transaction that reads first can fail
/// with `SQLITE_BUSY_SNAPSHOT` on its first write, without waiting, once another connection to
/// the store has committed.
#[derive(Clone, Copy)]
pub(super) enum Depth {
    Outer,
    Inner,
}

impl Depth {
    pub(super) fn begin(conn: &Connection) -> Result<Self, StoreError> {
        let depth = if conn.is_autocommit() {
            Self::Outer
        } else {
            Self::Inner
        };
        conn.execute_batch(match depth {
            Self::Outer => "BEGIN IMMEDIATE",
            Self::Inner => "SAVEPOINT unit",
        })?;
        Ok(depth)
    }

    pub(super) fn end(self, conn: &Connection) -> Result<(), StoreError> {
        Ok(conn.execute_batch(match self {
            Self::Outer => "COMMIT",
            Self::Inner => "RELEASE unit",
        })?)
    }

    pub(super) fn undo(self, conn: &Connection) -> Result<(), StoreError> {
        // SQLite ends the whole transaction itself on some failures; nothing is left to undo.
        if conn.is_autocommit() {
            return Ok(());
        }
        Ok(conn.execute_batch(match self {
            Self::Outer => "ROLLBACK",
            Self::Inner => "ROLLBACK TO unit; RELEASE unit",
        })?)
    }
}

/// A unit of work of one store method, rolled back when dropped before [`Unit::commit`].
pub(super) struct Unit<'c> {
    conn: &'c Connection,
    depth: Depth,
    open: bool,
}

impl<'c> Unit<'c> {
    pub(super) fn begin(conn: &'c Connection) -> Result<Self, StoreError> {
        Ok(Self {
            conn,
            depth: Depth::begin(conn)?,
            open: true,
        })
    }

    pub(super) fn commit(mut self) -> Result<(), StoreError> {
        self.depth.end(self.conn)?;
        self.open = false;
        Ok(())
    }
}

impl Deref for Unit<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.conn
    }
}

impl Drop for Unit<'_> {
    fn drop(&mut self) {
        if self.open {
            let _ = self.depth.undo(self.conn);
        }
    }
}

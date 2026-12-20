use crate::managed::blocking::{ManagedBlockingCheckpoint, ManagedCancellation};
use sha1::{Digest as _, Sha1};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub(crate) enum RetainedComponentSourceSpoolError {
    #[error("retained component source capacity is exhausted")]
    CapacityExceeded,
    #[error("temporary storage is full")]
    StorageFull,
    #[error("retained component source spool operation failed")]
    OperationFailed,
}

impl From<io::Error> for RetainedComponentSourceSpoolError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            kind if crate::download::is_storage_full(kind) => Self::StorageFull,
            _ => Self::OperationFailed,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub(crate) enum RetainedComponentSourceAppendError {
    #[error("retained component source append cancelled")]
    Cancelled,
    #[error("retained component source authentication failed")]
    SourceRejected,
    #[error(transparent)]
    Spool(#[from] RetainedComponentSourceSpoolError),
}

struct RetainedComponentSourceBudget {
    limit_bytes: u64,
    remaining_bytes: Mutex<u64>,
}

pub(crate) struct RetainedComponentSourceSpool {
    budget: RetainedComponentSourceBudget,
    state: Mutex<RetainedComponentSourceSpoolState>,
}

struct RetainedComponentSourceSpoolState {
    writes: crate::download::space::WriteBudget,
    file: File,
    high_water: u64,
    valid: bool,
}

pub(crate) struct RetainedComponentSourceAllocation {
    spool: Arc<RetainedComponentSourceSpool>,
    offset: u64,
    length: u64,
}

pub(crate) struct RetainedComponentSourceReader {
    spool: Arc<RetainedComponentSourceSpool>,
    offset: u64,
    length: u64,
    position: u64,
}

impl RetainedComponentSourceBudget {
    fn new(bytes: u64) -> Self {
        Self {
            limit_bytes: bytes,
            remaining_bytes: Mutex::new(bytes),
        }
    }

    fn try_reserve(&self, bytes: u64) -> Result<(), RetainedComponentSourceSpoolError> {
        let mut available = self
            .remaining_bytes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *available = available
            .checked_sub(bytes)
            .ok_or(RetainedComponentSourceSpoolError::CapacityExceeded)?;
        Ok(())
    }

    fn refund(&self, bytes: u64) -> Result<(), RetainedComponentSourceSpoolError> {
        let mut available = self
            .remaining_bytes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let refunded = available
            .checked_add(bytes)
            .ok_or(RetainedComponentSourceSpoolError::OperationFailed)?;
        if refunded > self.limit_bytes {
            return Err(RetainedComponentSourceSpoolError::OperationFailed);
        }
        *available = refunded;
        Ok(())
    }

    #[cfg(test)]
    fn available_bytes(&self) -> u64 {
        *self
            .remaining_bytes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl RetainedComponentSourceSpoolState {
    fn validate_integrity(&mut self) -> Result<(), RetainedComponentSourceSpoolError> {
        if !self.valid {
            return Err(RetainedComponentSourceSpoolError::OperationFailed);
        }
        let physical_length = match self.file.metadata() {
            Ok(metadata) => metadata.len(),
            Err(_) => {
                self.valid = false;
                return Err(RetainedComponentSourceSpoolError::OperationFailed);
            }
        };
        if physical_length != self.high_water {
            self.valid = false;
            return Err(RetainedComponentSourceSpoolError::OperationFailed);
        }
        Ok(())
    }

    fn poison(&mut self) {
        self.valid = false;
    }
}

impl RetainedComponentSourceSpool {
    pub(crate) fn new(bytes: u64) -> Result<Arc<Self>, RetainedComponentSourceSpoolError> {
        Ok(Arc::new(Self {
            budget: RetainedComponentSourceBudget::new(bytes),
            state: Mutex::new(RetainedComponentSourceSpoolState {
                writes: Default::default(),
                file: tempfile::tempfile()?,
                high_water: 0,
                valid: true,
            }),
        }))
    }

    pub(crate) fn append_authenticated<R>(
        self: &Arc<Self>,
        mut source: R,
        expected_size: u64,
        expected_sha1: [u8; 20],
        cancellation: &ManagedCancellation,
    ) -> Result<RetainedComponentSourceAllocation, RetainedComponentSourceAppendError>
    where
        R: Read + Seek,
    {
        if cancellation.is_cancelled() {
            return Err(RetainedComponentSourceAppendError::Cancelled);
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cancellation.is_cancelled() {
            return Err(RetainedComponentSourceAppendError::Cancelled);
        }
        state.validate_integrity()?;
        let RetainedComponentSourceSpoolState { writes, file, .. } = &mut *state;
        writes
            .admit(expected_size, || axial_fs::file_available_bytes(file))
            .map_err(RetainedComponentSourceSpoolError::from)?;
        self.budget.try_reserve(expected_size)?;
        if cancellation.is_cancelled() {
            self.budget.refund(expected_size)?;
            return Err(RetainedComponentSourceAppendError::Cancelled);
        }
        let offset = state.high_water;
        let Some(end) = offset.checked_add(expected_size) else {
            self.budget.refund(expected_size)?;
            return Err(RetainedComponentSourceSpoolError::OperationFailed.into());
        };
        if state.file.seek(SeekFrom::Start(offset)).is_err() {
            state.poison();
            self.budget.refund(expected_size)?;
            return Err(RetainedComponentSourceSpoolError::OperationFailed.into());
        }
        cancellation.checkpoint(ManagedBlockingCheckpoint::SourceSpool);

        if let Err(error) = copy_authenticated(
            &mut state.file,
            &mut source,
            expected_size,
            expected_sha1,
            cancellation,
        ) {
            self.rollback_provisional(&mut state, offset, expected_size)?;
            return Err(error);
        }
        if cancellation.is_cancelled() {
            self.rollback_provisional(&mut state, offset, expected_size)?;
            return Err(RetainedComponentSourceAppendError::Cancelled);
        }
        if let Err(error) = state.file.flush() {
            self.rollback_provisional(&mut state, offset, expected_size)?;
            return Err(RetainedComponentSourceSpoolError::from(error).into());
        }
        match state.file.metadata() {
            Ok(metadata) if metadata.len() == end => {}
            Ok(_) | Err(_) => {
                self.rollback_provisional(&mut state, offset, expected_size)?;
                return Err(RetainedComponentSourceSpoolError::OperationFailed.into());
            }
        }
        state.high_water = end;
        Ok(RetainedComponentSourceAllocation {
            spool: Arc::clone(self),
            offset,
            length: expected_size,
        })
    }

    fn rollback_provisional(
        &self,
        state: &mut RetainedComponentSourceSpoolState,
        offset: u64,
        reserved_bytes: u64,
    ) -> Result<(), RetainedComponentSourceSpoolError> {
        let rollback = (|| -> io::Result<()> {
            state.file.set_len(offset)?;
            state.file.seek(SeekFrom::Start(offset))?;
            state.file.flush()?;
            if state.file.metadata()?.len() != offset || state.high_water != offset {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "retained component source spool rollback could not be proven",
                ));
            }
            Ok(())
        })();
        if rollback.is_err() {
            state.poison();
            return Err(RetainedComponentSourceSpoolError::OperationFailed);
        }
        self.budget.refund(reserved_bytes)
    }

    #[cfg(test)]
    pub(crate) fn available_bytes(&self) -> u64 {
        self.budget.available_bytes()
    }
}

fn copy_authenticated(
    file: &mut File,
    source: &mut (impl Read + Seek),
    expected_size: u64,
    expected_sha1: [u8; 20],
    cancellation: &ManagedCancellation,
) -> Result<(), RetainedComponentSourceAppendError> {
    use RetainedComponentSourceAppendError::{Cancelled, SourceRejected};
    source.rewind().map_err(|_| SourceRejected)?;
    let mut hasher = Sha1::new();
    let mut remaining = expected_size;
    let mut chunk = [0_u8; 64 * 1024];
    loop {
        if cancellation.is_cancelled() {
            return Err(Cancelled);
        }
        let bound = remaining.saturating_add(1).min(chunk.len() as u64) as usize;
        let read = source
            .read(&mut chunk[..bound])
            .map_err(|_| SourceRejected)?;
        if read == 0 {
            break;
        }
        remaining = remaining.checked_sub(read as u64).ok_or(SourceRejected)?;
        if cancellation.is_cancelled() {
            return Err(Cancelled);
        }
        file.write_all(&chunk[..read])
            .map_err(RetainedComponentSourceSpoolError::from)?;
        hasher.update(&chunk[..read]);
    }
    if remaining != 0 || <[u8; 20]>::from(hasher.finalize()) != expected_sha1 {
        return Err(SourceRejected);
    }
    Ok(())
}

impl RetainedComponentSourceAllocation {
    pub(crate) fn retained_replay(&self) -> Self {
        Self {
            spool: Arc::clone(&self.spool),
            offset: self.offset,
            length: self.length,
        }
    }

    pub(crate) fn into_reader(
        self,
    ) -> Result<RetainedComponentSourceReader, RetainedComponentSourceSpoolError> {
        self.reader()
    }

    pub(crate) fn replay_reader(
        &self,
    ) -> Result<RetainedComponentSourceReader, RetainedComponentSourceSpoolError> {
        self.reader()
    }

    fn reader(&self) -> Result<RetainedComponentSourceReader, RetainedComponentSourceSpoolError> {
        let mut state = self
            .spool
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let end = self
            .offset
            .checked_add(self.length)
            .ok_or(RetainedComponentSourceSpoolError::OperationFailed)?;
        state.validate_integrity()?;
        if end > state.high_water {
            state.poison();
            return Err(RetainedComponentSourceSpoolError::OperationFailed);
        }
        drop(state);
        Ok(RetainedComponentSourceReader {
            spool: Arc::clone(&self.spool),
            offset: self.offset,
            length: self.length,
            position: 0,
        })
    }
}

impl Read for RetainedComponentSourceReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let remaining = self.length.saturating_sub(self.position);
        if remaining == 0 || output.is_empty() {
            return Ok(0);
        }
        let read_bound = usize::try_from(remaining.min(output.len() as u64)).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "retained component source read overflow",
            )
        })?;
        let mut state = self
            .spool
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.validate_integrity().map_err(io::Error::other)?;
        let offset = self.offset.checked_add(self.position).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "retained component source offset overflow",
            )
        })?;
        if let Err(error) = state.file.seek(SeekFrom::Start(offset)) {
            state.poison();
            return Err(error);
        }
        let read = match state.file.read(&mut output[..read_bound]) {
            Ok(read) => read,
            Err(error) => {
                state.poison();
                return Err(error);
            }
        };
        if read == 0 {
            state.poison();
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "retained component source spool ended inside an admitted allocation",
            ));
        }
        self.position = self.position.checked_add(read as u64).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "retained component source position overflow",
            )
        })?;
        Ok(read)
    }
}

impl Seek for RetainedComponentSourceReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let next = match position {
            SeekFrom::Start(position) => i128::from(position),
            SeekFrom::End(delta) => i128::from(self.length) + i128::from(delta),
            SeekFrom::Current(delta) => i128::from(self.position) + i128::from(delta),
        };
        if !(0..=i128::from(self.length)).contains(&next) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "retained component source seek escaped its allocation",
            ));
        }
        self.position = u64::try_from(next).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "retained component source seek overflow",
            )
        })?;
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn sha1(bytes: &[u8]) -> [u8; 20] {
        Sha1::digest(bytes).into()
    }

    fn append(
        spool: &Arc<RetainedComponentSourceSpool>,
        bytes: &[u8],
    ) -> RetainedComponentSourceAllocation {
        let cancellation = crate::managed::blocking::ManagedBlockingWorkers::new().cancellation();
        spool
            .append_authenticated(
                Cursor::new(bytes),
                bytes.len() as u64,
                sha1(bytes),
                &cancellation,
            )
            .expect("append authenticated component source")
    }

    fn read_all(allocation: &RetainedComponentSourceAllocation) -> Vec<u8> {
        let mut reader = allocation.replay_reader().expect("replay allocation");
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).expect("read allocation");
        bytes
    }

    #[test]
    fn admits_arbitrary_and_zero_length_authenticated_sources() {
        let bytes = b"component bytes that are not a JAR";
        let spool =
            RetainedComponentSourceSpool::new(bytes.len() as u64).expect("component source spool");

        let arbitrary = append(&spool, bytes);
        let empty = append(&spool, b"");

        assert_eq!(read_all(&arbitrary), bytes);
        assert!(read_all(&empty).is_empty());
        assert_eq!(spool.available_bytes(), 0);

        let zero_spool =
            RetainedComponentSourceSpool::new(0).expect("zero-capacity component source spool");
        assert!(read_all(&append(&zero_spool, b"")).is_empty());
        assert_eq!(zero_spool.available_bytes(), 0);
    }

    #[test]
    fn rejected_sources_rollback_bytes_budget_and_tail_position() {
        let first = b"first arbitrary component source";
        let tail = b"tail";
        let spool = RetainedComponentSourceSpool::new((first.len() + tail.len()) as u64)
            .expect("component source spool");
        let first_allocation = append(&spool, first);
        let available = spool.available_bytes();

        let cancellation = crate::managed::blocking::ManagedBlockingWorkers::new().cancellation();
        assert!(matches!(
            spool.append_authenticated(
                Cursor::new(tail),
                tail.len() as u64,
                [0; 20],
                &cancellation,
            ),
            Err(RetainedComponentSourceAppendError::SourceRejected)
        ));
        assert_eq!(spool.available_bytes(), available);
        assert!(matches!(
            spool.append_authenticated(
                Cursor::new(b"x"),
                tail.len() as u64,
                sha1(b"x"),
                &cancellation,
            ),
            Err(RetainedComponentSourceAppendError::SourceRejected)
        ));
        assert_eq!(spool.available_bytes(), available);
        assert!(matches!(
            spool.append_authenticated(
                Cursor::new(tail),
                tail.len() as u64 - 1,
                sha1(&tail[..tail.len() - 1]),
                &cancellation,
            ),
            Err(RetainedComponentSourceAppendError::SourceRejected)
        ));
        assert_eq!(spool.available_bytes(), available);

        let tail_allocation = append(&spool, tail);
        assert_eq!(spool.available_bytes(), 0);
        assert_eq!(read_all(&first_allocation), first);
        assert_eq!(read_all(&tail_allocation), tail);
    }

    #[test]
    fn adjacent_allocations_replay_and_seek_within_unequal_bounds() {
        let first = b"abc";
        let second = b"unequal adjacent component bytes";
        let spool = RetainedComponentSourceSpool::new((first.len() + second.len()) as u64)
            .expect("component source spool");
        let first_allocation = append(&spool, first);
        let second_allocation = append(&spool, second);

        let mut first_reader = first_allocation.into_reader().expect("first reader");
        assert!(
            first_reader
                .seek(SeekFrom::Start(first.len() as u64 + 1))
                .is_err()
        );
        assert!(first_reader.seek(SeekFrom::End(1)).is_err());
        let mut first_bytes = Vec::new();
        first_reader
            .read_to_end(&mut first_bytes)
            .expect("read first allocation");
        assert_eq!(first_bytes, first);

        let mut second_reader = second_allocation.into_reader().expect("second reader");
        second_reader
            .seek(SeekFrom::End(-5))
            .expect("seek second allocation");
        let mut suffix = Vec::new();
        second_reader
            .read_to_end(&mut suffix)
            .expect("read second allocation suffix");
        assert_eq!(suffix, &second[second.len() - 5..]);
    }

    #[test]
    fn physical_length_corruption_poisons_all_allocations_and_later_appends() {
        let first = b"first retained component allocation";
        let second = b"second retained component allocation";
        let later = b"later";
        let spool =
            RetainedComponentSourceSpool::new((first.len() + second.len() + later.len()) as u64)
                .expect("component source spool");
        let first_allocation = append(&spool, first);
        let second_allocation = append(&spool, second);
        let mut first_reader = first_allocation.into_reader().expect("first reader");
        let remaining_before_corruption = spool.available_bytes();

        {
            let state = spool
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state
                .file
                .set_len(state.high_water + 1)
                .expect("corrupt spool length");
        }

        assert!(first_reader.read(&mut [0]).is_err());
        assert!(second_allocation.into_reader().is_err());
        let cancellation = crate::managed::blocking::ManagedBlockingWorkers::new().cancellation();
        assert!(matches!(
            spool.append_authenticated(
                Cursor::new(later),
                later.len() as u64,
                sha1(later),
                &cancellation,
            ),
            Err(RetainedComponentSourceAppendError::Spool(_))
        ));
        assert_eq!(spool.available_bytes(), remaining_before_corruption);
    }
}

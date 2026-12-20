use std::io;
use std::time::{Duration, Instant};

const HEADROOM: u64 = 128 << 20;
const WINDOW: u64 = 8 << 20;

pub fn is_storage_full(kind: io::ErrorKind) -> bool {
    matches!(
        kind,
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
}

/// Keep room for the install journal, rollback and unrelated system writes.
/// An unavailable sample is not a full disk. Actual writes remain fallible.
pub fn has_install_space(available: u64, bytes: u64) -> bool {
    available
        .checked_sub(bytes)
        .is_some_and(|left| left >= HEADROOM)
}

pub(crate) fn require(available: Option<u64>, bytes: u64) -> io::Result<()> {
    if available.is_some_and(|free| !has_install_space(free, bytes)) {
        return Err(io::ErrorKind::StorageFull.into());
    }
    Ok(())
}

#[derive(Default)]
pub struct WriteBudget {
    window: Option<(Instant, u64)>,
}

impl WriteBudget {
    // Small transfers share the owning batch's sample. Recheck long streams
    // while they are being written, even if they are the only file in the batch.
    pub(super) fn write_chunk(
        &mut self,
        stage: &mut axial_fs::TransientStage,
        limit: u64,
        bytes: &[u8],
    ) -> io::Result<()> {
        if limit >= WINDOW {
            self.admit(bytes.len() as u64, || stage.available_bytes())?;
        }
        stage.write_all(bytes)
    }

    pub fn admit(&mut self, bytes: u64, sample: impl FnOnce() -> Option<u64>) -> io::Result<()> {
        let now = Instant::now();
        if let Some((at, left)) = &mut self.window
            && now.duration_since(*at) < Duration::from_millis(500)
            && bytes <= *left
        {
            *left -= bytes;
            return Ok(());
        }
        let available = sample();
        self.window = None;
        require(available, bytes)?;
        let credit = available.map_or(u64::MAX, |free| free.saturating_sub(HEADROOM));
        self.window = Some((now, credit.min(WINDOW).saturating_sub(bytes)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_imports_share_a_sample_and_new_pressure_stops_the_next_batch() {
        let mut writes = WriteBudget::default();
        let free = || Some(256 << 20);
        writes.admit(4096, free).unwrap();
        writes
            .admit((8 << 20) - 4096, || panic!("duplicate probe"))
            .unwrap();
        let refusal = writes.admit(4096, || Some(0)).unwrap_err();
        assert_eq!(refusal.kind(), io::ErrorKind::StorageFull);
        writes.admit(4096, free).unwrap();
        writes.window.as_mut().unwrap().0 -= Duration::from_secs(1);
        assert!(writes.admit(4096, || Some(128 << 20)).is_err());
        assert!(writes.admit(u64::MAX, free).is_err());
        writes.admit(4096, || None).unwrap();
    }
}

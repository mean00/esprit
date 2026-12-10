//! Crash-safe flash key-value NVM library for Esprit (`NeVerMind` / `lnNvm` counterpart).
//!
//! Provides the hardware-independent [`NvmCore`] engine over [`FlashBackend`] plus
//! the optional `bluepill` (`GD32` / `CH32` `FMC`) backend and exhaustive NOR-flash
//! power-loss / brownout unit tests.

#![cfg_attr(not(test), no_std)]

#[cfg(feature = "bluepill")]
pub mod bluepill;
#[cfg(feature = "bluepill")]
pub use bluepill::{FmcFlash, Nvm};

pub const LN_NVM_SECTOR_SIZE: u32 = 1024;
pub const LN_NVM_MAX_PAYLOAD: usize = 64;

const LN_NVM_ALLONES: u16 = 0xFFFF;
const LN_NVM_VALIDATED_OK: u16 = 0x0000;
const LN_NVM_ENTRY_SIZE: u32 = 8;
const LN_NVM_STATE_OFFSET: u32 = 4;
const LN_NVM_VALIDATED_OFFSET: u32 = 6;
const SECTOR_DATA_START: u32 = 4;
const GC_THRESHOLD_NUM: u32 = 9;
const GC_THRESHOLD_DEN: u32 = 10;

/// Reserved internal entry ID storing the 32-bit monotonic sector generation.
pub const INTERNAL_SEQ_ID: u16 = 0xFFFE;

/// Low-level NOR flash interface implemented by `FmcFlash` on hardware and
/// `MockNorFlash` in host unit tests.
pub trait FlashBackend {
    fn nb_sectors(&self) -> u32;
    fn read(&self, sector: u32, offset: u32, out: &mut [u8]) -> bool;
    fn write(&mut self, sector: u32, offset: u32, data: &[u8]) -> bool;
    fn erase_sector(&mut self, sector: u32) -> bool;
    fn is_erased(&self, sector: u32, from_offset: u32, len: u32) -> bool;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SectorState {
    Erased,
    Prep,
    Active,
    Error,
}

#[derive(Clone, Copy, Debug)]
struct NvmEntry {
    id: u16,
    size: u16,
    state: u16,
    validated: u16,
}

#[derive(Clone, Copy, Debug)]
struct SectorScan {
    /// Exclusive upper offset of verified committed entries (`<= write_index`).
    valid_end: u32,
    /// Next erased offset for appending (`0` if tail is dirty and requires GC first).
    write_index: u32,
    /// Monotonic sector generation (`0` for legacy C++ `NeVerMind` sectors).
    seq: u32,
    /// True if any torn state, uncommitted tail, or dirty tail byte was seen.
    needs_gc: bool,
}

pub struct NvmCore<B: FlashBackend> {
    backend: B,
    nb_sectors: u32,
    current_sector: Option<u32>,
    valid_end: u32,
    write_index: u32,
    seq: u32,
}

impl<B: FlashBackend> NvmCore<B> {
    pub const fn new(backend: B) -> Self {
        Self {
            backend,
            nb_sectors: 0,
            current_sector: None,
            valid_end: 0,
            write_index: 0,
            seq: 0,
        }
    }

    #[cfg(test)]
    pub fn backend(&self) -> &B {
        &self.backend
    }

    #[cfg(test)]
    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    fn read_sector(&self, sector: u32, offset: u32, out: &mut [u8]) -> bool {
        let Some(end) = offset.checked_add(out.len() as u32) else {
            return false;
        };
        if sector >= self.nb_sectors || end > LN_NVM_SECTOR_SIZE {
            return false;
        }
        self.backend.read(sector, offset, out)
    }

    fn write_sector(&mut self, sector: u32, offset: u32, data: &[u8]) -> bool {
        let Some(end) = offset.checked_add(data.len() as u32) else {
            return false;
        };
        if sector >= self.nb_sectors || end > LN_NVM_SECTOR_SIZE {
            return false;
        }
        self.backend.write(sector, offset, data)
    }

    fn erase_sector(&mut self, sector: u32) -> bool {
        if sector >= self.nb_sectors {
            return false;
        }
        self.backend.erase_sector(sector)
    }

    fn is_sector_erased(&self, sector: u32) -> bool {
        if sector >= self.nb_sectors {
            return false;
        }
        self.backend.is_erased(sector, 0, LN_NVM_SECTOR_SIZE)
    }

    fn is_tail_erased(&self, sector: u32, from_offset: u32) -> bool {
        if sector >= self.nb_sectors || from_offset > LN_NVM_SECTOR_SIZE {
            return false;
        }
        self.backend
            .is_erased(sector, from_offset, LN_NVM_SECTOR_SIZE - from_offset)
    }

    fn read_u16(&self, sector: u32, offset: u32) -> Option<u16> {
        let mut buf = [0u8; 2];
        self.read_sector(sector, offset, &mut buf)
            .then(|| u16::from_le_bytes(buf))
    }

    fn read_entry(&self, sector: u32, offset: u32) -> Option<NvmEntry> {
        let mut buf = [0u8; 8];
        if !self.read_sector(sector, offset, &mut buf) {
            return None;
        }
        Some(NvmEntry {
            id: u16::from_le_bytes([buf[0], buf[1]]),
            size: u16::from_le_bytes([buf[2], buf[3]]),
            state: u16::from_le_bytes([buf[4], buf[5]]),
            validated: u16::from_le_bytes([buf[6], buf[7]]),
        })
    }

    /// Writes only `(id, size)` (`offset + 0..4`), leaving `state` and `validated`
    /// untouched (`0xFFFF`) until commit / invalidation so no halfword is programmed twice.
    fn write_entry_id_size(&mut self, sector: u32, offset: u32, id: u16, size: u16) -> bool {
        let mut buf = [0u8; 4];
        buf[0..2].copy_from_slice(&id.to_le_bytes());
        buf[2..4].copy_from_slice(&size.to_le_bytes());
        self.write_sector(sector, offset, &buf)
    }

    /// Writes and commits a complete entry (`[id, size]`, `payload`, then `validated = 0`).
    fn append_raw_entry(&mut self, sector: u32, offset: u32, id: u16, data: &[u8]) -> Option<u32> {
        if data.is_empty() || data.len() > LN_NVM_MAX_PAYLOAD {
            return None;
        }
        let roundup = ((data.len() as u32) + 1) & !1;
        let next_offset = offset.checked_add(LN_NVM_ENTRY_SIZE + roundup)?;
        if next_offset > LN_NVM_SECTOR_SIZE {
            return None;
        }

        if !self.write_entry_id_size(sector, offset, id, data.len() as u16) {
            return None;
        }

        let mut padded = [0xFFu8; LN_NVM_MAX_PAYLOAD];
        padded[..data.len()].copy_from_slice(data);
        if !self.write_sector(
            sector,
            offset + LN_NVM_ENTRY_SIZE,
            &padded[..roundup as usize],
        ) {
            return None;
        }

        let zero = LN_NVM_VALIDATED_OK.to_le_bytes();
        if !self.write_sector(sector, offset + LN_NVM_VALIDATED_OFFSET, &zero) {
            return None;
        }

        Some(next_offset)
    }

    fn sector_state(&self, sector: u32) -> SectorState {
        let (Some(a), Some(b)) = (self.read_u16(sector, 0), self.read_u16(sector, 2)) else {
            return SectorState::Error;
        };
        match (a, b) {
            (0, LN_NVM_ALLONES) => SectorState::Prep,
            (0, 0) => SectorState::Active,
            (LN_NVM_ALLONES, LN_NVM_ALLONES) => SectorState::Erased,
            _ => SectorState::Error,
        }
    }

    fn set_sector_state(&mut self, sector: u32, state: SectorState) -> bool {
        let old = self.sector_state(sector);
        if old == state {
            return true;
        }
        let zero = [0u8; 2];
        match (old, state) {
            (SectorState::Erased, SectorState::Prep) => self.write_sector(sector, 0, &zero),
            (SectorState::Prep, SectorState::Active) => self.write_sector(sector, 2, &zero),
            _ => false,
        }
    }

    fn prepare_sector(&mut self, sector: u32) -> bool {
        self.erase_sector(sector) && self.set_sector_state(sector, SectorState::Prep)
    }

    /// Scans `sector`, stopping at the first uncommitted or malformed entry so a
    /// brownout-torn `size` field can never step into payload bytes.
    fn scan_sector(&self, sector: u32) -> Option<SectorScan> {
        if self.sector_state(sector) != SectorState::Active {
            return None;
        }

        let mut offset = SECTOR_DATA_START;
        let mut seq = 0u32;
        let mut needs_gc = false;
        let mut clean_sentinel = false;

        while offset + LN_NVM_ENTRY_SIZE <= LN_NVM_SECTOR_SIZE {
            let Some(entry) = self.read_entry(sector, offset) else {
                needs_gc = true;
                break;
            };

            if entry.id == LN_NVM_ALLONES {
                if self.is_tail_erased(sector, offset) {
                    clean_sentinel = true;
                } else {
                    needs_gc = true;
                }
                break;
            }

            if entry.id == 0 && entry.size == 0 && entry.state == 0 && entry.validated == 0 {
                if offset == SECTOR_DATA_START {
                    return None;
                }
                needs_gc = true;
                break;
            }

            if entry.id == 0 || entry.size == 0 || (entry.size as usize) > LN_NVM_MAX_PAYLOAD {
                needs_gc = true;
                break;
            }

            let roundup = ((entry.size as u32) + 1) & !1;
            let Some(next_offset) = offset.checked_add(LN_NVM_ENTRY_SIZE + roundup) else {
                needs_gc = true;
                break;
            };
            if next_offset > LN_NVM_SECTOR_SIZE {
                needs_gc = true;
                break;
            }

            // Stop at any uncommitted tail entry rather than trusting its `size` to skip ahead.
            if entry.validated != LN_NVM_VALIDATED_OK {
                needs_gc = true;
                break;
            }

            if entry.state != 0 && entry.state != LN_NVM_ALLONES {
                needs_gc = true;
            } else if entry.state == LN_NVM_ALLONES
                && entry.id == INTERNAL_SEQ_ID
                && entry.size == 4
            {
                let mut sb = [0u8; 4];
                if self.read_sector(sector, offset + LN_NVM_ENTRY_SIZE, &mut sb) {
                    seq = u32::from_le_bytes(sb);
                }
            }

            offset = next_offset;
        }

        if offset + LN_NVM_ENTRY_SIZE > LN_NVM_SECTOR_SIZE && !clean_sentinel {
            needs_gc = true;
        }

        Some(SectorScan {
            valid_end: offset,
            write_index: if clean_sentinel && !needs_gc {
                offset
            } else {
                0
            },
            seq,
            needs_gc,
        })
    }

    /// Scans `[from_offset .. limit_offset)` and returns the **LAST** valid committed
    /// entry matching `id` (latest-valid-wins).
    fn find_latest_in_range(
        &self,
        sector: u32,
        id: u16,
        from_offset: u32,
        limit_offset: u32,
    ) -> Option<(u32, NvmEntry)> {
        let mut offset = from_offset;
        let mut found: Option<(u32, NvmEntry)> = None;

        while offset + LN_NVM_ENTRY_SIZE <= limit_offset {
            let entry = self.read_entry(sector, offset)?;
            if entry.id == LN_NVM_ALLONES
                || entry.id == 0
                || entry.size == 0
                || (entry.size as usize) > LN_NVM_MAX_PAYLOAD
                || entry.validated != LN_NVM_VALIDATED_OK
            {
                break;
            }
            let roundup = ((entry.size as u32) + 1) & !1;
            let next_offset = offset.checked_add(LN_NVM_ENTRY_SIZE + roundup)?;
            if next_offset > limit_offset {
                break;
            }
            if entry.id == id && entry.state == LN_NVM_ALLONES {
                found = Some((offset, entry));
            }
            offset = next_offset;
        }
        found
    }

    fn find_entry(&self, id: u16) -> Option<(u32, NvmEntry)> {
        let sector = self.current_sector?;
        self.find_latest_in_range(sector, id, SECTOR_DATA_START, self.valid_end)
    }

    /// Invalidates all older active copies of `id` strictly before `before_offset`.
    fn invalidate_older_copies(&mut self, sector: u32, id: u16, before_offset: u32) {
        let zero = [0u8; 2];
        let mut offset = SECTOR_DATA_START;
        while offset + LN_NVM_ENTRY_SIZE <= before_offset {
            let Some(entry) = self.read_entry(sector, offset) else {
                break;
            };
            if entry.id == LN_NVM_ALLONES
                || entry.id == 0
                || entry.size == 0
                || (entry.size as usize) > LN_NVM_MAX_PAYLOAD
                || entry.validated != LN_NVM_VALIDATED_OK
            {
                break;
            }
            let roundup = ((entry.size as u32) + 1) & !1;
            let Some(next_offset) = offset.checked_add(LN_NVM_ENTRY_SIZE + roundup) else {
                break;
            };
            if next_offset > before_offset {
                break;
            }
            if entry.id == id && entry.state == LN_NVM_ALLONES {
                let _ = self.write_sector(sector, offset + LN_NVM_STATE_OFFSET, &zero);
            }
            offset = next_offset;
        }
    }

    /// Compacts all latest valid entries from `current_sector` into the next sector,
    /// switches active sector atomically, and erases the retired sector.
    pub fn garbage_collection(&mut self) -> bool {
        let Some(cur) = self.current_sector else {
            return false;
        };
        if self.nb_sectors < 2 {
            return false;
        }
        let other = (cur + 1) % self.nb_sectors;
        if !self.prepare_sector(other) {
            return false;
        }

        let next_seq = self.seq.saturating_add(1).max(1);
        let Some(mut write_offset) = self.append_raw_entry(
            other,
            SECTOR_DATA_START,
            INTERNAL_SEQ_ID,
            &next_seq.to_le_bytes(),
        ) else {
            let _ = self.erase_sector(other);
            return false;
        };

        let mut tmp = [0u8; LN_NVM_MAX_PAYLOAD];
        let mut offset = SECTOR_DATA_START;

        while offset + LN_NVM_ENTRY_SIZE <= self.valid_end {
            let Some(entry) = self.read_entry(cur, offset) else {
                break;
            };
            if entry.id == LN_NVM_ALLONES
                || entry.id == 0
                || entry.size == 0
                || (entry.size as usize) > LN_NVM_MAX_PAYLOAD
                || entry.validated != LN_NVM_VALIDATED_OK
            {
                break;
            }
            let size = entry.size as usize;
            let roundup = ((entry.size as u32) + 1) & !1;
            let Some(next_offset) = offset.checked_add(LN_NVM_ENTRY_SIZE + roundup) else {
                break;
            };
            if next_offset > self.valid_end {
                break;
            }

            let should_copy = entry.id != INTERNAL_SEQ_ID
                && entry.state == LN_NVM_ALLONES
                && self
                    .find_latest_in_range(cur, entry.id, next_offset, self.valid_end)
                    .is_none();

            if should_copy {
                if !self.read_sector(cur, offset + LN_NVM_ENTRY_SIZE, &mut tmp[..size]) {
                    let _ = self.erase_sector(other);
                    return false;
                }
                let Some(new_write_off) =
                    self.append_raw_entry(other, write_offset, entry.id, &tmp[..size])
                else {
                    let _ = self.erase_sector(other);
                    return false;
                };
                write_offset = new_write_off;
            }

            offset = next_offset;
        }

        if !self.set_sector_state(other, SectorState::Active) {
            let _ = self.erase_sector(other);
            return false;
        }

        self.current_sector = Some(other);
        self.valid_end = write_offset;
        self.write_index = write_offset;
        self.seq = next_seq;

        let _ = self.erase_sector(cur);
        true
    }

    pub fn init(&mut self) -> bool {
        self.nb_sectors = self.backend.nb_sectors();
        self.current_sector = None;
        self.valid_end = 0;
        self.write_index = 0;
        self.seq = 0;

        if self.nb_sectors == 0 {
            return false;
        }

        let mut winner: Option<(u32, SectorScan)> = None;
        for sec in 0..self.nb_sectors {
            if let Some(scan) = self.scan_sector(sec) {
                let take = match winner {
                    None => true,
                    Some((_, best)) => scan.seq > best.seq,
                };
                if take {
                    winner = Some((sec, scan));
                }
            }
        }

        let Some((win_sec, win_scan)) = winner else {
            return false;
        };

        // Erase any leftover Prep, Error, or superseded Active sectors from prior interruptions.
        for sec in 0..self.nb_sectors {
            if sec != win_sec && !self.is_sector_erased(sec) {
                let _ = self.erase_sector(sec);
            }
        }

        self.current_sector = Some(win_sec);
        self.valid_end = win_scan.valid_end;
        self.write_index = win_scan.write_index;
        self.seq = win_scan.seq;

        if win_scan.needs_gc && self.nb_sectors >= 2 && !self.garbage_collection() {
            self.write_index = 0;
        }

        true
    }

    pub fn init_or_format(&mut self) -> bool {
        if !self.init() {
            return self.format();
        }
        true
    }

    pub fn format(&mut self) -> bool {
        self.nb_sectors = self.backend.nb_sectors();
        self.current_sector = None;
        self.valid_end = 0;
        self.write_index = 0;
        if self.nb_sectors == 0 {
            return false;
        }

        for sec in 1..self.nb_sectors {
            if !self.is_sector_erased(sec) && !self.erase_sector(sec) {
                return false;
            }
        }

        if !self.prepare_sector(0) {
            return false;
        }
        let next_seq = self.seq.saturating_add(1).max(1);
        let Some(write_off) = self.append_raw_entry(
            0,
            SECTOR_DATA_START,
            INTERNAL_SEQ_ID,
            &next_seq.to_le_bytes(),
        ) else {
            return false;
        };
        if !self.set_sector_state(0, SectorState::Active) {
            return false;
        }

        self.current_sector = Some(0);
        self.valid_end = write_off;
        self.write_index = write_off;
        self.seq = next_seq;
        true
    }

    pub fn read(&self, id: u16, out: &mut [u8]) -> bool {
        if id == 0 || id >= INTERNAL_SEQ_ID || out.is_empty() {
            return false;
        }
        let Some(sector) = self.current_sector else {
            return false;
        };
        let Some((offset, entry)) = self.find_entry(id) else {
            return false;
        };
        if entry.size as usize != out.len() {
            return false;
        }
        self.read_sector(sector, offset + LN_NVM_ENTRY_SIZE, out)
    }

    pub fn write(&mut self, id: u16, data: &[u8]) -> bool {
        if id == 0 || id >= INTERNAL_SEQ_ID || data.is_empty() || data.len() > LN_NVM_MAX_PAYLOAD {
            return false;
        }
        if self.current_sector.is_none() && !self.init() {
            return false;
        }

        let roundup = ((data.len() as u32) + 1) & !1;
        let needed = LN_NVM_ENTRY_SIZE + roundup;
        let gc_limit = LN_NVM_SECTOR_SIZE * GC_THRESHOLD_NUM / GC_THRESHOLD_DEN;

        let needs_compaction = self.write_index == 0
            || self.write_index + needed >= gc_limit
            || self.write_index + needed > LN_NVM_SECTOR_SIZE
            || self
                .current_sector
                .is_none_or(|s| !self.is_tail_erased(s, self.write_index));

        if needs_compaction && !self.garbage_collection() {
            return false;
        }

        let Some(sector) = self.current_sector else {
            return false;
        };
        let new_offset = self.write_index;
        if new_offset == 0 || new_offset + needed > LN_NVM_SECTOR_SIZE {
            return false;
        }

        let Some(next_offset) = self.append_raw_entry(sector, new_offset, id, data) else {
            self.write_index = 0;
            let _ = self.garbage_collection();
            return false;
        };

        self.valid_end = next_offset;
        self.write_index = next_offset;

        self.invalidate_older_copies(sector, id, new_offset);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NUM_SECTORS: usize = 4;
    const SECTOR_BYTES: usize = LN_NVM_SECTOR_SIZE as usize;
    const WORDS_PER_SECTOR: usize = SECTOR_BYTES / 2;

    #[derive(Clone)]
    enum FaultRule {
        None,
        /// Fail every flash write/erase once `ops_executed >= max_ops` (sudden power cut).
        PowerCutAfter {
            max_ops: usize,
        },
        /// At exact operation `target_op`, tear the 16-bit halfword write by OR-ing `or_mask`
        /// (keeping bits at `1` as if brownout aborted programming mid-halfword) and cut power!
        TearHalfwordAt {
            target_op: usize,
            or_mask: u16,
        },
        /// At exact operation `target_op` (when it is an `erase_sector`), only erase the first
        /// `erased_bytes` of the sector and leave the rest un-erased, then cut power!
        PartialEraseAt {
            target_op: usize,
            erased_bytes: usize,
        },
    }

    /// Cycle-accurate NOR flash simulator enforcing hardware physics:
    /// - Bits only transition `1 -> 0` during programming (`0 -> 1` panics!).
    /// - Every 16-bit halfword may be programmed **at most once** between sector erases!
    #[derive(Clone)]
    struct MockNorFlash {
        bytes: [[u8; SECTOR_BYTES]; NUM_SECTORS],
        programmed: [[bool; WORDS_PER_SECTOR]; NUM_SECTORS],
        ops_executed: usize,
        fault: FaultRule,
        power_lost: bool,
    }

    impl MockNorFlash {
        fn new() -> Self {
            Self {
                bytes: [[0xFF; SECTOR_BYTES]; NUM_SECTORS],
                programmed: [[false; WORDS_PER_SECTOR]; NUM_SECTORS],
                ops_executed: 0,
                fault: FaultRule::None,
                power_lost: false,
            }
        }

        fn clear_faults_and_power_on(&mut self) {
            self.fault = FaultRule::None;
            self.power_lost = false;
            self.ops_executed = 0;
        }

        fn with_fault(&self, fault: FaultRule) -> Self {
            let mut copy = self.clone();
            copy.ops_executed = 0;
            copy.power_lost = false;
            copy.fault = fault;
            copy
        }

        fn count_active_sectors(&self) -> usize {
            (0..NUM_SECTORS)
                .filter(|&s| self.bytes[s][0..4] == [0, 0, 0, 0])
                .count()
        }

        fn write_halfword(&mut self, sector: usize, word_idx: usize, word: u16) -> bool {
            if self.power_lost {
                return false;
            }
            let cur_op = self.ops_executed;
            match self.fault {
                FaultRule::None => {}
                FaultRule::PowerCutAfter { max_ops } => {
                    if cur_op >= max_ops {
                        self.power_lost = true;
                        return false;
                    }
                }
                FaultRule::TearHalfwordAt { target_op, or_mask } => {
                    if cur_op == target_op {
                        let byte_off = word_idx * 2;
                        let old = u16::from_le_bytes([
                            self.bytes[sector][byte_off],
                            self.bytes[sector][byte_off + 1],
                        ]);
                        let torn = old & (word | or_mask);
                        self.bytes[sector][byte_off..byte_off + 2]
                            .copy_from_slice(&torn.to_le_bytes());
                        if torn != old {
                            self.programmed[sector][word_idx] = true;
                        }
                        self.ops_executed += 1;
                        self.power_lost = true;
                        return false;
                    }
                }
                FaultRule::PartialEraseAt { target_op, .. } => {
                    if cur_op >= target_op {
                        self.power_lost = true;
                        return false;
                    }
                }
            }

            assert!(
                !self.programmed[sector][word_idx],
                "NOR flash violation: double-programming halfword at sector={sector}, offset={:#x}",
                word_idx * 2
            );

            let byte_off = word_idx * 2;
            let old = u16::from_le_bytes([
                self.bytes[sector][byte_off],
                self.bytes[sector][byte_off + 1],
            ]);
            assert_eq!(
                old & word,
                word,
                "NOR flash violation: attempted 0->1 bit flip without erase at sector={sector}, offset={:#x} (old={old:#06x}, new={word:#06x})",
                byte_off
            );

            self.bytes[sector][byte_off..byte_off + 2].copy_from_slice(&word.to_le_bytes());
            self.programmed[sector][word_idx] = true;
            self.ops_executed += 1;
            true
        }
    }

    impl FlashBackend for MockNorFlash {
        fn nb_sectors(&self) -> u32 {
            NUM_SECTORS as u32
        }

        fn read(&self, sector: u32, offset: u32, out: &mut [u8]) -> bool {
            let s = sector as usize;
            let off = offset as usize;
            if s >= NUM_SECTORS || off + out.len() > SECTOR_BYTES {
                return false;
            }
            out.copy_from_slice(&self.bytes[s][off..off + out.len()]);
            true
        }

        fn write(&mut self, sector: u32, offset: u32, data: &[u8]) -> bool {
            let s = sector as usize;
            let off = offset as usize;
            assert_eq!(off & 1, 0, "unaligned write offset");
            assert_eq!(data.len() & 1, 0, "odd write byte length");
            if s >= NUM_SECTORS || off + data.len() > SECTOR_BYTES {
                return false;
            }
            for (i, pair) in data.chunks_exact(2).enumerate() {
                let word = u16::from_le_bytes([pair[0], pair[1]]);
                if !self.write_halfword(s, (off / 2) + i, word) {
                    return false;
                }
            }
            true
        }

        fn erase_sector(&mut self, sector: u32) -> bool {
            if self.power_lost {
                return false;
            }
            let s = sector as usize;
            if s >= NUM_SECTORS {
                return false;
            }
            let cur_op = self.ops_executed;
            match self.fault {
                FaultRule::None => {}
                FaultRule::PowerCutAfter { max_ops } => {
                    if cur_op >= max_ops {
                        self.power_lost = true;
                        return false;
                    }
                }
                FaultRule::TearHalfwordAt { target_op, .. } => {
                    if cur_op >= target_op {
                        self.power_lost = true;
                        return false;
                    }
                }
                FaultRule::PartialEraseAt {
                    target_op,
                    erased_bytes,
                } => {
                    if cur_op == target_op {
                        let n = erased_bytes.min(SECTOR_BYTES);
                        self.bytes[s][..n].fill(0xFF);
                        for w in 0..(n / 2) {
                            self.programmed[s][w] = false;
                        }
                        self.ops_executed += 1;
                        self.power_lost = true;
                        return false;
                    }
                }
            }

            self.bytes[s].fill(0xFF);
            self.programmed[s].fill(false);
            self.ops_executed += 1;
            true
        }

        fn is_erased(&self, sector: u32, from_offset: u32, len: u32) -> bool {
            let s = sector as usize;
            let off = from_offset as usize;
            let n = len as usize;
            if s >= NUM_SECTORS || off + n > SECTOR_BYTES {
                return false;
            }
            self.bytes[s][off..off + n].iter().all(|&b| b == 0xFF)
        }
    }

    fn reboot(mut flash: MockNorFlash) -> NvmCore<MockNorFlash> {
        flash.clear_faults_and_power_on();
        let mut nvm = NvmCore::new(flash);
        assert!(nvm.init_or_format());
        nvm
    }

    #[test]
    fn test_fresh_flash_init_and_format() {
        let mut nvm = NvmCore::new(MockNorFlash::new());
        assert!(!nvm.init(), "unformatted flash must fail init()");
        assert!(nvm.format());
        assert_eq!(nvm.backend().count_active_sectors(), 1);

        let mut buf = [0u8; 4];
        assert!(!nvm.read(33, &mut buf));

        let nvm2 = reboot(nvm.backend().clone());
        assert_eq!(nvm2.seq, 1);
    }

    #[test]
    fn test_read_write_sizes_and_invalid_inputs() {
        let mut nvm = reboot(MockNorFlash::new());

        // Forbidden IDs & invalid lengths
        assert!(!nvm.write(0, &[1, 2]));
        assert!(!nvm.write(INTERNAL_SEQ_ID, &[1, 2]));
        assert!(!nvm.write(0xFFFF, &[1, 2]));
        assert!(!nvm.write(5, &[]));
        assert!(!nvm.write(5, &[0xAB; LN_NVM_MAX_PAYLOAD + 1]));

        // Odd size (1 byte), f32 (4 bytes), calibration table (26 bytes), max payload (64 bytes)
        assert!(nvm.write(32, &[1]));
        assert!(nvm.write(33, &1.0125f32.to_le_bytes()));
        let cal_ac = [0x12u8; 26];
        let max_pay = [0x5Au8; LN_NVM_MAX_PAYLOAD];
        assert!(nvm.write(5, &cal_ac));
        assert!(nvm.write(10, &max_pay));

        let mut b1 = [0u8; 1];
        assert!(nvm.read(32, &mut b1));
        assert_eq!(b1, [1]);

        // Size mismatch must return false (used by `decalibrate()`)
        let mut wrong_len = [0u8; 2];
        assert!(!nvm.read(5, &mut wrong_len));

        // Reboot and verify all payloads survive identically
        let nvm = reboot(nvm.backend().clone());
        let mut f4 = [0u8; 4];
        let mut c26 = [0u8; 26];
        let mut m64 = [0u8; LN_NVM_MAX_PAYLOAD];
        assert!(nvm.read(33, &mut f4));
        assert_eq!(f32::from_le_bytes(f4), 1.0125f32);
        assert!(nvm.read(5, &mut c26));
        assert_eq!(c26, cal_ac);
        assert!(nvm.read(10, &mut m64));
        assert_eq!(m64, max_pay);
    }

    #[test]
    fn test_overwrites_decalibrate_and_garbage_collection_cycling() {
        let mut nvm = reboot(MockNorFlash::new());

        let mut expected = [[0u8; 26]; 4];
        // Perform 120 26-byte writes (~4,080 bytes > 4x sector capacity), cycling through all 4 sectors
        for step in 0..120u8 {
            let slot = (step as usize) % 4;
            let key_id = (slot as u16) + 5;
            let payload = [step.wrapping_mul(3).wrapping_add(1); 26];
            assert!(nvm.write(key_id, &payload), "write failed at step {step}");
            expected[slot] = payload;

            for check_slot in 0..=slot.min(3) {
                if step as usize >= check_slot {
                    let mut got = [0u8; 26];
                    assert!(nvm.read((check_slot as u16) + 5, &mut got));
                    assert_eq!(got, expected[check_slot]);
                }
            }
        }

        assert!(
            nvm.seq > 4,
            "must have rotated across multiple GC generations"
        );
        assert_eq!(nvm.backend().count_active_sectors(), 1);

        // Reboot and verify all 4 keys
        let mut nvm = reboot(nvm.backend().clone());
        for (slot, exp) in expected.iter().enumerate() {
            let mut got = [0u8; 26];
            assert!(nvm.read((slot as u16) + 5, &mut got));
            assert_eq!(&got, exp);
        }

        // Simulate `decalibrate()` overwriting 26-byte entry with 2-byte sentinel
        assert!(nvm.write(5, &[0xFF, 0xFF]));
        let mut got26 = [0u8; 26];
        assert!(!nvm.read(5, &mut got26));
    }

    #[test]
    fn test_legacy_cpp_nevermind_sector_compatibility() {
        let mut flash = MockNorFlash::new();
        // Manually lay out a C++ `NeVerMind` active sector 0 without `INTERNAL_SEQ_ID`:
        // Header: a = 0x0000, b = 0x0000 (Active)
        assert!(flash.write(0, 0, &[0, 0, 0, 0]));
        // Entry at offset 4: id = 33, size = 4, state = 0xFFFF (unprogrammed), validated = 0x0000
        let vref = 1.0086f32.to_le_bytes();
        assert!(flash.write(0, 4, &33u16.to_le_bytes()));
        assert!(flash.write(0, 6, &4u16.to_le_bytes()));
        assert!(flash.write(0, 12, &vref));
        assert!(flash.write(0, 10, &0u16.to_le_bytes()));

        let mut nvm = NvmCore::new(flash);
        assert!(nvm.init());
        assert_eq!(nvm.seq, 0);

        let mut out = [0u8; 4];
        assert!(nvm.read(33, &mut out));
        assert_eq!(f32::from_le_bytes(out), 1.0086f32);

        // Subsequent writes & GC upgrade cleanly from seq 0 -> 1
        assert!(nvm.write(5, &[0x42; 26]));
        assert!(nvm.garbage_collection());
        assert_eq!(nvm.seq, 1);
        assert!(nvm.read(33, &mut out));
        assert_eq!(f32::from_le_bytes(out), 1.0086f32);
    }

    #[test]
    fn test_interrupted_write_exhaustive_every_halfword_step() {
        let mut base_nvm = reboot(MockNorFlash::new());
        let old_ac = [0x11u8; 26];
        let keep_dc = [0x22u8; 26];
        let keep_vref = 0.995f32.to_le_bytes();
        let new_ac = [0x88u8; 26];

        assert!(base_nvm.write(5, &old_ac));
        assert!(base_nvm.write(6, &keep_dc));
        assert!(base_nvm.write(33, &keep_vref));

        let snapshot = base_nvm.backend().clone();

        // Measure exact halfword count of overwriting key 5
        let mut probe = NvmCore::new(snapshot.with_fault(FaultRule::None));
        assert!(probe.init());
        probe.backend_mut().ops_executed = 0;
        assert!(probe.write(5, &new_ac));
        let total_ops = probe.backend().ops_executed;
        assert!(total_ops >= 16);

        let mut saw_old = false;
        let mut saw_new = false;

        for cut in 0..=total_ops {
            let mut interrupted =
                NvmCore::new(snapshot.with_fault(FaultRule::PowerCutAfter { max_ops: cut }));
            assert!(interrupted.init());
            interrupted.backend_mut().ops_executed = 0;
            let _ = interrupted.write(5, &new_ac);

            // Cold reboot after sudden power loss at `cut`
            let mut recovered = reboot(interrupted.backend().clone());
            assert_eq!(recovered.backend().count_active_sectors(), 1);

            // Unrelated keys must NEVER be affected
            let mut dc = [0u8; 26];
            let mut vr = [0u8; 4];
            assert!(recovered.read(6, &mut dc), "lost key 6 at cut={cut}");
            assert_eq!(dc, keep_dc);
            assert!(recovered.read(33, &mut vr), "lost key 33 at cut={cut}");
            assert_eq!(vr, keep_vref);

            // Key 5 must strictly equal EITHER `old_ac` (before commit) OR `new_ac` (at/after commit)
            let mut ac = [0u8; 26];
            assert!(recovered.read(5, &mut ac), "lost key 5 at cut={cut}");
            if ac == old_ac {
                assert!(
                    !saw_new,
                    "monotonicity violated: reverted to old after new at cut={cut}"
                );
                saw_old = true;
            } else {
                assert_eq!(ac, new_ac, "corrupted payload at cut={cut}");
                saw_new = true;
            }

            // Must remain writable after recovery!
            let follow_up = [0xCCu8; 26];
            assert!(
                recovered.write(5, &follow_up),
                "post-recovery write failed at cut={cut}"
            );
            assert!(recovered.read(5, &mut ac));
            assert_eq!(ac, follow_up);
        }

        assert!(saw_old && saw_new);
    }

    #[test]
    fn test_brownout_torn_halfwords_on_id_size_validated_and_state() {
        let mut base = reboot(MockNorFlash::new());
        let old_val = [0x33u8; 16];
        let other_val = [0x77u8; 16];
        // Craft `new_val` with fake header-like bytes inside payload to ensure a torn `size`
        // can never trick `scan_sector` into reading payload bytes as a valid entry!
        let mut new_val = [0u8; 16];
        new_val[0..2].copy_from_slice(&6u16.to_le_bytes());
        new_val[2..4].copy_from_slice(&4u16.to_le_bytes());
        new_val[4..6].copy_from_slice(&0xFFFFu16.to_le_bytes());
        new_val[6..8].copy_from_slice(&0u16.to_le_bytes());
        new_val[8..16].fill(0xEE);

        assert!(base.write(6, &old_val));
        assert!(base.write(5, &other_val));
        let snap = base.backend().clone();

        // In `write(6, &new_val)` (16 bytes = 8 payload words; note `6 | 0xFFFE == 0xFFFE`!):
        // op 0 = id, op 1 = size, ops 2..=9 = payload, op 10 = validated, op 11 = old state invalidation.
        let cases: &[(usize, u16, &[u8; 16])] = &[
            (0, 0xFFFE, &old_val), // Torn `id` -> 0xFFFE (INTERNAL_SEQ_ID): uncommitted, must return old_val
            (0, 0x0FF0, &old_val), // Torn `id` -> 0x0FF6: uncommitted, must return old_val
            (1, 0x0002, &old_val), // Torn `size` -> small (2): stop-on-uncommitted prevents payload jump!
            (1, 0x7F00, &old_val), // Torn `size` -> huge (>64): rejected cleanly, returns old_val
            (10, 0x0080, &old_val), // Torn `validated` -> 0x0080 (!= 0): uncommitted, returns old_val!
            (11, 0x0F00, &new_val), // Torn `state` on old entry AFTER new committed: new_val MUST win!
        ];

        for &(target_op, or_mask, expected) in cases {
            let mut dut =
                NvmCore::new(snap.with_fault(FaultRule::TearHalfwordAt { target_op, or_mask }));
            assert!(dut.init());
            dut.backend_mut().ops_executed = 0;
            let _ = dut.write(6, &new_val);

            let mut rec = reboot(dut.backend().clone());
            let mut got6 = [0u8; 16];
            let mut got5 = [0u8; 16];
            assert!(
                rec.read(6, &mut got6),
                "failed read(6) for op={target_op}, mask={or_mask:#x}"
            );
            assert_eq!(
                &got6, expected,
                "mismatch for op={target_op}, mask={or_mask:#x}"
            );
            assert!(rec.read(5, &mut got5));
            assert_eq!(got5, other_val);

            // Subsequent writes must work cleanly
            assert!(rec.write(6, &[0x99; 16]));
        }
    }

    #[test]
    fn test_interrupted_garbage_collection_exhaustive_every_step_and_partial_erase() {
        let mut base = reboot(MockNorFlash::new());
        let v6 = [0x66u8; 40];
        let v7 = [0x77u8; 40];
        assert!(base.write(6, &v6));
        assert!(base.write(7, &v7));

        // Advance write_index right up to the 90% GC threshold so the next write triggers GC
        let mut last_v5 = [0x50u8; 64];
        assert!(base.write(5, &last_v5));
        while base.write_index + 72 < (LN_NVM_SECTOR_SIZE * 9 / 10) {
            last_v5[0] = last_v5[0].wrapping_add(1);
            assert!(base.write(5, &last_v5));
        }

        let snap = base.backend().clone();
        let trigger_v5 = [0xA5u8; 64];

        // Measure total ops of the GC-triggering write
        let mut probe = NvmCore::new(snap.with_fault(FaultRule::None));
        assert!(probe.init());
        let pre_gc_sector = probe.current_sector.unwrap();
        probe.backend_mut().ops_executed = 0;
        assert!(probe.write(5, &trigger_v5));
        assert_ne!(
            probe.current_sector.unwrap(),
            pre_gc_sector,
            "must have triggered GC"
        );
        let total_ops = probe.backend().ops_executed;

        // 1. Cut power at EVERY single step across the entire GC + write
        for cut in 0..=total_ops {
            let mut dut = NvmCore::new(snap.with_fault(FaultRule::PowerCutAfter { max_ops: cut }));
            assert!(dut.init());
            dut.backend_mut().ops_executed = 0;
            let _ = dut.write(5, &trigger_v5);

            let mut rec = reboot(dut.backend().clone());
            assert_eq!(
                rec.backend().count_active_sectors(),
                1,
                "dual active left at cut={cut}"
            );

            let mut g6 = [0u8; 40];
            let mut g7 = [0u8; 40];
            let mut g5 = [0u8; 64];
            assert!(rec.read(6, &mut g6), "lost key 6 during GC at cut={cut}");
            assert_eq!(g6, v6);
            assert!(rec.read(7, &mut g7), "lost key 7 during GC at cut={cut}");
            assert_eq!(g7, v7);
            assert!(rec.read(5, &mut g5), "lost key 5 during GC at cut={cut}");
            assert!(
                g5 == last_v5 || g5 == trigger_v5,
                "corrupted key 5 during GC at cut={cut}"
            );

            assert!(rec.write(6, &[0x12; 40]));
        }

        // 2. Specifically test power loss MID-ERASE of the retiring sector (first 256B erased, rest dirty,
        // and first 2B not yet erased so header still looks Active while body is half-erased!)
        for op in 0..total_ops {
            let mut dut = NvmCore::new(snap.with_fault(FaultRule::PartialEraseAt {
                target_op: op,
                erased_bytes: 512,
            }));
            assert!(dut.init());
            dut.backend_mut().ops_executed = 0;
            let _ = dut.write(5, &trigger_v5);
            if dut.backend().power_lost {
                let rec = reboot(dut.backend().clone());
                assert_eq!(rec.backend().count_active_sectors(), 1);
                let mut g6 = [0u8; 40];
                assert!(rec.read(6, &mut g6));
                assert_eq!(g6, v6);
            }
        }
    }

    #[test]
    fn test_dual_active_sector_wraparound_3_to_0() {
        let mut nvm = reboot(MockNorFlash::new());
        assert!(nvm.write(5, &[0x01; 20]));
        // Rotate active sector 0 -> 1 -> 2 -> 3
        for expected_sec in 1..=3 {
            assert!(nvm.garbage_collection());
            assert_eq!(nvm.current_sector, Some(expected_sec));
        }
        assert!(nvm.write(5, &[0x33; 20]));

        // Now current_sector == 3; next GC writes to sector 0!
        // Cut power right BEFORE `erase_sector(3)` (the very last op of `garbage_collection()`),
        // leaving BOTH sector 0 (`seq = 5`) and sector 3 (`seq = 4`) Active!
        let snap = nvm.backend().clone();
        let mut probe = NvmCore::new(snap.clone());
        assert!(probe.init());
        probe.backend_mut().ops_executed = 0;
        assert!(probe.garbage_collection());
        let gc_ops = probe.backend().ops_executed;

        let mut interrupted = NvmCore::new(snap.with_fault(FaultRule::PowerCutAfter {
            max_ops: gc_ops - 1,
        }));
        assert!(interrupted.init());
        interrupted.backend_mut().ops_executed = 0;
        let _ = interrupted.garbage_collection();
        assert_eq!(interrupted.backend().count_active_sectors(), 2);

        // Reboot must pick sector 0 (`seq = 5`) and erase sector 3!
        let rec = reboot(interrupted.backend().clone());
        assert_eq!(rec.current_sector, Some(0));
        assert_eq!(rec.seq, 5);
        assert_eq!(rec.backend().count_active_sectors(), 1);
        let mut out = [0u8; 20];
        assert!(rec.read(5, &mut out));
        assert_eq!(out, [0x33; 20]);
    }

    #[test]
    fn test_double_fault_power_cut_during_write_then_power_cut_during_recovery_gc() {
        let mut base = reboot(MockNorFlash::new());
        let val_a = [0xA1u8; 26];
        let val_b = [0xB2u8; 26];
        assert!(base.write(5, &val_a));
        assert!(base.write(6, &val_b));

        // 1st fault: cut power mid-write of key 5 (`max_ops = 5` leaves uncommitted tail in sector 0)
        let mut first_crash = NvmCore::new(
            base.backend()
                .with_fault(FaultRule::PowerCutAfter { max_ops: 5 }),
        );
        assert!(first_crash.init());
        first_crash.backend_mut().ops_executed = 0;
        assert!(!first_crash.write(5, &[0xFF; 26]));

        let dirty_snap = first_crash.backend().clone();

        // Measure how many ops `init()`'s automatic recovery GC performs
        let mut probe_rec = NvmCore::new(dirty_snap.with_fault(FaultRule::None));
        assert!(probe_rec.init());
        let rec_ops = probe_rec.backend().ops_executed;
        assert!(rec_ops > 10, "init() must run recovery GC on dirty tail");

        // 2nd fault: cut power at EVERY step during `init()`'s recovery GC, then reboot cleanly!
        for cut in 0..=rec_ops {
            let mut second_crash =
                NvmCore::new(dirty_snap.with_fault(FaultRule::PowerCutAfter { max_ops: cut }));
            let _ = second_crash.init();

            let final_nvm = reboot(second_crash.backend().clone());
            assert_eq!(final_nvm.backend().count_active_sectors(), 1);
            let mut got_a = [0u8; 26];
            let mut got_b = [0u8; 26];
            assert!(
                final_nvm.read(5, &mut got_a),
                "lost key 5 after double fault at cut={cut}"
            );
            assert_eq!(got_a, val_a);
            assert!(
                final_nvm.read(6, &mut got_b),
                "lost key 6 after double fault at cut={cut}"
            );
            assert_eq!(got_b, val_b);
        }
    }

    #[test]
    fn test_interrupted_format_never_resurrects_stale_sectors() {
        let mut nvm = reboot(MockNorFlash::new());
        assert!(nvm.write(5, &[0x44; 26]));
        // Rotate to sector 1 so sector 1 is Active (`seq = 2`)
        assert!(nvm.garbage_collection());
        assert_eq!(nvm.current_sector, Some(1));

        let snap = nvm.backend().clone();
        let mut probe = NvmCore::new(snap.clone());
        assert!(probe.init());
        probe.backend_mut().ops_executed = 0;
        assert!(probe.format());
        let fmt_ops = probe.backend().ops_executed;

        for cut in 0..=fmt_ops {
            let mut dut = NvmCore::new(snap.with_fault(FaultRule::PowerCutAfter { max_ops: cut }));
            assert!(dut.init());
            dut.backend_mut().ops_executed = 0;
            let _ = dut.format();

            let rec = reboot(dut.backend().clone());
            assert_eq!(rec.backend().count_active_sectors(), 1);
            let mut buf = [0u8; 26];
            if cut == 0 {
                // Interrupted before erasing sector 1: old valid data in sector 1 still intact!
                assert!(rec.read(5, &mut buf));
                assert_eq!(buf, [0x44; 26]);
            } else {
                // Once sector 1 was erased, format completes cleanly on reboot with empty store
                assert!(!rec.read(5, &mut buf));
            }
        }
    }
}

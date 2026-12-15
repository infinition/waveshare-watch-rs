// SD Card storage and MP3 track reader via SPI3 + embedded-sdmmc
// Supports standard MBR, superfloppy (raw FAT32/FAT16 at sector 0), and GPT FAT32 cards.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use embedded_hal::delay::DelayNs;
use embedded_hal::spi::SpiDevice;
use embedded_sdmmc::{
    Block, BlockCount, BlockDevice, BlockIdx, Mode, RawDirectory, RawFile, RawVolume, SdCard,
    SdCardError, ShortFileName, TimeSource, Timestamp, VolumeIdx, VolumeManager,
};
use esp_println::println;

pub struct DummyTimeSource;

impl TimeSource for DummyTimeSource {
    fn get_timestamp(&self) -> Timestamp {
        Timestamp::from_calendar(2026, 1, 1, 12, 0, 0).unwrap()
    }
}

/// Transparent BlockDevice adapter that lets embedded-sdmmc mount:
/// 1. Standard MBR FAT16/FAT32 cards (pass-through)
/// 2. Superfloppy cards (raw FAT32/FAT16 boot sector at LBA 0 without an MBR)
/// 3. GPT-partitioned cards (synthesizes a virtual MBR pointing to the first data partition)
pub struct FlexibleSdDevice<D: BlockDevice> {
    inner: D,
    virtual_mbr: Option<[u8; 512]>,
    shift_by_one: bool,
}

impl<D: BlockDevice> FlexibleSdDevice<D> {
    pub fn wrap(inner: D) -> Result<Self, D::Error> {
        let mut blk0 = [Block::new()];
        inner.read(&mut blk0, BlockIdx(0), "probe_lba0")?;
        let b = &blk0[0].contents;
        let total_blocks = inner.num_blocks().map(|c| c.0).unwrap_or(0);

        // Case 1: Superfloppy (raw FAT32 or FAT16 boot sector directly at LBA 0)
        let is_fat32_vbr = &b[82..87] == b"FAT32";
        let is_fat16_vbr = &b[54..57] == b"FAT";
        if (b[0] == 0xEB || b[0] == 0xE9) && b[510] == 0x55 && b[511] == 0xAA && (is_fat32_vbr || is_fat16_vbr) {
            let ptype = if is_fat32_vbr { 0x0C } else { 0x06 };
            println!("[SD] Superfloppy {} detected at LBA 0 (synthesizing virtual MBR)", if is_fat32_vbr { "FAT32" } else { "FAT16" });
            return Ok(Self {
                inner,
                virtual_mbr: Some(build_virtual_mbr(ptype, 1, total_blocks)),
                shift_by_one: true,
            });
        }

        // Case 2: GPT protective MBR (partition 0 type == 0xEE)
        if b[510] == 0x55 && b[511] == 0xAA && b[450] == 0xEE {
            let mut blk1 = [Block::new()];
            if inner.read(&mut blk1, BlockIdx(1), "gpt_hdr").is_ok()
                && &blk1[0].contents[0..8] == b"EFI PART"
            {
                let part_lba = u64::from_le_bytes([
                    blk1[0].contents[72], blk1[0].contents[73], blk1[0].contents[74], blk1[0].contents[75],
                    blk1[0].contents[76], blk1[0].contents[77], blk1[0].contents[78], blk1[0].contents[79],
                ]) as u32;
                let mut pblk = [Block::new()];
                if inner.read(&mut pblk, BlockIdx(part_lba), "gpt_ents").is_ok() {
                    // Check first 4 GPT partition entries (128 bytes each in a 512-byte sector)
                    for i in 0..4 {
                        let off = i * 128;
                        let ent = &pblk[0].contents[off..off + 128];
                        let first_lba = u64::from_le_bytes([
                            ent[32], ent[33], ent[34], ent[35], ent[36], ent[37], ent[38], ent[39],
                        ]) as u32;
                        let last_lba = u64::from_le_bytes([
                            ent[40], ent[41], ent[42], ent[43], ent[44], ent[45], ent[46], ent[47],
                        ]) as u32;
                        if first_lba > 0 && last_lba > first_lba {
                            // Verify it's a FAT partition before selecting it (skip EFI system if non-FAT or pick FAT32)
                            let mut vbr = [Block::new()];
                            if inner.read(&mut vbr, BlockIdx(first_lba), "gpt_vbr").is_ok() {
                                let vb = &vbr[0].contents;
                                let fat32 = &vb[82..87] == b"FAT32";
                                let fat16 = &vb[54..57] == b"FAT";
                                if fat32 || fat16 {
                                    let ptype = if fat32 { 0x0C } else { 0x06 };
                                    let count = last_lba - first_lba + 1;
                                    println!("[SD] GPT {} partition found at LBA {} ({} blocks)", if fat32 { "FAT32" } else { "FAT16" }, first_lba, count);
                                    return Ok(Self {
                                        inner,
                                        virtual_mbr: Some(build_virtual_mbr(ptype, first_lba, count)),
                                        shift_by_one: false,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        // Case 3: Standard MBR pass-through
        Ok(Self {
            inner,
            virtual_mbr: None,
            shift_by_one: false,
        })
    }
}

fn build_virtual_mbr(part_type: u8, lba_start: u32, num_blocks: u32) -> [u8; 512] {
    let mut mbr = [0u8; 512];
    let p0 = 446;
    mbr[p0] = 0x00; // status: valid non-bootable
    mbr[p0 + 4] = part_type;
    mbr[p0 + 8..p0 + 12].copy_from_slice(&lba_start.to_le_bytes());
    mbr[p0 + 12..p0 + 16].copy_from_slice(&num_blocks.to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xAA;
    mbr
}

impl<D: BlockDevice> BlockDevice for FlexibleSdDevice<D> {
    type Error = D::Error;

    fn read(
        &self,
        blocks: &mut [Block],
        start_block_idx: BlockIdx,
        reason: &str,
    ) -> Result<(), Self::Error> {
        if let Some(ref mbr) = self.virtual_mbr {
            if start_block_idx.0 == 0 {
                if !blocks.is_empty() {
                    blocks[0].contents.copy_from_slice(mbr);
                }
                if blocks.len() > 1 {
                    let next_lba = if self.shift_by_one { 0 } else { 1 };
                    self.inner
                        .read(&mut blocks[1..], BlockIdx(next_lba), reason)?;
                }
                return Ok(());
            }
            if self.shift_by_one {
                return self
                    .inner
                    .read(blocks, BlockIdx(start_block_idx.0 - 1), reason);
            }
        }
        self.inner.read(blocks, start_block_idx, reason)
    }

    fn write(&self, blocks: &[Block], start_block_idx: BlockIdx) -> Result<(), Self::Error> {
        if self.virtual_mbr.is_some() && start_block_idx.0 == 0 {
            return Ok(());
        }
        if self.shift_by_one && start_block_idx.0 > 0 {
            return self.inner.write(blocks, BlockIdx(start_block_idx.0 - 1));
        }
        self.inner.write(blocks, start_block_idx)
    }

    fn num_blocks(&self) -> Result<BlockCount, Self::Error> {
        let n = self.inner.num_blocks()?;
        Ok(if self.shift_by_one {
            BlockCount(n.0.saturating_add(1))
        } else {
            n
        })
    }
}

#[derive(Clone)]
pub struct TrackEntry {
    pub display_name: String,
    pub short_name: ShortFileName,
    pub in_mp3_dir: bool,
    pub size_bytes: u32,
}

pub struct SdStorage<SPI, DELAY>
where
    SPI: SpiDevice,
    DELAY: DelayNs,
{
    volume_mgr: VolumeManager<FlexibleSdDevice<SdCard<SPI, DELAY>>, DummyTimeSource>,
    _volume: RawVolume,
    root_dir: RawDirectory,
    mp3_dir: Option<RawDirectory>,
    tracks: Vec<TrackEntry>,
    open_file: Option<RawFile>,
    open_size: u32,
    bytes_read: u32,
    card_mb: u64,
}

impl<SPI, DELAY> SdStorage<SPI, DELAY>
where
    SPI: SpiDevice,
    DELAY: DelayNs,
{
    /// Mount SD card (MBR, superfloppy, or GPT FAT32) and scan /MP3, /mp3, or / for .mp3 files.
    pub fn mount(
        sd_card: SdCard<SPI, DELAY>,
    ) -> Result<Self, embedded_sdmmc::Error<SdCardError>> {
        let size = sd_card
            .num_bytes()
            .map_err(embedded_sdmmc::Error::DeviceError)?;
        let card_mb = size / (1024 * 1024);

        let wrapped =
            FlexibleSdDevice::wrap(sd_card).map_err(embedded_sdmmc::Error::DeviceError)?;
        let mut volume_mgr = VolumeManager::new(wrapped, DummyTimeSource);
        let volume = volume_mgr.open_raw_volume(VolumeIdx(0))?;
        let root_dir = volume_mgr.open_root_dir(volume)?;

        let mp3_dir = volume_mgr
            .open_dir(root_dir, "MP3")
            .ok()
            .or_else(|| volume_mgr.open_dir(root_dir, "mp3").ok());

        let mut tracks = Vec::new();

        // Scan root directory first, then /MP3 subdirectory if present
        let _ = volume_mgr.iterate_dir(root_dir, |entry| {
            if !entry.attributes.is_directory() && is_mp3_ext(entry.name.extension()) {
                let base = core::str::from_utf8(entry.name.base_name())
                    .unwrap_or("TRACK")
                    .trim();
                let ext = core::str::from_utf8(entry.name.extension())
                    .unwrap_or("MP3")
                    .trim();
                tracks.push(TrackEntry {
                    display_name: format!("{}.{}", base, ext),
                    short_name: entry.name.clone(),
                    in_mp3_dir: false,
                    size_bytes: entry.size,
                });
            }
        });

        if let Some(dir) = mp3_dir {
            let _ = volume_mgr.iterate_dir(dir, |entry| {
                if !entry.attributes.is_directory() && is_mp3_ext(entry.name.extension()) {
                    let base = core::str::from_utf8(entry.name.base_name())
                        .unwrap_or("TRACK")
                        .trim();
                    let ext = core::str::from_utf8(entry.name.extension())
                        .unwrap_or("MP3")
                        .trim();
                    tracks.push(TrackEntry {
                        display_name: format!("{}.{}", base, ext),
                        short_name: entry.name.clone(),
                        in_mp3_dir: true,
                        size_bytes: entry.size,
                    });
                }
            });
        }

        Ok(Self {
            volume_mgr,
            _volume: volume,
            root_dir,
            mp3_dir,
            tracks,
            open_file: None,
            open_size: 0,
            bytes_read: 0,
            card_mb,
        })
    }

    pub fn card_mb(&self) -> u64 {
        self.card_mb
    }

    pub fn tracks(&self) -> &[TrackEntry] {
        &self.tracks
    }

    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }

    pub fn track_name(&self, idx: usize) -> Option<&str> {
        self.tracks.get(idx).map(|t| t.display_name.as_str())
    }

    pub fn close_track(&mut self) {
        if let Some(f) = self.open_file.take() {
            let _ = self.volume_mgr.close_file(f);
        }
        self.open_size = 0;
        self.bytes_read = 0;
    }

    pub fn open_track(&mut self, idx: usize) -> bool {
        self.close_track();
        let Some(entry) = self.tracks.get(idx).cloned() else {
            return false;
        };
        let dir = if entry.in_mp3_dir {
            match self.mp3_dir {
                Some(d) => d,
                None => return false,
            }
        } else {
            self.root_dir
        };

        let Ok(file) = self
            .volume_mgr
            .open_file_in_dir(dir, &entry.short_name, Mode::ReadOnly)
        else {
            return false;
        };

        let size = self.volume_mgr.file_length(file).unwrap_or(entry.size_bytes);
        self.open_file = Some(file);
        self.open_size = size;
        self.bytes_read = 0;
        true
    }

    pub fn read_chunk(&mut self, buf: &mut [u8]) -> usize {
        let Some(file) = self.open_file else {
            return 0;
        };
        match self.volume_mgr.read(file, buf) {
            Ok(n) => {
                self.bytes_read = self.bytes_read.saturating_add(n as u32);
                n
            }
            Err(_) => 0,
        }
    }

    pub fn progress_percent(&self) -> u8 {
        if self.open_size == 0 {
            return 0;
        }
        ((self.bytes_read as u64 * 100) / self.open_size as u64).min(100) as u8
    }

    pub fn is_open(&self) -> bool {
        self.open_file.is_some()
    }
}

fn is_mp3_ext(ext: &[u8]) -> bool {
    let trimmed = core::str::from_utf8(ext).unwrap_or("").trim();
    trimmed.eq_ignore_ascii_case("MP3")
}

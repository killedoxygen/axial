use std::io::Read;
use std::path::Path;

const CPU_TYPE_ARM64: u32 = 0x0100_000c;
const MACH_O_HEADER_READ_LIMIT: u64 = 4096;
const MAX_FAT_ARCHES: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum MachOArm64Compatibility {
    HasArm64Slice,
    LacksArm64Slice,
    UnknownCompatible,
}

#[derive(Clone, Copy)]
enum Endian {
    Big,
    Little,
}

pub(super) fn requires_rosetta(binary: impl FnOnce() -> MachOArm64Compatibility) -> bool {
    // Recheck on each retry so installation takes effect without restarting Axial.
    rosetta_required(
        std::env::consts::OS,
        std::env::consts::ARCH,
        || Path::new("/Library/Apple/usr/share/rosetta/rosetta").is_file(),
        binary,
    )
}

pub(super) fn binary_requires_rosetta(path: &Path) -> bool {
    requires_rosetta(|| mach_o_arm64_compatibility_for_path(path))
}

pub(super) fn rosetta_required(
    os: &str,
    arch: &str,
    present: impl FnOnce() -> bool,
    binary: impl FnOnce() -> MachOArm64Compatibility,
) -> bool {
    os == "macos"
        && arch == "aarch64"
        && !present()
        && binary() == MachOArm64Compatibility::LacksArm64Slice
}

pub(super) fn parse_mach_o_arm64_compatibility(bytes: &[u8]) -> MachOArm64Compatibility {
    for endian in [Endian::Big, Endian::Little] {
        match read_u32(bytes, 0, endian) {
            Some(0xfeed_facf | 0xfeed_face) => return parse_thin_mach_o(bytes, endian),
            Some(0xcafe_babe) => return parse_fat_mach_o(bytes, endian, 20),
            Some(0xcafe_babf) => return parse_fat_mach_o(bytes, endian, 32),
            _ => {}
        }
    }
    MachOArm64Compatibility::UnknownCompatible
}

pub(super) fn is_rosetta_exec_error(error: &std::io::Error) -> bool {
    const ENOEXEC: i32 = 8;
    const EBADARCH: i32 = 86;
    cfg!(target_os = "macos") && matches!(error.raw_os_error(), Some(ENOEXEC | EBADARCH))
}

fn mach_o_arm64_compatibility_for_path(path: &Path) -> MachOArm64Compatibility {
    let Ok(file) = std::fs::File::open(path) else {
        return MachOArm64Compatibility::UnknownCompatible;
    };
    let mut bytes = Vec::new();
    if file
        .take(MACH_O_HEADER_READ_LIMIT)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return MachOArm64Compatibility::UnknownCompatible;
    }
    parse_mach_o_arm64_compatibility(&bytes)
}

fn parse_thin_mach_o(bytes: &[u8], endian: Endian) -> MachOArm64Compatibility {
    let Some(cputype) = read_u32(bytes, 4, endian) else {
        return MachOArm64Compatibility::UnknownCompatible;
    };
    if cputype == CPU_TYPE_ARM64 {
        MachOArm64Compatibility::HasArm64Slice
    } else {
        MachOArm64Compatibility::LacksArm64Slice
    }
}

fn parse_fat_mach_o(
    bytes: &[u8],
    endian: Endian,
    arch_entry_size: usize,
) -> MachOArm64Compatibility {
    let Some(count) = read_u32(bytes, 4, endian) else {
        return MachOArm64Compatibility::UnknownCompatible;
    };
    let Ok(count) = usize::try_from(count) else {
        return MachOArm64Compatibility::UnknownCompatible;
    };
    if count == 0 || count > MAX_FAT_ARCHES {
        return MachOArm64Compatibility::UnknownCompatible;
    }
    let Some(table_len) = arch_entry_size
        .checked_mul(count)
        .and_then(|size| size.checked_add(8))
    else {
        return MachOArm64Compatibility::UnknownCompatible;
    };
    if bytes.len() < table_len {
        return MachOArm64Compatibility::UnknownCompatible;
    }

    for index in 0..count {
        let offset = 8 + index * arch_entry_size;
        let Some(cputype) = read_u32(bytes, offset, endian) else {
            return MachOArm64Compatibility::UnknownCompatible;
        };
        if cputype == CPU_TYPE_ARM64 {
            return MachOArm64Compatibility::HasArm64Slice;
        }
    }

    MachOArm64Compatibility::LacksArm64Slice
}

fn read_u32(bytes: &[u8], offset: usize, endian: Endian) -> Option<u32> {
    let raw = bytes.get(offset..offset.checked_add(4)?)?;
    let raw: [u8; 4] = raw.try_into().ok()?;
    Some(match endian {
        Endian::Big => u32::from_be_bytes(raw),
        Endian::Little => u32::from_le_bytes(raw),
    })
}

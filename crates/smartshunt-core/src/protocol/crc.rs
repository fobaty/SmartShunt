//! CRC-32/IEEE (reflected, polynomial 0xEDB88320), as used by framed JSON.

const CRC32_POLY: u32 = 0xEDB8_8320;

const fn build_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ CRC32_POLY;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

static CRC32_TABLE: [u32; 256] = build_table();

pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        let index = ((crc ^ byte as u32) & 0xFF) as usize;
        crc = (crc >> 8) ^ CRC32_TABLE[index];
    }
    !crc
}

/// Data Flash block checksum: `255 - (sum of 32 bytes mod 256)`.
pub fn bq_block_checksum(block: &[u8; 32]) -> u8 {
    let sum = block.iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
    255u8.wrapping_sub(sum)
}

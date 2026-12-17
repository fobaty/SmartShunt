//! Data Flash block and field access (`docs/bq34z100.md` section 3).

use super::{reg, Bq34z100, GaugeError, I2cBus};
use crate::protocol::bq_block_checksum;

pub const BLOCK_LEN: usize = 32;
const MAX_FIELD_LEN: usize = 4;

/// Address of a field inside a Data Flash subclass. Fields must not cross a
/// 32-byte block boundary so a single read-modify-write touches one block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DfField {
    pub subclass: u8,
    pub offset: u16,
    pub len: u8,
}

impl DfField {
    pub const fn new(subclass: u8, offset: u16, len: u8) -> Self {
        Self {
            subclass,
            offset,
            len,
        }
    }

    fn block_and_within(&self) -> Result<(u8, usize), GaugeError> {
        let len = self.len as usize;
        let within = (self.offset % BLOCK_LEN as u16) as usize;
        let block = self.offset / BLOCK_LEN as u16;
        if len == 0 || len > MAX_FIELD_LEN || within + len > BLOCK_LEN || block > u8::MAX as u16 {
            return Err(GaugeError::InvalidArgument);
        }
        Ok((block as u8, within))
    }
}

impl<B: I2cBus> Bq34z100<B> {
    /// Selects a Data Flash block and returns its 32 bytes.
    pub async fn read_df_block(
        &mut self,
        subclass: u8,
        block: u8,
    ) -> Result<[u8; BLOCK_LEN], GaugeError> {
        self.write_u8(reg::BLOCK_DATA_CONTROL, 0x00).await?;
        self.write_u8(reg::DATA_FLASH_CLASS, subclass).await?;
        self.write_u8(reg::DATA_FLASH_BLOCK, block).await?;
        let mut data = [0u8; BLOCK_LEN];
        self.read_regs(reg::BLOCK_DATA, &mut data).await?;
        Ok(data)
    }

    /// Writes one 32-byte block with its checksum, which commits it.
    pub async fn write_df_block(
        &mut self,
        subclass: u8,
        block: u8,
        data: &[u8; BLOCK_LEN],
    ) -> Result<(), GaugeError> {
        self.write_u8(reg::BLOCK_DATA_CONTROL, 0x00).await?;
        self.write_u8(reg::DATA_FLASH_CLASS, subclass).await?;
        self.write_u8(reg::DATA_FLASH_BLOCK, block).await?;
        self.write_regs(reg::BLOCK_DATA, data).await?;
        self.write_u8(reg::BLOCK_DATA_CHECKSUM, bq_block_checksum(data))
            .await
    }

    pub async fn read_df_field_into(
        &mut self,
        field: DfField,
        out: &mut [u8],
    ) -> Result<(), GaugeError> {
        let (block, within) = field.block_and_within()?;
        let len = field.len as usize;
        if out.len() != len {
            return Err(GaugeError::InvalidArgument);
        }
        let data = self.read_df_block(field.subclass, block).await?;
        out.copy_from_slice(&data[within..within + len]);
        Ok(())
    }

    pub async fn read_df_u16(&mut self, field: DfField) -> Result<u16, GaugeError> {
        if field.len != 2 {
            return Err(GaugeError::InvalidArgument);
        }
        let mut buf = [0u8; 2];
        self.read_df_field_into(field, &mut buf).await?;
        Ok(u16::from_le_bytes(buf))
    }

    pub async fn read_df_u8(&mut self, field: DfField) -> Result<u8, GaugeError> {
        if field.len != 1 {
            return Err(GaugeError::InvalidArgument);
        }
        let mut buf = [0u8; 1];
        self.read_df_field_into(field, &mut buf).await?;
        Ok(buf[0])
    }

    pub async fn read_df_f32(&mut self, field: DfField) -> Result<f32, GaugeError> {
        if field.len != 4 {
            return Err(GaugeError::InvalidArgument);
        }
        let mut buf = [0u8; 4];
        self.read_df_field_into(field, &mut buf).await?;
        Ok(f32::from_le_bytes(buf))
    }

    pub async fn read_df_u32(&mut self, field: DfField) -> Result<u32, GaugeError> {
        if field.len != 4 {
            return Err(GaugeError::InvalidArgument);
        }
        let mut buf = [0u8; 4];
        self.read_df_field_into(field, &mut buf).await?;
        Ok(u32::from_le_bytes(buf))
    }

    /// Read-modify-write of a field, then read back and verify.
    pub async fn write_df_field(&mut self, field: DfField, value: &[u8]) -> Result<(), GaugeError> {
        let (block, within) = field.block_and_within()?;
        let len = field.len as usize;
        if value.len() != len {
            return Err(GaugeError::InvalidArgument);
        }
        let mut data = self.read_df_block(field.subclass, block).await?;
        data[within..within + len].copy_from_slice(value);
        self.write_df_block(field.subclass, block, &data).await?;
        let readback = self.read_df_block(field.subclass, block).await?;
        if readback != data {
            return Err(GaugeError::ChecksumMismatch);
        }
        Ok(())
    }

    pub async fn write_df_u16(&mut self, field: DfField, value: u16) -> Result<(), GaugeError> {
        if field.len != 2 {
            return Err(GaugeError::InvalidArgument);
        }
        self.write_df_field(field, &value.to_le_bytes()).await
    }

    pub async fn write_df_u8(&mut self, field: DfField, value: u8) -> Result<(), GaugeError> {
        if field.len != 1 {
            return Err(GaugeError::InvalidArgument);
        }
        self.write_df_field(field, &[value]).await
    }

    pub async fn write_df_f32(&mut self, field: DfField, value: f32) -> Result<(), GaugeError> {
        if field.len != 4 {
            return Err(GaugeError::InvalidArgument);
        }
        self.write_df_field(field, &value.to_le_bytes()).await
    }

    pub async fn write_df_u32(&mut self, field: DfField, value: u32) -> Result<(), GaugeError> {
        if field.len != 4 {
            return Err(GaugeError::InvalidArgument);
        }
        self.write_df_field(field, &value.to_le_bytes()).await
    }
}

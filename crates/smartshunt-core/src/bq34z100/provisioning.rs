//! Data Flash provisioning plan for 12 V PbA and the 0.25 mΩ shunt
//! (`docs/bq34z100.md` sections 4 and 8).
//!
//! Offsets marked "verified in xbot" come from the documented bench work; all
//! others must be confirmed against the TRM/bqStudio export during M1. Fields
//! whose offsets are not yet known are returned in `manual_fields` so the
//! provisioning screen can show them as bqStudio-only steps instead of writing
//! the wrong block from firmware.

use alloc::vec::Vec;

use super::df::DfField;
use crate::config::Config;

pub const PACK_CONFIGURATION_VALUE: u16 = 0x08A0;
pub const DESIGN_ENERGY_SCALE: u8 = 50;
pub const CELL_TERMINATE_VOLTAGE_MV: u16 = 1750;

/// Data Flash fields used by SmartShunt. Offsets follow `docs/bq34z100.md` 4.
pub mod fields {
    use super::DfField;
    use crate::bq34z100::subclass;

    pub const PACK_CONFIGURATION: DfField = DfField::new(subclass::CONFIG_REGISTERS, 0, 2);
    pub const NUMBER_OF_SERIES_CELLS: DfField = DfField::new(subclass::CONFIG_REGISTERS, 7, 1);
    pub const DESIGN_CAPACITY: DfField = DfField::new(subclass::CONFIG_DATA, 11, 2);
    pub const DESIGN_ENERGY: DfField = DfField::new(subclass::CONFIG_DATA, 13, 2);
    pub const DESIGN_ENERGY_SCALE: DfField = DfField::new(subclass::CONFIG_DATA, 30, 1);
    pub const QMAX_CELL_0: DfField = DfField::new(subclass::STATE, 0, 2);
    pub const CELL_TERMINATE_VOLTAGE: DfField = DfField::new(subclass::IT_CFG, 53, 2);
    pub const CC_GAIN: DfField = DfField::new(subclass::CALIBRATION_DATA, 0, 4);
    pub const CC_DELTA: DfField = DfField::new(subclass::CALIBRATION_DATA, 4, 4);
    pub const VOLTAGE_DIVIDER: DfField = DfField::new(subclass::CALIBRATION_DATA, 14, 2);
}

/// Fields that still require bqStudio or a TRM confirmation (open items in
/// `docs/open-questions.md`: DF offsets for flash-update threshold and IT
/// thresholds are not confirmed yet).
pub const MANUAL_ONLY_FIELDS: [&str; 5] = [
    "Flash Update OK Cell Volt",
    "Dsg/Chg Current Threshold",
    "Quit Current",
    "Avg P Last Run",
    "ChemID",
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProvisionValue {
    U8(u8),
    U16(u16),
    U32(u32),
    F32(f32),
}

impl ProvisionValue {
    pub const fn byte_len(self) -> usize {
        match self {
            Self::U8(_) => 1,
            Self::U16(_) => 2,
            Self::U32(_) | Self::F32(_) => 4,
        }
    }

    pub fn to_le_bytes(self) -> ([u8; 4], usize) {
        let mut out = [0u8; 4];
        match self {
            Self::U8(v) => {
                out[0] = v;
                (out, 1)
            }
            Self::U16(v) => {
                out[..2].copy_from_slice(&v.to_le_bytes());
                (out, 2)
            }
            Self::U32(v) => {
                out.copy_from_slice(&v.to_le_bytes());
                (out, 4)
            }
            Self::F32(v) => {
                out.copy_from_slice(&v.to_le_bytes());
                (out, 4)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProvisionField {
    pub name: &'static str,
    pub field: DfField,
    pub value: ProvisionValue,
}

/// Ordered list of Data Flash writes for the current configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct ProvisioningPlan {
    pub fields: Vec<ProvisionField>,
    pub manual_fields: &'static [&'static str],
}

impl ProvisioningPlan {
    /// Builds the plan from configuration. Returns `None` if the design energy
    /// does not fit the selected scale.
    pub fn from_config(cfg: &Config) -> Option<Self> {
        let b = &cfg.battery;
        let c = &cfg.calibration;
        // mWh = mAh * mV / 1000; Design Energy = mWh / scale.
        let energy_mwh = b.design_capacity_mah as u32 * b.design_voltage_mv as u32 / 1000;
        let design_energy = energy_mwh / DESIGN_ENERGY_SCALE as u32;
        if design_energy > u16::MAX as u32 {
            return None;
        }
        let fields = Vec::from([
            ProvisionField {
                name: "Pack Configuration",
                field: fields::PACK_CONFIGURATION,
                value: ProvisionValue::U16(PACK_CONFIGURATION_VALUE),
            },
            ProvisionField {
                name: "Number of Series Cells",
                field: fields::NUMBER_OF_SERIES_CELLS,
                value: ProvisionValue::U8(b.cells_series),
            },
            ProvisionField {
                name: "Design Capacity",
                field: fields::DESIGN_CAPACITY,
                value: ProvisionValue::U16(b.design_capacity_mah),
            },
            ProvisionField {
                name: "Design Energy",
                field: fields::DESIGN_ENERGY,
                value: ProvisionValue::U16(design_energy as u16),
            },
            ProvisionField {
                name: "Design Energy Scale",
                field: fields::DESIGN_ENERGY_SCALE,
                value: ProvisionValue::U8(DESIGN_ENERGY_SCALE),
            },
            ProvisionField {
                name: "Qmax Cell 0",
                field: fields::QMAX_CELL_0,
                value: ProvisionValue::U16(b.design_capacity_mah),
            },
            ProvisionField {
                name: "Cell Terminate Voltage",
                field: fields::CELL_TERMINATE_VOLTAGE,
                value: ProvisionValue::U16(CELL_TERMINATE_VOLTAGE_MV),
            },
            ProvisionField {
                name: "CC Gain",
                field: fields::CC_GAIN,
                value: ProvisionValue::F32(c.cc_gain),
            },
            ProvisionField {
                name: "CC Delta",
                field: fields::CC_DELTA,
                value: ProvisionValue::U32(c.cc_delta),
            },
            ProvisionField {
                name: "Voltage Divider",
                field: fields::VOLTAGE_DIVIDER,
                value: ProvisionValue::U16(c.voltage_divider),
            },
        ]);
        Some(Self {
            fields,
            manual_fields: &MANUAL_ONLY_FIELDS,
        })
    }
}

//! Host tests for the BQ34Z100-G1 driver against a simulated I²C gauge:
//! register burst decoding, two-transaction access, security commands, Data
//! Flash field access with checksums, calibration helpers and provisioning.

use std::collections::HashMap;

use smartshunt_core::bq34z100::provisioning::*;
use smartshunt_core::bq34z100::*;
use smartshunt_core::config::Config;
use smartshunt_core::protocol::bq_block_checksum;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tx {
    Write(Vec<u8>),
    Read(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MockError;

struct MockBus {
    address: u8,
    pointer: u8,
    regs: [u8; 256],
    df: HashMap<u8, Vec<u8>>,
    checksums: HashMap<(u8, u8), u8>,
    commands: Vec<u16>,
    transactions: Vec<Tx>,
    device_type: u16,
    fw_version: u16,
    hw_version: u16,
    fail_reads: u32,
    fail_writes: u32,
    corrupt_on_commit: bool,
}

impl MockBus {
    fn new() -> Self {
        Self {
            address: BQ_ADDRESS,
            pointer: 0,
            regs: [0u8; 256],
            df: HashMap::new(),
            checksums: HashMap::new(),
            commands: Vec::new(),
            transactions: Vec::new(),
            device_type: 0x0421,
            fw_version: 0x0102,
            hw_version: 0x0003,
            fail_reads: 0,
            fail_writes: 0,
            corrupt_on_commit: false,
        }
    }

    fn seed_regs(&mut self, register: u8, bytes: &[u8]) {
        for (i, &b) in bytes.iter().enumerate() {
            self.regs[register as usize + i] = b;
        }
    }

    fn seed_df(&mut self, subclass: u8, offset: usize, bytes: &[u8]) {
        let vec = self
            .df
            .entry(subclass)
            .or_insert_with(|| vec![0u8; 64 * BLOCK_LEN]);
        vec[offset..offset + bytes.len()].copy_from_slice(bytes);
    }

    fn df_block(&self, subclass: u8, block: u8) -> [u8; BLOCK_LEN] {
        let mut out = [0u8; BLOCK_LEN];
        if let Some(vec) = self.df.get(&subclass) {
            let start = block as usize * BLOCK_LEN;
            out.copy_from_slice(&vec[start..start + BLOCK_LEN]);
        }
        out
    }

    fn load_block(&mut self, subclass: u8, block: u8) {
        let data = self.df_block(subclass, block);
        self.regs[0x40..0x60].copy_from_slice(&data);
    }

    fn commit_block(&mut self, subclass: u8, block: u8) {
        let mut data = [0u8; BLOCK_LEN];
        data.copy_from_slice(&self.regs[0x40..0x60]);
        let checksum = self.regs[0x60];
        self.checksums.insert((subclass, block), checksum);
        if self.corrupt_on_commit {
            data[0] ^= 0xFF;
        }
        let vec = self
            .df
            .entry(subclass)
            .or_insert_with(|| vec![0u8; 64 * BLOCK_LEN]);
        let start = block as usize * BLOCK_LEN;
        vec[start..start + BLOCK_LEN].copy_from_slice(&data);
    }

    fn apply_control(&mut self, cmd: u16) {
        let response = match cmd {
            control::DEVICE_TYPE => Some(self.device_type),
            control::FIRMWARE_VERSION => Some(self.fw_version),
            control::HARDWARE_VERSION => Some(self.hw_version),
            _ => None,
        };
        if let Some(value) = response {
            self.regs[0..2].copy_from_slice(&value.to_le_bytes());
        }
    }
}

impl I2cBus for MockBus {
    type Error = MockError;

    async fn write(&mut self, address: u8, bytes: &[u8]) -> Result<(), Self::Error> {
        if self.fail_writes > 0 {
            self.fail_writes -= 1;
            return Err(MockError);
        }
        assert_eq!(address, self.address);
        self.transactions.push(Tx::Write(bytes.to_vec()));
        if bytes.is_empty() {
            return Ok(());
        }
        let start = bytes[0];
        self.pointer = start;
        if bytes.len() > 1 {
            for (i, &byte) in bytes[1..].iter().enumerate() {
                let reg = start.wrapping_add(i as u8);
                self.regs[reg as usize] = byte;
                if reg == reg::DATA_FLASH_BLOCK {
                    let subclass = self.regs[reg::DATA_FLASH_CLASS as usize];
                    self.load_block(subclass, byte);
                } else if reg == reg::BLOCK_DATA_CHECKSUM {
                    let subclass = self.regs[reg::DATA_FLASH_CLASS as usize];
                    let block = self.regs[reg::DATA_FLASH_BLOCK as usize];
                    self.commit_block(subclass, block);
                }
            }
        }
        if start == reg::CONTROL && bytes.len() == 3 {
            let cmd = u16::from_le_bytes([bytes[1], bytes[2]]);
            self.commands.push(cmd);
            self.apply_control(cmd);
        }
        Ok(())
    }

    async fn read(&mut self, address: u8, bytes: &mut [u8]) -> Result<(), Self::Error> {
        if self.fail_reads > 0 {
            self.fail_reads -= 1;
            return Err(MockError);
        }
        assert_eq!(address, self.address);
        self.transactions.push(Tx::Read(bytes.len()));
        for out in bytes.iter_mut() {
            *out = self.regs[self.pointer as usize];
            self.pointer = self.pointer.wrapping_add(1);
        }
        Ok(())
    }
}

fn run<T>(future: impl core::future::Future<Output = T>) -> T {
    pollster::block_on(future)
}

#[test]
fn read_raw_uses_pointer_write_then_separate_read() {
    let mut bus = MockBus::new();
    let raw = RawGauge {
        state_of_charge_pct: 73,
        remaining_capacity_mah: 32_850,
        full_charge_capacity_mah: 45_000,
        voltage_mv: 12_640,
        average_current_ma: -1_250,
        temperature_raw_dk: 2_981,
        flags: 0x0148,
        current_ma: -1_300,
        flags_b: 0x0004,
    };
    bus.seed_regs(reg::STATE_OF_CHARGE, &raw.to_burst());
    let mut gauge = Bq34z100::new(bus);
    let read = run(gauge.read_raw()).unwrap();
    assert_eq!(read, raw);
    assert_eq!(
        gauge.release().transactions,
        vec![Tx::Write(vec![reg::STATE_OF_CHARGE]), Tx::Read(18)]
    );
}

#[test]
fn raw_burst_layout_is_little_endian() {
    let raw = RawGauge {
        state_of_charge_pct: 0x1122,
        remaining_capacity_mah: 0x3344,
        full_charge_capacity_mah: 0x5566,
        voltage_mv: 0x7788,
        average_current_ma: -2_i16,
        temperature_raw_dk: 0x99AA,
        flags: 0xBBCC,
        current_ma: -3_i16,
        flags_b: 0xDDEE,
    };
    let bytes = raw.to_burst();
    assert_eq!(&bytes[0..2], &[0x22, 0x11]);
    assert_eq!(&bytes[2..4], &[0x44, 0x33]);
    assert_eq!(&bytes[4..6], &[0x66, 0x55]);
    assert_eq!(&bytes[6..8], &[0x88, 0x77]);
    assert_eq!(&bytes[8..10], &[0xFE, 0xFF]);
    assert_eq!(&bytes[10..12], &[0xAA, 0x99]);
    assert_eq!(&bytes[12..14], &[0xCC, 0xBB]);
    assert_eq!(&bytes[14..16], &[0xFD, 0xFF]);
    assert_eq!(&bytes[16..18], &[0xEE, 0xDD]);
    assert_eq!(RawGauge::from_burst(&bytes), raw);
}

#[test]
fn register_read_write_and_bus_errors() {
    let bus = MockBus::new();
    let mut gauge = Bq34z100::with_address(bus, 0x55);
    run(gauge.write_u16(reg::VOLTAGE, 12_345)).unwrap();
    assert_eq!(run(gauge.read_u16(reg::VOLTAGE)).unwrap(), 12_345);
    run(gauge.write_u8(reg::DATA_FLASH_CLASS, 104)).unwrap();
    assert_eq!(run(gauge.read_u8(reg::DATA_FLASH_CLASS)).unwrap(), 104);
    run(gauge.write_regs(reg::BLOCK_DATA, &[1, 2, 3, 4])).unwrap();
    let mut out = [0u8; 4];
    run(gauge.read_regs(reg::BLOCK_DATA, &mut out)).unwrap();
    assert_eq!(out, [1, 2, 3, 4]);
    assert_eq!(
        run(gauge.read_regs(reg::BLOCK_DATA, &mut [])).unwrap_err(),
        GaugeError::InvalidArgument
    );
    assert_eq!(
        run(gauge.write_regs(reg::BLOCK_DATA, &[0u8; 33])).unwrap_err(),
        GaugeError::InvalidArgument
    );
    assert_eq!(
        run(gauge.write_regs(reg::BLOCK_DATA, &[])).unwrap_err(),
        GaugeError::InvalidArgument
    );

    let mut bus = MockBus::new();
    bus.fail_reads = 1;
    let mut gauge = Bq34z100::new(bus);
    assert_eq!(run(gauge.read_raw()).unwrap_err(), GaugeError::Bus);
    // A single failure does not wedge the bus for the next attempt.
    assert!(run(gauge.read_raw()).is_ok());
    let mut bus = MockBus::new();
    bus.fail_writes = 1;
    let mut gauge = Bq34z100::new(bus);
    assert_eq!(
        run(gauge.control(control::SEAL)).unwrap_err(),
        GaugeError::Bus
    );
}

#[test]
fn control_queries_and_unseal_seal_reset_sequence() {
    let bus = MockBus::new();
    let mut gauge = Bq34z100::new(bus);
    assert_eq!(run(gauge.device_type()).unwrap(), 0x0421);
    assert_eq!(run(gauge.firmware_version()).unwrap(), 0x0102);
    assert_eq!(run(gauge.hardware_version()).unwrap(), 0x0003);
    run(gauge.unseal()).unwrap();
    run(gauge.seal()).unwrap();
    run(gauge.reset()).unwrap();
    let bus = gauge.release();
    assert_eq!(
        bus.commands,
        vec![
            control::DEVICE_TYPE,
            control::FIRMWARE_VERSION,
            control::HARDWARE_VERSION,
            control::UNSEAL_STEP_1,
            control::UNSEAL_STEP_2,
            control::SEAL,
            control::RESET,
        ]
    );
    // Every control command is a 3-byte write to register 0x00.
    assert!(bus
        .transactions
        .iter()
        .filter_map(|tx| match tx {
            Tx::Write(bytes) if bytes.len() == 3 => Some(bytes[0]),
            _ => None,
        })
        .all(|reg| reg == reg::CONTROL));
    assert_eq!(
        control::UNSEAL_STEP_1.to_le_bytes(),
        [0x14, 0x04],
        "unseal key written LSB first"
    );
    assert_eq!(control::UNSEAL_STEP_2.to_le_bytes(), [0x72, 0x36]);
}

#[test]
fn data_flash_field_access_round_trips() {
    let mut bus = MockBus::new();
    // Preserve surrounding bytes so read-modify-write is visible.
    bus.seed_df(subclass::CALIBRATION_DATA, 0, &[0xAA; 32]);
    bus.seed_df(subclass::CALIBRATION_DATA, 32, &[0xBB; 32]);
    bus.seed_regs(reg::DATA_FLASH_CLASS, &[]);
    let mut gauge = Bq34z100::new(bus);

    let gain = DfField::new(subclass::CALIBRATION_DATA, 0, 4);
    let delta = DfField::new(subclass::CALIBRATION_DATA, 4, 4);
    let divider = DfField::new(subclass::CALIBRATION_DATA, 14, 2);
    let flag = DfField::new(subclass::CALIBRATION_DATA, 18, 1);

    assert_eq!(
        run(gauge.read_df_f32(gain)).unwrap(),
        f32::from_le_bytes([0xAA; 4])
    );
    run(gauge.write_df_f32(gain, 19.072)).unwrap();
    assert_eq!(run(gauge.read_df_f32(gain)).unwrap(), 19.072);

    run(gauge.write_df_u32(delta, 22_709_780)).unwrap();
    assert_eq!(run(gauge.read_df_u32(delta)).unwrap(), 22_709_780);

    run(gauge.write_df_u16(divider, 20_800)).unwrap();
    assert_eq!(run(gauge.read_df_u16(divider)).unwrap(), 20_800);

    run(gauge.write_df_u8(flag, 0x5A)).unwrap();
    assert_eq!(run(gauge.read_df_u8(flag)).unwrap(), 0x5A);

    let bus = gauge.release();
    let block0 = bus.df_block(subclass::CALIBRATION_DATA, 0);
    assert_eq!(&block0[0..4], &19.072f32.to_le_bytes());
    assert_eq!(&block0[4..8], &22_709_780u32.to_le_bytes());
    assert_eq!(&block0[8..14], &[0xAA; 6], "unrelated bytes preserved");
    assert_eq!(&block0[14..16], &20_800u16.to_le_bytes());
    assert_eq!(block0[18], 0x5A);
    assert_eq!(&block0[19..32], &[0xAA; 13]);
    assert_eq!(bus.df_block(subclass::CALIBRATION_DATA, 1), [0xBB; 32]);
    assert_eq!(
        bus.checksums.get(&(subclass::CALIBRATION_DATA, 0)),
        Some(&bq_block_checksum(&block0))
    );

    // Byte access at the end of a block and 32-byte boundary rules.
    let bus = MockBus::new();
    let mut gauge = Bq34z100::new(bus);
    let tail = DfField::new(100, 31, 1);
    run(gauge.write_df_u8(tail, 0x77)).unwrap();
    assert_eq!(run(gauge.read_df_u8(tail)).unwrap(), 0x77);
}

#[test]
fn data_flash_rejects_invalid_fields_and_detects_readback_mismatch() {
    let bus = MockBus::new();
    let mut gauge = Bq34z100::new(bus);
    let cross = DfField::new(104, 30, 4);
    assert_eq!(
        run(gauge.read_df_u16(cross)).unwrap_err(),
        GaugeError::InvalidArgument
    );
    assert_eq!(
        run(gauge.write_df_u16(cross, 1)).unwrap_err(),
        GaugeError::InvalidArgument
    );
    let empty = DfField::new(104, 0, 0);
    assert_eq!(
        run(gauge.read_df_u16(empty)).unwrap_err(),
        GaugeError::InvalidArgument
    );
    let huge = DfField::new(104, 0, 5);
    assert_eq!(
        run(gauge.read_df_u16(huge)).unwrap_err(),
        GaugeError::InvalidArgument
    );
    let wrong_width = DfField::new(104, 0, 4);
    assert_eq!(
        run(gauge.read_df_u16(wrong_width)).unwrap_err(),
        GaugeError::InvalidArgument
    );
    assert_eq!(
        run(gauge.write_df_u16(wrong_width, 1)).unwrap_err(),
        GaugeError::InvalidArgument
    );
    let field = DfField::new(104, 0, 2);
    let mut too_long = [0u8; 3];
    assert_eq!(
        run(gauge.read_df_field_into(field, &mut too_long)).unwrap_err(),
        GaugeError::InvalidArgument
    );
    assert_eq!(
        run(gauge.write_df_field(field, &[1, 2, 3])).unwrap_err(),
        GaugeError::InvalidArgument
    );
    let block = run(gauge.read_df_block(104, 0)).unwrap();
    assert_eq!(block, [0u8; 32]);

    let mut bus = MockBus::new();
    bus.corrupt_on_commit = true;
    let mut gauge = Bq34z100::new(bus);
    assert_eq!(
        run(gauge.write_df_u16(field, 0x1234)).unwrap_err(),
        GaugeError::ChecksumMismatch
    );
}

#[test]
fn temperature_and_calibration_formulas() {
    assert_eq!(temperature_raw_to_dc(2_981), 250);
    assert_eq!(temperature_raw_to_dc(2_931), 200);
    assert_eq!(temperature_raw_to_dc(2_731), -1);
    assert_eq!(temperature_raw_to_dc(2_331), -401);
    assert_eq!(dc_to_celsius(250), 25);
    assert_eq!(dc_to_celsius(-401), -40);
    assert_eq!(dc_to_celsius(-255), -26);
    assert_eq!(dc_to_celsius(255), 26);
    assert_eq!(dc_to_celsius(254), 25);
    assert_eq!(dc_to_celsius(-254), -25);

    // Voltage divider: round(old * V_ref / V_reported).
    assert_eq!(
        calibrated_voltage_divider(20_800, 12_000, 12_500),
        Some(19_968)
    );
    assert_eq!(calibrated_voltage_divider(1, 119, 2), Some(60)); // 59.5 rounds up
    assert_eq!(calibrated_voltage_divider(20_800, 0, 12_500), None);
    assert_eq!(calibrated_voltage_divider(20_800, 12_000, 0), None);
    assert_eq!(calibrated_voltage_divider(u16::MAX, 16_000, 1), None);

    // Current gain and delta scale by I_ref / I_bq and keep the same ratio.
    let gain = calibrated_cc_gain(19.072, 10_000, 5_000).unwrap();
    assert!((gain - 38.144).abs() < 0.0001);
    let delta = calibrated_cc_delta(22_709_780, 10_000, 5_000).unwrap();
    assert_eq!(delta, 45_419_560);
    // Opposite signs or zero readings are rejected.
    assert_eq!(calibrated_cc_gain(19.072, 10_000, -5_000), None);
    assert_eq!(calibrated_cc_gain(19.072, 0, 5_000), None);
    assert_eq!(calibrated_cc_gain(19.072, 10_000, 0), None);
    assert_eq!(
        calibrated_cc_delta(22_709_780, -10_000, -5_000),
        Some(45_419_560)
    );
    assert_eq!(calibrated_cc_delta(22_709_780, 10_000, -5_000), None);
    // Out-of-range resulting gain/delta.
    assert_eq!(calibrated_cc_gain(1_000.0, 10_000, 5_000), None);
    assert_eq!(calibrated_cc_gain(0.1, 1_000, 10_000), None);
    assert_eq!(calibrated_cc_delta(u32::MAX, 10_000, 5_000), None);
    // Ties round half up.
    assert_eq!(calibrated_cc_delta(10, 1_000, 4_000), Some(3)); // 2.5 -> 3

    // Flash write safety: at/above 1800 mV per cell and not cranking.
    assert!(flash_write_allowed(12_600, 6, 1_800, false));
    assert!(flash_write_allowed(10_800, 6, 1_800, false));
    assert!(!flash_write_allowed(10_799, 6, 1_800, false));
    assert!(!flash_write_allowed(12_600, 6, 1_800, true));
    assert!(!flash_write_allowed(12_600, 0, 1_800, false));
}

#[test]
fn provisioning_plan_matches_documented_values() {
    let cfg = Config::default();
    let plan = ProvisioningPlan::from_config(&cfg).unwrap();
    assert_eq!(plan.fields.len(), 10);
    let value = |name: &str| {
        plan.fields
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("missing {name}"))
    };
    let f = value("Pack Configuration");
    assert_eq!(f.field, DfField::new(subclass::CONFIG_REGISTERS, 0, 2));
    assert_eq!(f.value, ProvisionValue::U16(0x08A0));
    assert_eq!(f.value.to_le_bytes(), ([0xA0, 0x08, 0, 0], 2));

    assert_eq!(value("Number of Series Cells").value, ProvisionValue::U8(6));
    assert_eq!(
        value("Number of Series Cells").field,
        DfField::new(subclass::CONFIG_REGISTERS, 7, 1)
    );
    assert_eq!(value("Design Capacity").value, ProvisionValue::U16(45_000));
    assert_eq!(
        value("Design Capacity").field,
        DfField::new(subclass::CONFIG_DATA, 11, 2)
    );
    assert_eq!(value("Design Energy").value, ProvisionValue::U16(10_800));
    assert_eq!(
        value("Design Energy").field,
        DfField::new(subclass::CONFIG_DATA, 13, 2)
    );
    assert_eq!(value("Design Energy Scale").value, ProvisionValue::U8(50));
    assert_eq!(
        value("Design Energy Scale").field,
        DfField::new(subclass::CONFIG_DATA, 30, 1)
    );
    assert_eq!(value("Qmax Cell 0").value, ProvisionValue::U16(45_000));
    assert_eq!(
        value("Qmax Cell 0").field,
        DfField::new(subclass::STATE, 0, 2)
    );
    assert_eq!(
        value("Cell Terminate Voltage").value,
        ProvisionValue::U16(1_750)
    );
    assert_eq!(
        value("Cell Terminate Voltage").field,
        DfField::new(subclass::IT_CFG, 53, 2)
    );
    assert_eq!(value("CC Gain").value, ProvisionValue::F32(19.072));
    assert_eq!(
        value("CC Gain").field,
        DfField::new(subclass::CALIBRATION_DATA, 0, 4)
    );
    assert_eq!(value("CC Delta").value, ProvisionValue::U32(22_709_780));
    assert_eq!(
        value("CC Delta").field,
        DfField::new(subclass::CALIBRATION_DATA, 4, 4)
    );
    assert_eq!(value("Voltage Divider").value, ProvisionValue::U16(20_800));
    assert_eq!(
        value("Voltage Divider").field,
        DfField::new(subclass::CALIBRATION_DATA, 14, 2)
    );

    assert!(plan.manual_fields.contains(&"Flash Update OK Cell Volt"));
    assert!(plan.manual_fields.contains(&"ChemID"));

    // Every planned field fits in a single 32-byte block.
    for field in &plan.fields {
        let within = (field.field.offset % 32) as u8;
        assert!(within + field.field.len <= 32);
    }

    // Design Energy must fit a u16 at the fixed scale.
    let mut huge = Config::default();
    huge.battery.design_capacity_mah = 65_535;
    huge.battery.design_voltage_mv = 60_000;
    assert!(ProvisioningPlan::from_config(&huge).is_none());
}

#[test]
fn provision_value_encodings() {
    assert_eq!(ProvisionValue::U8(0x12).byte_len(), 1);
    assert_eq!(ProvisionValue::U8(0x12).to_le_bytes(), ([0x12, 0, 0, 0], 1));
    assert_eq!(
        ProvisionValue::U16(0x1234).to_le_bytes(),
        ([0x34, 0x12, 0, 0], 2)
    );
    assert_eq!(
        ProvisionValue::U32(0x1234_5678).to_le_bytes(),
        ([0x78, 0x56, 0x34, 0x12], 4)
    );
    let (bytes, len) = ProvisionValue::F32(1.0).to_le_bytes();
    assert_eq!((bytes, len), ([0x00, 0x00, 0x80, 0x3F], 4));
}

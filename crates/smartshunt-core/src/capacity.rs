//! ESP-side real capacity estimator (`docs/algorithms.md` section 3).
//!
//! BQ34Z100-G1 values (FCC/Qmax) are authoritative for display; this estimator
//! is an independent cross-check built from coulomb counts between known SOC
//! points and is never written back to the gauge automatically.

pub const MIN_DELTA_SOC_PCT: u8 = 30;
pub const MIN_SAMPLE_RATIO_PCT: u16 = 20;
pub const MAX_SAMPLE_RATIO_PCT: u16 = 150;
pub const CONFIDENCE_PER_WEEK_DECAY: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    DeltaSocTooSmall,
    SocOutOfRange,
    OutOfRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapacityEstimator {
    est_mah: u16,
    confidence_pct: u8,
    sample_count: u32,
    last_sample_unix: u32,
    ema_valid: bool,
    design_capacity_mah: u16,
}

impl CapacityEstimator {
    pub const fn new(design_capacity_mah: u16) -> Self {
        Self {
            est_mah: design_capacity_mah,
            confidence_pct: 0,
            sample_count: 0,
            last_sample_unix: 0,
            ema_valid: false,
            design_capacity_mah,
        }
    }

    pub fn restore(
        design_capacity_mah: u16,
        est_mah: u16,
        confidence_pct: u8,
        sample_count: u32,
        last_sample_unix: u32,
        ema_valid: bool,
    ) -> Self {
        Self {
            est_mah,
            confidence_pct: confidence_pct.min(100),
            sample_count,
            last_sample_unix,
            ema_valid,
            design_capacity_mah,
        }
    }

    pub const fn est_mah(&self) -> u16 {
        self.est_mah
    }

    pub const fn confidence_pct(&self) -> u8 {
        self.confidence_pct
    }

    pub const fn sample_count(&self) -> u32 {
        self.sample_count
    }

    pub const fn last_sample_unix(&self) -> u32 {
        self.last_sample_unix
    }

    pub const fn ema_valid(&self) -> bool {
        self.ema_valid
    }

    pub const fn design_capacity_mah(&self) -> u16 {
        self.design_capacity_mah
    }

    /// Resets statistics on config change or factory reset.
    pub fn reset(&mut self, design_capacity_mah: u16) {
        *self = Self::new(design_capacity_mah);
    }

    /// Charge-based sample: `q_in_mah` delivered to reach full charge (FC or
    /// SOC 100 %) starting from `soc_start_pct`.
    pub fn on_charge_sample(
        &mut self,
        soc_start_pct: u8,
        q_in_mah: u32,
    ) -> Result<u16, RejectReason> {
        if soc_start_pct > 100 {
            return Err(RejectReason::SocOutOfRange);
        }
        let delta_soc = 100u32 - soc_start_pct as u32;
        if delta_soc < MIN_DELTA_SOC_PCT as u32 {
            return Err(RejectReason::DeltaSocTooSmall);
        }
        let sample = q_in_mah.saturating_mul(100) / delta_soc;
        self.accept(sample, delta_soc as u8)
    }

    /// Discharge-based sample: `discharged_mah` removed while SOC fell from
    /// `soc_high_pct` to `soc_low_pct` with a stable discharge sign.
    pub fn on_discharge_sample(
        &mut self,
        soc_high_pct: u8,
        soc_low_pct: u8,
        discharged_mah: u32,
    ) -> Result<u16, RejectReason> {
        if soc_high_pct > 100 || soc_low_pct > 100 {
            return Err(RejectReason::SocOutOfRange);
        }
        let delta_soc = soc_high_pct.saturating_sub(soc_low_pct);
        if delta_soc < MIN_DELTA_SOC_PCT {
            return Err(RejectReason::DeltaSocTooSmall);
        }
        let sample = discharged_mah.saturating_mul(100) / delta_soc as u32;
        self.accept(sample, delta_soc)
    }

    fn accept(&mut self, sample_mah: u32, delta_soc_pct: u8) -> Result<u16, RejectReason> {
        let design = self.design_capacity_mah as u32;
        let min = design * MIN_SAMPLE_RATIO_PCT as u32 / 100;
        let max = design * MAX_SAMPLE_RATIO_PCT as u32 / 100;
        if sample_mah < min || sample_mah > max || sample_mah > u16::MAX as u32 {
            return Err(RejectReason::OutOfRange);
        }
        let sample = sample_mah as u16;
        let updated = if self.ema_valid {
            // round(0.7 * old + 0.3 * sample)
            ((self.est_mah as u32 * 7 + sample as u32 * 3 + 5) / 10) as u16
        } else {
            sample
        };
        self.est_mah = updated;
        self.ema_valid = true;
        self.sample_count = self.sample_count.saturating_add(1);
        let gain = 25u16 + delta_soc_pct as u16 / 2;
        self.confidence_pct = (self.confidence_pct as u16 + gain).min(100) as u8;
        Ok(updated)
    }

    /// Stamps the last accepted sample time after the caller has valid time.
    pub fn set_last_sample_unix(&mut self, unix_s: u32) {
        self.last_sample_unix = unix_s;
    }

    /// Subtracts one confidence point per whole week without accepted samples.
    /// The caller passes only the weeks not yet applied, so repeated calls do
    /// not double-count; the counter resets when a sample is accepted.
    pub fn decay_weeks(&mut self, weeks: u32) {
        self.confidence_pct = self
            .confidence_pct
            .saturating_sub(weeks.min(u32::from(u8::MAX)) as u8);
    }
}

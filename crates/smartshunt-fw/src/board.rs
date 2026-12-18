//! ESP32-C6 board layer: heap, power hold, wake pins, I²C, RTC and flash
//! partition wiring (`docs/hardware.md`, `docs/power-modes.md` 4).

use alloc::vec;
use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use core::time::Duration;

use esp_bootloader_esp_idf::partitions::{read_partition_table, PARTITION_TABLE_MAX_LEN};
use esp_hal::delay::Delay;
use esp_hal::gpio::{
    AnyPin, Input, InputConfig, Level, Output, OutputConfig, Pin, Pull, RtcPinWithResistors,
};
use esp_hal::i2c::master::{Config as I2cConfig, I2c};
use esp_hal::peripherals;
use esp_hal::rtc_cntl::sleep::{Ext1WakeupSource, TimerWakeupSource, WakeupLevel};
use esp_hal::rtc_cntl::{reset_reason, wakeup_cause, Rtc, SocResetReason};
use esp_hal::system::{Cpu, SleepSource};
use esp_hal::time::Rate;
use esp_storage::FlashStorage;

use smartshunt_core::bq34z100::I2cBus;
use smartshunt_core::protocol::BootReason;

use crate::flash::{FlashError, FlashStore};

/// Heap for flash sector buffers and JSON configuration serialization.
const HEAP_SIZE: usize = 64 * 1024;

/// Bus abstraction handed to the portable BQ34Z100 driver. The blocking
/// esp-hal I²C master completes inside its first poll, so the async trait
/// signatures used by the driver work without an executor.
pub struct EspI2c {
    i2c: I2c<'static, esp_hal::Blocking>,
}

impl I2cBus for EspI2c {
    type Error = esp_hal::i2c::master::Error;

    async fn write(&mut self, address: u8, bytes: &[u8]) -> Result<(), Self::Error> {
        self.i2c.write(address, bytes)
    }

    async fn read(&mut self, address: u8, bytes: &mut [u8]) -> Result<(), Self::Error> {
        self.i2c.read(address, bytes)
    }
}

/// Drives an async future that never yields; blocking driver futures resolve
/// on the first poll.
pub fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::noop();
    let mut context = Context::from_waker(waker);
    let mut future = pin!(future);
    loop {
        match Future::poll(future.as_mut(), &mut context) {
            Poll::Ready(output) => return output,
            Poll::Pending => core::hint::spin_loop(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BootInfo {
    pub reason: BootReason,
    pub reset_reason: u8,
    pub reset: Option<SocResetReason>,
    pub wake: SleepSource,
    pub ignition_high: bool,
    pub aux_high: bool,
}

/// Hardware resources that stay with the board layer across sleeps.
pub struct Board {
    pub rtc: Rtc<'static>,
    pub storage: FlashStore<FlashStorage<'static>>,
    pub delay: Delay,
    pub boot: BootInfo,
    pwr_hold: Output<'static>,
    status_led: Output<'static>,
    wake_ign: AnyPin<'static>,
    wake_aux: AnyPin<'static>,
}

impl Board {
    /// Initializes the heap, keeps option-B power latched, reads the wake
    /// pins and boot reason, and mounts the `storage` flash partition.
    pub fn init(peripherals: peripherals::Peripherals) -> (Self, EspI2c) {
        esp_alloc::heap_allocator!(size: HEAP_SIZE);

        // Option B cuts LDO2 as soon as EN drops, so latch PWR_HOLD first.
        let pwr_hold = Output::new(peripherals.GPIO2, Level::High, OutputConfig::default());
        let status_led = Output::new(peripherals.GPIO5, Level::Low, OutputConfig::default());

        let mut wake_ign = peripherals.GPIO3.degrade();
        let mut wake_aux = peripherals.GPIO4.degrade();
        let ignition_high = read_pin_high(&mut wake_ign);
        let aux_high = read_pin_high(&mut wake_aux);

        let rtc = Rtc::new(peripherals.LPWR);
        let reset = reset_reason(Cpu::ProCpu);
        let wake = wakeup_cause();
        let boot = BootInfo {
            reason: classify_boot(reset, wake, ignition_high),
            reset_reason: reset_code(reset),
            reset,
            wake,
            ignition_high,
            aux_high,
        };

        let i2c = match I2c::new(
            peripherals.I2C0,
            I2cConfig::default().with_frequency(Rate::from_khz(100)),
        ) {
            Ok(i2c) => i2c.with_sda(peripherals.GPIO0).with_scl(peripherals.GPIO1),
            Err(_) => panic!("invalid I2C configuration"),
        };

        let mut flash = FlashStorage::new(peripherals.FLASH);
        let (base, len) = match find_storage_partition(&mut flash) {
            Some(range) => range,
            None => panic!("storage partition not found"),
        };
        let storage = match FlashStore::new(flash, base, len) {
            Ok(store) => store,
            Err(FlashError::OutOfRange) => panic!("storage partition range invalid"),
            Err(_) => panic!("storage store init failed"),
        };

        (
            Self {
                rtc,
                storage,
                delay: Delay::new(),
                boot,
                pwr_hold,
                status_led,
                wake_ign,
                wake_aux,
            },
            EspI2c { i2c },
        )
    }

    /// Monotonic RTC seconds; the RTC counter keeps running through deep
    /// sleep, unlike the system timer used by `Delay`.
    pub fn rtc_seconds(&self) -> u32 {
        (self.rtc.current_time_us() / 1_000_000).min(u32::MAX as u64) as u32
    }

    pub fn rtc_ms(&self) -> u64 {
        self.rtc.current_time_us() / 1000
    }

    /// True when the RTC counter restarted with this boot (cold power-on);
    /// only then does the persisted Unix offset become unusable.
    pub fn power_on_reset(&self) -> bool {
        matches!(self.boot.reset, Some(SocResetReason::ChipPowerOn))
    }

    pub fn delay_millis(&self, ms: u32) {
        self.delay.delay_millis(ms);
    }

    pub fn ignition_high(&mut self) -> bool {
        read_pin_high(&mut self.wake_ign)
    }

    pub fn led_set(&mut self, on: bool) {
        if on {
            self.status_led.set_high();
        } else {
            self.status_led.set_low();
        }
    }

    /// Arms wake sources and enters deep sleep. Option A uses the RTC timer
    /// plus high-level Ext1 on WAKE_IGN/WAKE_AUX; option B releases the power
    /// latch after all flash work is done and leaves only Ext1 armed as a
    /// fallback if the load switch has not yet collapsed the rail.
    pub fn sleep_deep(&mut self, poll_interval_s: u32, power_gated: bool) -> ! {
        self.status_led.set_low();
        let Board {
            rtc,
            pwr_hold,
            wake_ign,
            wake_aux,
            ..
        } = self;

        let mut wake_pins: [(&mut dyn RtcPinWithResistors, WakeupLevel); 2] = [
            (&mut *wake_ign, WakeupLevel::High),
            (&mut *wake_aux, WakeupLevel::High),
        ];
        let ext1 = Ext1WakeupSource::new(&mut wake_pins);

        if power_gated {
            pwr_hold.set_low();
            rtc.sleep_deep(&[&ext1])
        } else {
            let timer = TimerWakeupSource::new(Duration::from_secs(poll_interval_s.max(1) as u64));
            rtc.sleep_deep(&[&timer, &ext1])
        }
    }
}

fn read_pin_high(pin: &mut AnyPin<'_>) -> bool {
    let input = Input::new(pin.reborrow(), InputConfig::default().with_pull(Pull::None));
    input.is_high()
}

fn find_storage_partition(flash: &mut FlashStorage<'static>) -> Option<(u32, u32)> {
    let mut table_buf = vec![0u8; PARTITION_TABLE_MAX_LEN];
    let table = read_partition_table(flash, &mut table_buf).ok()?;
    for entry in table.iter() {
        if entry.label_as_str() == "storage" {
            return Some((entry.offset(), entry.len()));
        }
    }
    None
}

fn classify_boot(
    reset: Option<SocResetReason>,
    wake: SleepSource,
    ignition_high: bool,
) -> BootReason {
    match reset {
        Some(SocResetReason::CoreDeepSleep) => match wake {
            SleepSource::Timer => BootReason::Timer,
            SleepSource::Ext1 => {
                if ignition_high {
                    BootReason::IgnitionGpio
                } else {
                    BootReason::AuxGpio
                }
            }
            _ => BootReason::Cold,
        },
        Some(SocResetReason::ChipPowerOn) => BootReason::Cold,
        Some(SocResetReason::SysBrownOut) => BootReason::Brownout,
        Some(
            SocResetReason::CoreMwdt0
            | SocResetReason::CoreMwdt1
            | SocResetReason::CoreRtcWdt
            | SocResetReason::Cpu0Mwdt0
            | SocResetReason::Cpu0RtcWdt
            | SocResetReason::Cpu0Mwdt1
            | SocResetReason::SysRtcWdt
            | SocResetReason::SysSuperWdt,
        ) => BootReason::Watchdog,
        _ => BootReason::Cold,
    }
}

/// Platform-specific reset codes reported in Device Info.
fn reset_code(reset: Option<SocResetReason>) -> u8 {
    match reset {
        Some(SocResetReason::ChipPowerOn) => 0x01,
        Some(SocResetReason::CoreSw) => 0x03,
        Some(SocResetReason::CoreDeepSleep) => 0x05,
        Some(SocResetReason::CoreSDIO) => 0x06,
        Some(SocResetReason::CoreMwdt0) => 0x07,
        Some(SocResetReason::CoreMwdt1) => 0x08,
        Some(SocResetReason::CoreRtcWdt) => 0x09,
        Some(SocResetReason::Cpu0Mwdt0) => 0x0B,
        Some(SocResetReason::Cpu0Sw) => 0x0C,
        Some(SocResetReason::Cpu0RtcWdt) => 0x0D,
        Some(SocResetReason::SysBrownOut) => 0x0F,
        Some(SocResetReason::SysRtcWdt) => 0x10,
        Some(SocResetReason::Cpu0Mwdt1) => 0x11,
        Some(SocResetReason::SysSuperWdt) => 0x12,
        Some(SocResetReason::CoreEfuseCrc) => 0x14,
        Some(SocResetReason::CoreUsbUart) => 0x15,
        Some(SocResetReason::CoreUsbJtag) => 0x16,
        Some(SocResetReason::Cpu0JtagCpu) => 0x18,
        _ => 0,
    }
}

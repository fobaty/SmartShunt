#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

#[cfg(target_arch = "riscv32")]
use esp_backtrace as _;

#[cfg(target_arch = "riscv32")]
esp_bootloader_esp_idf::esp_app_desc!();

#[cfg(target_arch = "riscv32")]
#[esp_hal::main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    smartshunt_fw::app::run(peripherals)
}

#[cfg(not(target_arch = "riscv32"))]
fn main() {
    println!("smartshunt-fw targets ESP32-C6; flash layer tests run with `cargo test`");
}

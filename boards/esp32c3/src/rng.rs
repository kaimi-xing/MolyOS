//! ESP32-C3 hardware true random number generator (`esp32c3::RNG`).

pub fn read_u32() -> u32 {
    unsafe { esp32c3::RNG::steal().data().read().bits() }
}

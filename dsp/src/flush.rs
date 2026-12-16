//! Treats denormal floats as zero while the chain runs. Filters and feedback loops decay into
//! them after the gate closes, and the CPU handles them so slowly the audio drops out.

#[cfg(target_arch = "x86_64")]
pub struct FlushToZero(u32);

#[cfg(target_arch = "x86_64")]
impl FlushToZero {
    // flush to zero and denormals are zero bits of MXCSR
    const BITS: u32 = 0x8040;

    pub fn on() -> Self {
        let mut old: u32 = 0;
        // SAFETY: only reads and writes the SSE control register of this thread
        unsafe {
            std::arch::asm!("stmxcsr [{}]", in(reg) &mut old, options(nostack));
            let new = old | Self::BITS;
            std::arch::asm!("ldmxcsr [{}]", in(reg) &new, options(nostack, readonly));
        }
        FlushToZero(old)
    }
}

#[cfg(target_arch = "x86_64")]
impl Drop for FlushToZero {
    fn drop(&mut self) {
        // SAFETY: puts back the value read in on()
        unsafe { std::arch::asm!("ldmxcsr [{}]", in(reg) &self.0, options(nostack, readonly)) };
    }
}

#[cfg(not(target_arch = "x86_64"))]
pub struct FlushToZero;

#[cfg(not(target_arch = "x86_64"))]
impl FlushToZero {
    pub fn on() -> Self {
        FlushToZero
    }
}

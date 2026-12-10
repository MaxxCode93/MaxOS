//! x86 hardware random numbers (`RDRAND`) as the kernel entropy source, when no host-provided
//! source (virtio-rng) was registered before this stage.

#[cfg(target_arch = "x86_64")]
mod imp {
    use crate::arch::cpu::has_feature_ecx1;
    use crate::drivers::entropy::{self, EntropySource};
    use crate::info;

    /// CPUID.1:ECX bit 30.
    const ECX1_RDRAND: u32 = 30;

    #[target_feature(enable = "rdrand")]
    unsafe fn rdrand64() -> Option<u64> {
        let mut v = 0u64;
        for _ in 0..10 {
            if core::arch::x86_64::_rdrand64_step(&mut v) == 1 {
                return Some(v);
            }
        }
        None
    }

    struct Rdrand;

    impl EntropySource for Rdrand {
        fn fill(&self, out: &mut [u8]) -> usize {
            let mut n = 0;
            for chunk in out.chunks_mut(8) {
                // SAFETY: only registered after CPUID reported RDRAND.
                let Some(v) = (unsafe { rdrand64() }) else {
                    break;
                };
                chunk.copy_from_slice(&v.to_le_bytes()[..chunk.len()]);
                n += chunk.len();
            }
            n
        }
    }

    static RDRAND: Rdrand = Rdrand;

    pub fn init() {
        if entropy::available() {
            info!("rng: entropy source already provided by a device");
            return;
        }
        if !has_feature_ecx1(ECX1_RDRAND) {
            info!("rng: CPU has no RDRAND (try --cpu host, or QEMU -device virtio-rng-pci)");
            return;
        }
        // SAFETY: RDRAND support was just checked.
        if unsafe { rdrand64() }.is_none() {
            info!("rng: RDRAND returned no data");
            return;
        }
        entropy::register(&RDRAND);
        info!("rng: RDRAND");
    }
}

pub fn init() {
    #[cfg(target_arch = "x86_64")]
    imp::init();
}

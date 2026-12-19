//! Intel Dual Band Wireless-AC 7265 (`8086:095a`/`095b`): the laptop's WiFi card.
//!
//! The chip does nothing without its firmware (`.ucode`), so the driver grows in
//! phases, each one verified on the real laptop (QEMU has no 7265):
//!
//! * W0 (this): read-only probe. Claim, map BAR0, log identity and the CSR block.
//!   No reset, no register writes, no network device.
//! * W1: firmware container (TLV) parser (`maxos-iwm-fw`) with the 7265D
//!   `.ucode` embedded in the kernel image (author's choice, Dec. 195).
//! * W2: PCIe transport (command/RX rings, MSI), INIT firmware alive, MAC from NVM.
//! * W3: runtime firmware + scan. W4: open-network data path. W5: WPA2-PSK.
//!
//! Register layout follows the public `iwm`/`iwlwifi` CSR definitions.

use crate::drivers::pci::{self, PciDevice};
use crate::{info, warn};

const VENDOR_INTEL: u16 = 0x8086;
/// Wireless 7265 (095a) and its 095b variant. The 3165/3166 share the family
/// but are out of scope until the 7265 works.
const DEVICE_IDS: [u16; 2] = [0x095a, 0x095b];

// CSR block (BAR0). Only the offsets W0 reads; the rest arrives with W2.
const CSR_HW_IF_CONFIG: usize = 0x000;
const CSR_INT: usize = 0x008;
const CSR_INT_MASK: usize = 0x00c;
const CSR_FH_INT_STATUS: usize = 0x010;
const CSR_GPIO_IN: usize = 0x018;
const CSR_RESET: usize = 0x020;
const CSR_GP_CNTRL: usize = 0x024;
const CSR_HW_REV: usize = 0x028;
const CSR_HW_RF_ID: usize = 0x09c;

const HW_IF_CONFIG_NIC_READY: u32 = 1 << 22;
const GP_CNTRL_HW_RF_KILL_SW: u32 = 1 << 27;
/// `CSR_HW_REV` type field (bits 15..4) of the 7265D silicon. The 7265 and
/// 7265D share PCI IDs; this type, not the step bits, selects the firmware.
const HW_REV_TYPE_7265D: u32 = 0x210;

/// Intel firmware for the 7265D, embedded by the author's decision (Dec. 195).
/// Redistributable binary, unmodified; see `firmware/LICENCE.iwlwifi-firmware`.
/// Version 29.9ef079ed.0, from linux-firmware `intel/iwlwifi/`.
static FW_7265D: &[u8] = include_bytes!("../../firmware/iwlwifi-7265D-29.ucode");

/// W0: look, do not touch. Identifies the silicon type (which decides the
/// firmware file: type 0x210 is the 7265D and takes `iwlwifi-7265D-*.ucode`,
/// the plain 7265 takes `iwlwifi-7265-*.ucode`) and whether the hardware
/// RF-kill switch is asserted.
fn probe(d: &'static PciDevice) -> Result<(), &'static str> {
    d.claim("iwm").map_err(|_| "already claimed")?;
    d.enable().map_err(|_| "enable failed")?;
    let r = d.map_bar(0).map_err(|_| "BAR0 not usable")?;
    if r.len() < CSR_HW_RF_ID + 4 {
        return Err("BAR0 too small for the CSR block");
    }

    let hw_rev = r.read32(CSR_HW_REV);
    // 7000-series HW_REV fields: type in bits 15..4, revision step (A..D) in
    // bits 3..2, minor in bits 1..0.
    let hw_type = (hw_rev >> 4) & 0xfff;
    let step = (hw_rev >> 2) & 0x3;
    let minor = hw_rev & 0x3;
    let step_name = ["A", "B", "C", "D"][step as usize];

    let hw_if_config = r.read32(CSR_HW_IF_CONFIG);
    let gp_cntrl = r.read32(CSR_GP_CNTRL);

    info!(
        "iwm: pci {} 7265 subsys {:04x}:{:04x} rev {:02x} class {:06x} bar0 {} KiB",
        d.address,
        d.ids.subsys_vendor,
        d.ids.subsys_device,
        d.ids.revision,
        d.class.0,
        r.len() / 1024
    );
    info!(
        "iwm: hw_rev {:08x} type {:03x} step {} minor {} -> firmware {}",
        hw_rev,
        hw_type,
        step_name,
        minor,
        if hw_rev & 0xfff0 == HW_REV_TYPE_7265D {
            "iwlwifi-7265D-29.ucode"
        } else {
            "iwlwifi-7265-17.ucode"
        }
    );
    if hw_rev & 0xfff0 == HW_REV_TYPE_7265D {
        match maxos_iwm_fw::Firmware::parse(FW_7265D) {
            Ok(fw) => {
                let (init_n, init_bytes) = fw.image_size(maxos_iwm_fw::tlv::SEC_INIT);
                let (rt_n, rt_bytes) = fw.image_size(maxos_iwm_fw::tlv::SEC_RT);
                info!(
                    "iwm: firmware {} ver {} embedded {} KiB, init {} sections {} KiB, rt {} sections {} KiB",
                    fw.human,
                    fw.ver,
                    FW_7265D.len() / 1024,
                    init_n,
                    init_bytes / 1024,
                    rt_n,
                    rt_bytes / 1024
                );
            }
            Err(e) => warn!("iwm: embedded firmware does not parse: {:?}", e),
        }
    } else {
        warn!("iwm: no embedded firmware for this silicon type");
    }
    info!(
        "iwm: hw_if_config {:08x} nic_ready {} gp_cntrl {:08x} rf_kill_sw_bit {}",
        hw_if_config,
        hw_if_config & HW_IF_CONFIG_NIC_READY != 0,
        gp_cntrl,
        gp_cntrl & GP_CNTRL_HW_RF_KILL_SW != 0
    );
    info!(
        "iwm: int {:08x} int_mask {:08x} fh_int {:08x} gpio_in {:08x} reset {:08x} rf_id {:08x}",
        r.read32(CSR_INT),
        r.read32(CSR_INT_MASK),
        r.read32(CSR_FH_INT_STATUS),
        r.read32(CSR_GPIO_IN),
        r.read32(CSR_RESET),
        r.read32(CSR_HW_RF_ID)
    );
    info!(
        "iwm: msi cap {} msix vectors {:?} intx {}",
        d.find_capability(0x05).is_some(),
        d.msix_vectors(),
        d.intx().is_some()
    );
    Ok(())
}

pub fn init() {
    for d in pci::devices() {
        if d.ids.vendor != VENDOR_INTEL || !DEVICE_IDS.contains(&d.ids.device) {
            continue;
        }
        if let Err(e) = probe(d) {
            warn!("iwm: pci {}: {}", d.address, e);
        }
    }
}

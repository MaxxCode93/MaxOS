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

use crate::drivers::net::{self, NetDevice};
use crate::drivers::pci::{self, PciDevice};
use crate::object::{Error, KResult};
use crate::sync::SpinLock;
use crate::{info, warn};
use maxos_abi::{wifi, WifiAp, WifiInfo};

const DATA_QID: usize = 1;
const DATA_FIFO: u32 = 2; // AC_BE

struct DevSlot(Option<Dev>);
// SAFETY: all access to `Dev` is serialized by `IWM_DEV` SpinLock.
unsafe impl Send for DevSlot {}

static IWM_DEV: SpinLock<DevSlot> = SpinLock::new(DevSlot(None));
static IWM_NET_REGISTERED: SpinLock<bool> = SpinLock::new(false);

struct W4Conn {
    associated: bool,
    bssid: [u8; 6],
    mac: [u8; 6],
    seq: u16,
    tx_buf: [u8; 2048],
    tx_pending: bool,
    rx_drop: u64,
    ccmp: bool,
    tk: [u8; 16],
    tx_pn: u64,
    rx_pn: u64,
    gtk_set: bool,
    gtk_id: u8,
    gtk: [u8; 16],
    gtk_rx_pn: u64,
}

static W4_CONN: SpinLock<W4Conn> = SpinLock::new(W4Conn {
    associated: false,
    bssid: [0; 6],
    mac: [0; 6],
    seq: 1,
    tx_buf: [0; 2048],
    tx_pending: false,
    rx_drop: 0,
    ccmp: false,
    tk: [0; 16],
    tx_pn: 1,
    rx_pn: 0,
    gtk_set: false,
    gtk_id: 0,
    gtk: [0; 16],
    gtk_rx_pn: 0,
});

struct IwmNet;
static IWM_NET: IwmNet = IwmNet;

static WIFI: SpinLock<WifiInfo> = SpinLock::new(WifiInfo {
    flags: 0,
    ap_count: 0,
    mac: [0; 6],
    active_ssid_len: 0,
    active_signal: 0,
    active_ssid: [0; 32],
    aps: [WifiAp {
        bssid: [0; 6],
        channel: 0,
        security: 0,
        signal: 0,
        ssid_len: 0,
        _pad: [0; 2],
        ssid: [0; 32],
    }; wifi::MAX_APS],
});

/// Snapshot of the Wi-Fi adapter state and scanned access points (`sys::WIFI_INFO`).
pub fn wifi_info() -> WifiInfo {
    *WIFI.lock()
}

const VENDOR_INTEL: u16 = 0x8086;
/// Wireless 7265 (095a) and its 095b variant. The 3165/3166 share the family
/// but are out of scope until the 7265 works.
const DEVICE_IDS: [u16; 2] = [0x095a, 0x095b];

// CSR block (BAR0). W0 reads the first block; W2 uses the rest.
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
    {
        let mut w = WIFI.lock();
        w.flags |= wifi::FLAG_PRESENT;
        if gp_cntrl & GP_CNTRL_HW_RF_KILL_SW == 0 {
            w.flags |= wifi::FLAG_RF_KILL;
        }
    }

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
    if !crate::bootargs::has("noiwm") && hw_rev & 0xfff0 == HW_REV_TYPE_7265D {
        match bring_up(r, hw_rev) {
            Ok(()) => info!("iwm: W2/W3 bring-up done, device stopped again"),
            Err(e) => warn!("iwm: W2/W3 bring-up failed: {}", e),
        }
    }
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

// ---------------------------------------------------------------------------
// W2: synchronous bring-up to INIT firmware ALIVE + NVM/MAC read.
//
// Runs only with the `iwmtest` boot argument, polling instead of interrupts,
// and stops the device again afterwards. It is a hardware milestone probe,
// not the final driver shape: W3 turns this into a persistent device with
// MSI and the runtime firmware. Sequence and register values follow the
// public iwm/iwlwifi hardware definitions for the 7000 family.

use core::time::Duration;

use crate::drivers::virtio::dma::DmaBuf;
use crate::mm::mmio::MmioRegion;

const CSR_INT_COALESCING: usize = 0x004;
const CSR_GIO_REG: usize = 0x03c;
const CSR_UCODE_DRV_GP1_CLR: usize = 0x05c;
const CSR_MBOX_SET: usize = 0x088;
const CSR_MAC_SHADOW_REG_CTRL: usize = 0x0a8;
const CSR_GIO_CHICKEN_BITS: usize = 0x100;
const CSR_DBG_HPET_MEM: usize = 0x240;
const CSR_DBG_LINK_PWR_MGMT: usize = 0x250;

const HBUS_TARG_MEM_WADDR: usize = 0x410;
const HBUS_TARG_MEM_WDAT: usize = 0x418;
const HBUS_TARG_PRPH_WADDR: usize = 0x444;
const HBUS_TARG_PRPH_RADDR: usize = 0x448;
const HBUS_TARG_PRPH_WDAT: usize = 0x44c;
const HBUS_TARG_PRPH_RDAT: usize = 0x450;
const HBUS_TARG_WRPTR: usize = 0x460;

const FH_TFDIB_CTRL0_9: usize = 0x1948;
const FH_TFDIB_CTRL1_9: usize = 0x194c;
const FH_SRVC_CHNL_SRAM_ADDR_9: usize = 0x19c8;
const FH_KW_MEM_ADDR: usize = 0x197c;
const FH_MEM_CBBC_QUEUE0: usize = 0x19d0;
const FH_RSCSR_CHNL0_STTS_WPTR: usize = 0x1bc0;
const FH_RSCSR_CHNL0_RBDCB_BASE: usize = 0x1bc4;
const FH_RSCSR_CHNL0_WPTR: usize = 0x1bc8;
const FH_RSCSR_CHNL0_RDPTR: usize = 0x1bcc;
const FH_MEM_RCSR_CHNL0_CONFIG: usize = 0x1c00;
const FH_MEM_RCSR_CHNL0_FLUSH: usize = 0x1c10;
const FH_MEM_RSSR_RX_STATUS: usize = 0x1c44;
const FH_TCSR_CHNL_TX_CONFIG: usize = 0x1d00; // + 0x20 * channel
const FH_TX_CHICKEN_BITS: usize = 0x1e98;

const PRPH_APMG_CLK_EN: u32 = 0x3004;
const PRPH_APMG_CLK_DIS: u32 = 0x3008;
const PRPH_APMG_PS_CTRL: u32 = 0x300c;
const PRPH_APMG_PCIDEV_STT: u32 = 0x3010;
const PRPH_APMG_RTC_INT_STT: u32 = 0x301c;
const PRPH_LMPM_CHICK: u32 = 0xa01ff8;
const PRPH_SCD_TXFACT: u32 = 0xa02c10;
const PRPH_SCD_QUEUE_WRPTR: u32 = 0xa02c18; // + 4 * qid, qid < 20
const PRPH_SCD_QUEUE_RDPTR: u32 = 0xa02c68;
const PRPH_SCD_DRAM_BASE_ADDR: u32 = 0xa02c08;
const PRPH_SCD_QUEUE_STATUS_BITS: u32 = 0xa02d0c;
const PRPH_SCD_GP_CTRL: u32 = 0xa02da8;
const PRPH_SCD_AGGR_SEL: u32 = 0xa02e48;
const PRPH_SCD_CHAINEXT_EN: u32 = 0xa02e44;
const PRPH_SCD_EN_CTRL: u32 = 0xa02e54;

const GP_CNTRL_MAC_CLOCK_READY: u32 = 0x1;
const GP_CNTRL_INIT_DONE: u32 = 0x4;
const GP_CNTRL_MAC_ACCESS_REQ: u32 = 0x8;
const GP_CNTRL_GOING_TO_SLEEP: u32 = 0x10;

const INT_FH_TX: u32 = 1 << 27;
const INT_MASK_ALL: u32 = 0xba00_008b;

const N_RX: usize = 256;
const RX_BUF: usize = 4096;
const N_TFD: usize = 256;
const TFD_SIZE: usize = 128;
const CMD_QID: u32 = 0; // DQA firmware (enabled-capabilities bit 12 set)
const CMD_FIFO: u32 = 7;

fn sleep_ms(ms: u64) {
    crate::sched::sleep(Duration::from_millis(ms));
}

/// Register access with the NIC lock the PRPH/SRAM windows require.
struct Nic {
    r: MmioRegion,
    locks: u32,
}

impl Nic {
    fn read(&self, off: usize) -> u32 {
        self.r.read32(off)
    }
    fn write(&self, off: usize, v: u32) {
        self.r.write32(off, v);
    }
    fn set(&self, off: usize, bits: u32) {
        self.write(off, self.read(off) | bits);
    }
    fn clear(&self, off: usize, bits: u32) {
        self.write(off, self.read(off) & !bits);
    }

    /// Poll `off` until `(value & mask) == bits`, about `ms` milliseconds.
    fn poll(&self, off: usize, mask: u32, bits: u32, ms: u64) -> bool {
        for _ in 0..ms.max(1) {
            if self.read(off) & mask == bits {
                return true;
            }
            sleep_ms(1);
        }
        self.read(off) & mask == bits
    }

    fn lock(&mut self) -> bool {
        if self.locks > 0 {
            self.locks += 1;
            return true;
        }
        self.set(CSR_GP_CNTRL, GP_CNTRL_MAC_ACCESS_REQ);
        let ok = self.poll(
            CSR_GP_CNTRL,
            GP_CNTRL_MAC_CLOCK_READY | GP_CNTRL_GOING_TO_SLEEP,
            GP_CNTRL_MAC_CLOCK_READY,
            150,
        );
        if ok {
            self.locks = 1;
        }
        ok
    }

    fn unlock(&mut self) {
        if self.locks > 0 {
            self.locks -= 1;
            if self.locks == 0 {
                self.clear(CSR_GP_CNTRL, GP_CNTRL_MAC_ACCESS_REQ);
            }
        }
    }

    /// PRPH read; caller holds the NIC lock.
    fn prph_read(&self, addr: u32) -> u32 {
        self.write(HBUS_TARG_PRPH_RADDR, (addr & 0x000f_ffff) | (3 << 24));
        self.read(HBUS_TARG_PRPH_RDAT)
    }

    /// PRPH write; caller holds the NIC lock.
    fn prph_write(&self, addr: u32, v: u32) {
        self.write(HBUS_TARG_PRPH_WADDR, addr);
        self.write(HBUS_TARG_PRPH_WDAT, v);
    }

    fn prph_set(&self, addr: u32, bits: u32) {
        let v = self.prph_read(addr);
        self.prph_write(addr, v | bits);
    }

    fn prph_clear(&self, addr: u32, bits: u32) {
        let v = self.prph_read(addr);
        self.prph_write(addr, v & !bits);
    }

    /// Masked PRPH write in the APMG style: bits in `mask` come from `v`,
    /// the rest are preserved by the hardware.
    fn prph_write_masked(&self, addr: u32, v: u32, mask: u32) {
        self.prph_write(addr, (v & mask) | (mask << 16));
    }

    /// Write dwords into chip SRAM through the MEM window (auto-increment).
    /// Caller holds the NIC lock.
    fn mem_write(&self, addr: u32, words: &[u32]) {
        self.write(HBUS_TARG_MEM_WADDR, addr);
        for w in words {
            self.write(HBUS_TARG_MEM_WDAT, *w);
        }
    }

    fn rf_killed(&self) -> bool {
        self.read(CSR_GP_CNTRL) & GP_CNTRL_HW_RF_KILL_SW == 0
    }
}

fn set_hw_ready(nic: &Nic) -> bool {
    nic.set(CSR_HW_IF_CONFIG, HW_IF_CONFIG_NIC_READY);
    if nic.poll(CSR_HW_IF_CONFIG, HW_IF_CONFIG_NIC_READY, HW_IF_CONFIG_NIC_READY, 1) {
        nic.set(CSR_MBOX_SET, 0x20); // OS_ALIVE
        true
    } else {
        false
    }
}

fn prepare_card_hw(nic: &Nic) -> Result<(), &'static str> {
    if set_hw_ready(nic) {
        return Ok(());
    }
    nic.set(CSR_DBG_LINK_PWR_MGMT, 0x8000_0000);
    sleep_ms(1);
    for _ in 0..10 {
        nic.set(CSR_HW_IF_CONFIG, 0x0800_0000); // PREPARE
        for _ in 0..150 {
            if set_hw_ready(nic) {
                return Ok(());
            }
            sleep_ms(1);
        }
        sleep_ms(25);
    }
    Err("card never became ready")
}

fn apm_init(nic: &mut Nic) -> Result<(), &'static str> {
    nic.set(CSR_GIO_CHICKEN_BITS, 0x2000_0000 | 0x0080_0000);
    nic.set(CSR_DBG_HPET_MEM, 0xffff_0000);
    nic.set(CSR_HW_IF_CONFIG, 0x0008_0000); // HAP_WAKE_L1A
    nic.set(CSR_GP_CNTRL, GP_CNTRL_INIT_DONE);
    if !nic.poll(CSR_GP_CNTRL, GP_CNTRL_MAC_CLOCK_READY, GP_CNTRL_MAC_CLOCK_READY, 25) {
        return Err("MAC clock never ready in apm_init");
    }
    if !nic.lock() {
        return Err("NIC lock failed in apm_init");
    }
    nic.prph_write(PRPH_APMG_CLK_EN, 0x200); // DMA_CLK_RQT
    sleep_ms(1);
    nic.prph_set(PRPH_APMG_PCIDEV_STT, 0x800); // L1_ACT_DIS
    nic.prph_write(PRPH_APMG_RTC_INT_STT, 0x1000_0000);
    nic.unlock();
    Ok(())
}

fn start_hw(nic: &mut Nic) -> Result<(), &'static str> {
    prepare_card_hw(nic)?;
    nic.write(CSR_RESET, 0x80); // SW_RESET
    sleep_ms(5);
    apm_init(nic)?;
    nic.write(CSR_INT_MASK, 0x80); // rfkill interrupt only
    if nic.rf_killed() {
        warn!("iwm: hardware RF-kill switch is on");
    }
    Ok(())
}

fn nic_config(nic: &mut Nic, hw_rev: u32, phy_cfg: u32) -> Result<(), &'static str> {
    let mac_step = (hw_rev >> 2) & 0x3;
    let mac_dash = hw_rev & 0x3;
    let radio_type = phy_cfg & 0x3;
    let radio_step = (phy_cfg >> 2) & 0x3;
    let radio_dash = (phy_cfg >> 4) & 0x3;
    let reg = mac_dash | (mac_step << 2) | (radio_type << 10) | (radio_dash << 12)
        | (radio_step << 14);
    let mask = 0x3 | 0xc | 0xc00 | 0x3000 | 0xc000 | 0x100 | 0x200;
    let v = (nic.read(CSR_HW_IF_CONFIG) & !mask) | reg;
    nic.write(CSR_HW_IF_CONFIG, v);
    if !nic.lock() {
        return Err("NIC lock failed in nic_config");
    }
    nic.prph_write_masked(PRPH_APMG_PS_CTRL, 0x0040_0000, 0x0040_0000);
    nic.unlock();
    Ok(())
}

/// One RX packet copied out of a DMA buffer.
struct Packet {
    code: u8,
    flags: u8,
    idx: u8,
    qid: u8,
    len: usize,
    data: [u8; 2048],
}

struct Dev {
    nic: Nic,
    rx_ring: DmaBuf,
    rx_status: DmaBuf,
    rx_mem: DmaBuf,
    rx_cursor: usize,
    tx_ring: DmaBuf,
    tx_data_ring: DmaBuf,
    tx_data_buf: DmaBuf,
    tx_data_idx: usize,
    bc_table: DmaBuf,
    keep_warm: DmaBuf,
    fw_dma: DmaBuf,
    cmd_buf: DmaBuf,
    cmd_idx: usize,
    scd_base: u32,
}

impl Dev {
    fn rx_init(&mut self) -> Result<(), &'static str> {
        for i in 0..N_RX {
            let pa = self.rx_mem.pa(i * RX_BUF).as_usize() as u64;
            self.rx_ring.write::<u32>(i * 4, (pa >> 8) as u32);
        }
        self.rx_status.write_bytes(0, &[0u8; 16]);
        // Disable RX DMA channel 0 first.
        if !self.nic.lock() {
            return Err("NIC lock failed in rx_init");
        }
        self.nic.write(FH_MEM_RCSR_CHNL0_CONFIG, 0);
        let idle = self.nic.poll(FH_MEM_RSSR_RX_STATUS, 0x0100_0000, 0x0100_0000, 10);
        if !idle {
            self.nic.unlock();
            return Err("RX DMA channel never went idle");
        }
        self.nic.write(0x1c08, 0);
        self.nic.write(FH_MEM_RCSR_CHNL0_FLUSH, 0);
        self.nic.write(FH_RSCSR_CHNL0_RDPTR, 0);
        self.nic.write(FH_RSCSR_CHNL0_WPTR, 0);
        let ring_pa = self.rx_ring.pa(0).as_usize() as u64;
        self.nic.write(FH_RSCSR_CHNL0_RBDCB_BASE, (ring_pa >> 8) as u32);
        let st_pa = self.rx_status.pa(0).as_usize() as u64;
        self.nic.write(FH_RSCSR_CHNL0_STTS_WPTR, (st_pa >> 4) as u32);
        self.nic.write(FH_MEM_RCSR_CHNL0_CONFIG, 0x8080_1114);
        self.nic.r.write8(CSR_INT_COALESCING, 0x40);
        self.nic.unlock();
        self.nic.write(FH_RSCSR_CHNL0_WPTR, 8);
        self.rx_cursor = 0;
        Ok(())
    }

    fn tx_init(&mut self) -> Result<(), &'static str> {
        if !self.nic.lock() {
            return Err("NIC lock failed in tx_init");
        }
        self.nic.prph_write(PRPH_SCD_TXFACT, 0);
        let kw_pa = self.keep_warm.pa(0).as_usize() as u64;
        self.nic.write(FH_KW_MEM_ADDR, (kw_pa >> 4) as u32);
        let ring_pa = self.tx_ring.pa(0).as_usize() as u64;
        self.nic
            .write(FH_MEM_CBBC_QUEUE0 + 4 * CMD_QID as usize, (ring_pa >> 8) as u32);
        let data_pa = self.tx_data_ring.pa(0).as_usize() as u64;
        self.nic
            .write(FH_MEM_CBBC_QUEUE0 + 4 * DATA_QID, (data_pa >> 8) as u32);
        self.nic.prph_set(PRPH_SCD_GP_CTRL, (1 << 18) | 1);
        self.nic.unlock();
        Ok(())
    }

    /// Drain closed RX buffers, calling `f` for each packet. Returns how
    /// many packets were seen.
    fn rx_drain<F: FnMut(&Packet)>(&mut self, mut f: F) -> usize {
        let closed = (self.rx_status.read::<u16>(0) & 0xfff) as usize & (N_RX - 1);
        let mut seen = 0;
        while self.rx_cursor != closed {
            let base = self.rx_cursor * RX_BUF;
            let mut off = 0usize;
            loop {
                if off + 8 > RX_BUF {
                    break;
                }
                let len_flags = self.rx_mem.read::<u32>(base + off);
                let frame_len = (len_flags & 0x3fff) as usize;
                if len_flags == 0x5555_0000 || frame_len < 4 || off + 4 + frame_len > RX_BUF {
                    break;
                }
                let mut pkt = Packet {
                    code: self.rx_mem.read::<u8>(base + off + 4),
                    flags: self.rx_mem.read::<u8>(base + off + 5),
                    idx: self.rx_mem.read::<u8>(base + off + 6),
                    qid: self.rx_mem.read::<u8>(base + off + 7),
                    len: (frame_len - 4).min(2048),
                    data: [0; 2048],
                };
                if pkt.code == 0 && pkt.idx == 0 && pkt.qid == 0 {
                    break;
                }
                self.rx_mem
                    .read_bytes(base + off + 8, &mut pkt.data[..pkt.len]);
                f(&pkt);
                seen += 1;
                off += (4 + frame_len + 0x3f) & !0x3f;
            }
            self.rx_cursor = (self.rx_cursor + 1) & (N_RX - 1);
        }
        if seen > 0 || closed != 0 {
            let wptr = (closed.wrapping_sub(1) & !7) & (N_RX - 1);
            self.nic.write(FH_RSCSR_CHNL0_WPTR, wptr as u32);
        }
        seen
    }

    /// Upload one firmware section through FH service channel 9.
    fn load_section(&mut self, offset: u32, data: &[u8]) -> Result<(), &'static str> {
        let mut done = 0usize;
        while done < data.len() {
            let chunk = (data.len() - done).min(0x2_0000);
            self.fw_dma.write_bytes(0, &data[done..done + chunk]);
            let dest = offset + done as u32;
            let extended = (0x4_0000..=0x5_7fff).contains(&dest);
            if !self.nic.lock() {
                return Err("NIC lock failed loading firmware");
            }
            if extended {
                self.nic.prph_set(PRPH_LMPM_CHICK, 1);
            }
            let cfg = FH_TCSR_CHNL_TX_CONFIG + 0x20 * 9;
            self.nic.write(cfg, 0);
            self.nic.write(FH_SRVC_CHNL_SRAM_ADDR_9, dest);
            let pa = self.fw_dma.pa(0).as_usize() as u64;
            self.nic.write(FH_TFDIB_CTRL0_9, pa as u32);
            self.nic
                .write(FH_TFDIB_CTRL1_9, (((pa >> 32) as u32 & 0xf) << 28) | chunk as u32);
            self.nic.write(cfg + 8, 0x0010_1003); // TX_BUF_STS
            self.nic.write(CSR_INT, INT_FH_TX);
            self.nic.write(cfg, 0x8010_0000);
            self.nic.unlock();
            let ok = self.nic.poll(CSR_INT, INT_FH_TX, INT_FH_TX, 1000);
            self.nic.write(CSR_INT, INT_FH_TX);
            self.nic.write(CSR_FH_INT_STATUS, 0x3);
            if extended && self.nic.lock() {
                self.nic.prph_clear(PRPH_LMPM_CHICK, 1);
                self.nic.unlock();
            }
            if !ok {
                return Err("firmware chunk DMA timed out");
            }
            done += chunk;
        }
        Ok(())
    }

    fn post_alive(&mut self) -> Result<(), &'static str> {
        // Zero scheduler context/status/translation SRAM.
        if !self.nic.lock() {
            return Err("NIC lock failed in post_alive");
        }
        let zeros = [0u32; 32];
        let mut addr = self.scd_base + 0x600;
        while addr < self.scd_base + 0x808 {
            self.nic.mem_write(addr, &zeros);
            addr += 128;
        }
        let bc_pa = self.bc_table.pa(0).as_usize() as u64;
        self.nic
            .prph_write(PRPH_SCD_DRAM_BASE_ADDR, (bc_pa >> 10) as u32);
        self.nic.prph_write(PRPH_SCD_CHAINEXT_EN, 0);
        // Enable the command queue.
        self.nic.write(HBUS_TARG_WRPTR, CMD_QID << 8);
        self.nic
            .prph_write(PRPH_SCD_QUEUE_STATUS_BITS + 4 * CMD_QID, 0x0008_0000);
        self.nic.prph_clear(PRPH_SCD_AGGR_SEL, 1 << CMD_QID);
        self.nic.prph_write(PRPH_SCD_QUEUE_RDPTR + 4 * CMD_QID, 0);
        self.nic.mem_write(
            self.scd_base + 0x600 + CMD_QID * 8,
            &[0, 0x0040_0040],
        );
        self.nic.prph_write(
            PRPH_SCD_QUEUE_STATUS_BITS + 4 * CMD_QID,
            0x017f_0000 | 0x10 | 0x8 | CMD_FIFO,
        );
        self.nic.prph_set(PRPH_SCD_EN_CTRL, 1 << CMD_QID);
        // Also enable DATA_QID (queue 0, AC_BE FIFO 2) for W4 management/data TX.
        self.nic.write(HBUS_TARG_WRPTR, (DATA_QID as u32) << 8);
        self.nic
            .prph_write(PRPH_SCD_QUEUE_STATUS_BITS + 4 * DATA_QID as u32, 0x0008_0000);
        self.nic.prph_clear(PRPH_SCD_AGGR_SEL, 1 << DATA_QID);
        self.nic.prph_write(PRPH_SCD_QUEUE_RDPTR + 4 * DATA_QID as u32, 0);
        self.nic.mem_write(
            self.scd_base + 0x600 + DATA_QID as u32 * 8,
            &[0, 0x0040_0040],
        );
        self.nic.prph_write(
            PRPH_SCD_QUEUE_STATUS_BITS + 4 * DATA_QID as u32,
            0x017f_0000 | 0x10 | 0x8 | DATA_FIFO,
        );
        self.nic.prph_set(PRPH_SCD_EN_CTRL, 1 << DATA_QID);
        self.nic.prph_write(PRPH_SCD_TXFACT, 0xff);
        for chnl in 0..8 {
            self.nic
                .write(FH_TCSR_CHNL_TX_CONFIG + 0x20 * chnl, 0x8000_0008);
        }
        self.nic.set(FH_TX_CHICKEN_BITS, 0x2);
        self.nic.unlock();
        // Re-enable L1-Active.
        if self.nic.lock() {
            self.nic.prph_clear(PRPH_APMG_PCIDEV_STT, 0x800);
            self.nic.unlock();
        }
        Ok(())
    }

    /// Send one host command; wait up to 1 s for its response when `want_resp`.
    /// Returns the response packet (payload copied out).
    fn send_cmd(
        &mut self,
        code: u8,
        payload: &[u8],
        want_resp: bool,
    ) -> Result<Option<Packet>, &'static str> {
        let idx = self.cmd_idx;
        let total = 4 + payload.len();
        self.cmd_buf.write_bytes(0, &[code, 0, idx as u8, CMD_QID as u8]);
        self.cmd_buf.write_bytes(4, payload);
        // TFD: one TB pointing at the command buffer.
        let tfd = idx * TFD_SIZE;
        self.tx_ring.write_bytes(tfd, &[0u8; TFD_SIZE]);
        self.tx_ring.write::<u8>(tfd + 12, 1); // num_tbs
        let pa = self.cmd_buf.pa(0).as_usize() as u64;
        self.tx_ring.write_bytes(tfd + 13, &(pa as u32).to_le_bytes());
        let hi_len = (((pa >> 32) as u16 & 0xf) | ((total as u16) << 4)).to_le_bytes();
        self.tx_ring.write_bytes(tfd + 17, &hi_len);
        // Scheduler byte-count table entry (duplicated below index 64).
        let bc = 8u16; // sta 0, len 0 + CRC + delimiter
        let bc_off = (CMD_QID as usize * 320 + idx) * 2;
        self.bc_table.write::<u16>(bc_off, bc);
        if idx < 64 {
            self.bc_table.write::<u16>(bc_off + 256 * 2, bc);
        }
        self.cmd_idx = (idx + 1) & (N_TFD - 1);
        self.nic
            .write(HBUS_TARG_WRPTR, (CMD_QID << 8) | self.cmd_idx as u32);
        if !want_resp {
            return Ok(None);
        }
        let mut resp: Option<Packet> = None;
        for _ in 0..1000 {
            self.rx_drain(|pkt| {
                if pkt.code == code && pkt.idx as usize == idx && pkt.qid & 0x80 == 0 {
                    resp = Some(Packet {
                        code: pkt.code,
                        flags: pkt.flags,
                        idx: pkt.idx,
                        qid: pkt.qid,
                        len: pkt.len,
                        data: pkt.data,
                    });
                }
            });
            if resp.is_some() {
                return Ok(resp);
            }
            sleep_ms(1);
        }
        Err("command response timed out")
    }

    fn stop(&mut self) {
        self.nic.write(CSR_INT_MASK, 0);
        self.nic.write(CSR_INT, 0xffff_ffff);
        self.nic.write(CSR_FH_INT_STATUS, 0xffff_ffff);
        if self.nic.lock() {
            self.nic.prph_write(PRPH_SCD_TXFACT, 0);
            self.nic.prph_write(PRPH_APMG_CLK_DIS, 0x200);
            self.nic.unlock();
        }
        self.nic.clear(CSR_GP_CNTRL, GP_CNTRL_MAC_ACCESS_REQ);
        self.nic.write(CSR_RESET, 0x80);
        sleep_ms(5);
    }
}

/// W2 milestone: INIT firmware ALIVE, then NVM/MAC. Synchronous, polled,
/// stops the device at the end either way.
fn bring_up(r: MmioRegion, hw_rev: u32) -> Result<(), &'static str> {
    let fw = maxos_iwm_fw::Firmware::parse(FW_7265D).map_err(|_| "firmware parse")?;
    let phy_cfg = fw.find_u32(maxos_iwm_fw::tlv::PHY_SKU).unwrap_or(0);
    let mut dev = Dev {
        nic: Nic { r, locks: 0 },
        rx_ring: DmaBuf::new(N_RX * 4).ok_or("no memory")?,
        rx_status: DmaBuf::new(16).ok_or("no memory")?,
        rx_mem: DmaBuf::new(N_RX * RX_BUF).ok_or("no memory")?,
        rx_cursor: 0,
        tx_ring: DmaBuf::new(N_TFD * TFD_SIZE).ok_or("no memory")?,
        tx_data_ring: DmaBuf::new(N_TFD * TFD_SIZE).ok_or("no memory")?,
        tx_data_buf: DmaBuf::new(4096).ok_or("no memory")?,
        tx_data_idx: 0,
        bc_table: DmaBuf::new(32 * 320 * 2).ok_or("no memory")?,
        keep_warm: DmaBuf::new(4096).ok_or("no memory")?,
        fw_dma: DmaBuf::new(256 * 1024).ok_or("no memory")?,
        cmd_buf: DmaBuf::new(4096).ok_or("no memory")?,
        cmd_idx: 0,
        scd_base: 0,
    };
    let result = bring_up_inner(&mut dev, &fw, hw_rev, phy_cfg);
    if result.is_ok() {
        *IWM_DEV.lock() = DevSlot(Some(dev));
    } else {
        dev.stop();
    }
    result
}

fn bring_up_inner(
    dev: &mut Dev,
    fw: &maxos_iwm_fw::Firmware,
    hw_rev: u32,
    phy_cfg: u32,
) -> Result<(), &'static str> {
    start_hw(&mut dev.nic)?;
    info!("iwm: W2 hw started, rf_killed {}", dev.nic.rf_killed());

    // nic_init: apm again, VMAIN power, config, rings.
    dev.nic.write(CSR_INT, 0xffff_ffff);
    apm_init(&mut dev.nic)?;
    if !dev.nic.lock() {
        return Err("NIC lock failed (VMAIN)");
    }
    dev.nic.prph_write_masked(PRPH_APMG_PS_CTRL, 0, 0x0300_0000);
    dev.nic.unlock();
    nic_config(&mut dev.nic, hw_rev, phy_cfg)?;
    dev.rx_init()?;
    dev.tx_init()?;
    dev.nic.set(CSR_MAC_SHADOW_REG_CTRL, 0x800f_ffff);
    info!("iwm: W2 rings up (rx {} bufs, cmd qid {})", N_RX, CMD_QID);

    // RF-kill handshake, then load INIT sections.
    dev.nic.write(CSR_UCODE_DRV_GP1_CLR, 0x2);
    dev.nic.write(CSR_UCODE_DRV_GP1_CLR, 0x4);
    dev.nic.write(CSR_INT, 0xffff_ffff);
    dev.nic.write(CSR_INT_MASK, INT_FH_TX);
    dev.nic.write(CSR_UCODE_DRV_GP1_CLR, 0x2);
    dev.nic.write(CSR_UCODE_DRV_GP1_CLR, 0x2);
    for s in fw.sections(maxos_iwm_fw::tlv::SEC_INIT) {
        dev.load_section(s.offset, s.data)?;
        info!(
            "iwm: W2 init section @{:#x} {} KiB loaded",
            s.offset,
            s.data.len() / 1024
        );
    }
    dev.nic.write(CSR_INT_MASK, INT_MASK_ALL);
    dev.nic.write(CSR_RESET, 0); // release the chip processor
    info!("iwm: W2 INIT firmware started, waiting ALIVE");

    // Wait for the ALIVE notification (id 0x1) on the RX ring.
    let mut alive: Option<Packet> = None;
    for _ in 0..1000 {
        dev.rx_drain(|pkt| {
            if pkt.code == 0x1 {
                alive = Some(Packet {
                    code: pkt.code,
                    flags: pkt.flags,
                    idx: pkt.idx,
                    qid: pkt.qid,
                    len: pkt.len,
                    data: pkt.data,
                });
            } else {
                info!(
                    "iwm: W2 rx notif code {:#x} flags {:#x} qid {:#x} len {}",
                    pkt.code, pkt.flags, pkt.qid, pkt.len
                );
            }
        });
        if alive.is_some() {
            break;
        }
        sleep_ms(1);
    }
    let alive = alive.ok_or("no ALIVE from INIT firmware")?;
    let status = u16::from_le_bytes([alive.data[0], alive.data[1]]);
    let flags = u16::from_le_bytes([alive.data[2], alive.data[3]]);
    dev.scd_base = u32::from_le_bytes([
        alive.data[40],
        alive.data[41],
        alive.data[42],
        alive.data[43],
    ]);
    info!(
        "iwm: W2 ALIVE len {} status {:#x} flags {:#x} scd_base {:#x}",
        alive.len, status, flags, dev.scd_base
    );
    if status != 0xcafe {
        return Err("ALIVE status not OK");
    }

    dev.post_alive()?;
    info!("iwm: W2 scheduler up, command queue enabled");

    // BT coex config (7000 family), no response expected.
    let mut bt = [0u8; 8];
    bt[0..4].copy_from_slice(&3u32.to_le_bytes());
    bt[4..8].copy_from_slice(&0x10u32.to_le_bytes());
    dev.send_cmd(0x9b, &bt, false)?;

    // Read NVM HW section (type 0) first chunk; MAC at byte 0x2a, pairs swapped.
    let mut req = [0u8; 8];
    // op_code 0 (read), target 0, type 0, offset 0, length 2048
    req[6..8].copy_from_slice(&2048u16.to_le_bytes());
    let resp = dev
        .send_cmd(0x88, &req, true)?
        .ok_or("empty NVM response")?;
    if resp.flags & 0x40 != 0 || resp.len < 8 {
        return Err("NVM read failed");
    }
    let nvm_len = u16::from_le_bytes([resp.data[2], resp.data[3]]) as usize;
    let nvm_status = u16::from_le_bytes([resp.data[6], resp.data[7]]);
    info!(
        "iwm: W2 NVM HW chunk len {} status {}",
        nvm_len, nvm_status
    );
    if nvm_status != 0 || nvm_len < 0x30 {
        return Err("NVM HW section too short");
    }
    let d = &resp.data[8..];
    let mac = [d[0x2b], d[0x2a], d[0x2d], d[0x2c], d[0x2f], d[0x2e]];
    WIFI.lock().mac = mac;
    info!(
        "iwm: W2 MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} -- W2 PASS",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
    );

    // ---- W3: INIT calibration -> Runtime (SEC_RT) -> Scan ----
    let mut phy_db: alloc::vec::Vec<alloc::vec::Vec<u8>> = alloc::vec::Vec::new();
    let mut phy_cfg_cmd = [0u8; 24];
    phy_cfg_cmd[0..4].copy_from_slice(&phy_cfg.to_le_bytes());
    phy_cfg_cmd[4..8].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
    phy_cfg_cmd[8..12].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
    let _ = dev.send_cmd(0x6a, &phy_cfg_cmd, true);

    let mut init_done = false;
    for _ in 0..500 {
        dev.rx_drain(|pkt| match pkt.code {
            0x6b => {
                // CALIB_RES_NOTIF_PHY_DB: keep payload to replay to SEC_RT.
                if pkt.len >= 4 {
                    phy_db.push(pkt.data[..pkt.len].to_vec());
                }
            }
            0x04 => init_done = true, // INIT_COMPLETE_NOTIF
            _ => {}
        });
        if init_done {
            break;
        }
        sleep_ms(1);
    }
    info!(
        "iwm: W3 INIT calib done={} phy_db={}",
        init_done,
        phy_db.len()
    );

    // Stop INIT firmware and boot Runtime (SEC_RT) firmware.
    dev.stop();
    dev.rx_cursor = 0;
    dev.cmd_idx = 0;
    dev.scd_base = 0;

    start_hw(&mut dev.nic)?;
    dev.nic.write(CSR_INT, 0xffff_ffff);
    apm_init(&mut dev.nic)?;
    if !dev.nic.lock() {
        return Err("NIC lock failed (RT VMAIN)");
    }
    dev.nic.prph_write_masked(PRPH_APMG_PS_CTRL, 0, 0x0300_0000);
    dev.nic.unlock();
    nic_config(&mut dev.nic, hw_rev, phy_cfg)?;
    dev.rx_init()?;
    dev.tx_init()?;
    dev.nic.set(CSR_MAC_SHADOW_REG_CTRL, 0x800f_ffff);

    dev.nic.write(CSR_UCODE_DRV_GP1_CLR, 0x2);
    dev.nic.write(CSR_UCODE_DRV_GP1_CLR, 0x4);
    dev.nic.write(CSR_INT, 0xffff_ffff);
    dev.nic.write(CSR_INT_MASK, INT_FH_TX);
    dev.nic.write(CSR_UCODE_DRV_GP1_CLR, 0x2);
    dev.nic.write(CSR_UCODE_DRV_GP1_CLR, 0x2);
    for s in fw.sections(maxos_iwm_fw::tlv::SEC_RT) {
        dev.load_section(s.offset, s.data)?;
    }
    dev.nic.write(CSR_INT_MASK, INT_MASK_ALL);
    dev.nic.write(CSR_RESET, 0);
    info!("iwm: W3 RT firmware started, waiting ALIVE");

    let mut rt_alive: Option<Packet> = None;
    for _ in 0..1000 {
        dev.rx_drain(|pkt| {
            if pkt.code == 0x1 {
                rt_alive = Some(Packet {
                    code: pkt.code,
                    flags: pkt.flags,
                    idx: pkt.idx,
                    qid: pkt.qid,
                    len: pkt.len,
                    data: pkt.data,
                });
            }
        });
        if rt_alive.is_some() {
            break;
        }
        sleep_ms(1);
    }
    let rt_alive = rt_alive.ok_or("no ALIVE from RT firmware")?;
    let rt_status = u16::from_le_bytes([rt_alive.data[0], rt_alive.data[1]]);
    dev.scd_base = u32::from_le_bytes([
        rt_alive.data[40],
        rt_alive.data[41],
        rt_alive.data[42],
        rt_alive.data[43],
    ]);
    if rt_status != 0xcafe {
        return Err("RT ALIVE status not OK");
    }
    dev.post_alive()?;
    info!("iwm: W3 RT ALIVE ok, scd_base {:#x}", dev.scd_base);

    // Replay BT coex, PHY_DB entries, PHY_CFG and TX_ANT_CFG to runtime firmware.
    let _ = dev.send_cmd(0x9b, &bt, false);
    for entry in &phy_db {
        let _ = dev.send_cmd(0x6c, entry, true);
    }
    let mut rt_phy_cfg = [0u8; 24];
    rt_phy_cfg[0..4].copy_from_slice(&phy_cfg.to_le_bytes());
    let _ = dev.send_cmd(0x6a, &rt_phy_cfg, true);
    let tx_ant = ((phy_cfg >> 4) & 0xf).max(1);
    let _ = dev.send_cmd(0x98, &tx_ant.to_le_bytes(), true);

    // Passive UMAC scan on 2.4 GHz channels 1..=13 (SCAN_REQ_UMAC = 0x0d).
    // Header (36 bytes) + 13 channel entries (8 bytes each) = 140 bytes.
    let channels: [u8; 13] = [1, 6, 11, 2, 3, 4, 5, 7, 8, 9, 10, 12, 13];
    let mut scan = [0u8; 36 + 13 * 8];
    scan[0..4].copy_from_slice(&1u32.to_le_bytes()); // uid = 1
    scan[4..8].copy_from_slice(&0x100u32.to_le_bytes()); // ooc_priority = HIGH
    // general_flags (u32 at 8..12): bit 0 = PASSIVE (1)
    scan[8..12].copy_from_slice(&1u32.to_le_bytes());
    // extended_flags / scan_start_mac_id / active_dwell / passive_dwell / fragmented_dwell / max_out_time / suspend_time / scan_priority
    scan[16] = 10; // active_dwell (ms)
    scan[17] = 110; // passive_dwell (ms)
    scan[28..32].copy_from_slice(&2u32.to_le_bytes()); // scan_priority = HIGH
    scan[32..36].copy_from_slice(&(channels.len() as u32).to_le_bytes()); // channel_num (v1)
    for (i, &ch) in channels.iter().enumerate() {
        let off = 36 + i * 8;
        scan[off] = ch; // channel_num
        scan[off + 1] = 1; // iter_count
        // iter_interval = 0 (u16), flags = 0 (u32)
    }
    let scan_resp = dev.send_cmd(0x0d, &scan, true);
    info!("iwm: W3 scan requested ok={}", scan_resp.is_ok());

    let mut seen_bssids: alloc::vec::Vec<[u8; 6]> = alloc::vec::Vec::new();
    let mut scan_done = false;
    let mut last_ch: u8 = 0;
    for _ in 0..2500 {
        dev.rx_drain(|pkt| match pkt.code {
            0x0f => scan_done = true, // SCAN_COMPLETE_UMAC
            0xc0 => {
                // RX_PHY_INFO: channel at bytes 18..20.
                if pkt.len >= 20 {
                    last_ch = pkt.data[18];
                }
            }
            0xc1 => {
                // RX_MPDU_CMD: u16 byte_count, u16 phy_info, then 802.11 frame.
                if pkt.len < 4 + 36 {
                    return;
                }
                let byte_count = u16::from_le_bytes([pkt.data[0], pkt.data[1]]) as usize;
                let frame_end = (4 + byte_count).min(pkt.len);
                let frame = &pkt.data[4..frame_end];
                if frame.len() < 36 {
                    return;
                }
                let fc = u16::from_le_bytes([frame[0], frame[1]]);
                let ftype = (fc >> 2) & 0x3;
                let subtype = (fc >> 4) & 0xf;
                if ftype != 0 || (subtype != 8 && subtype != 5) {
                    return;
                }
                let mut bssid = [0u8; 6];
                bssid.copy_from_slice(&frame[16..22]);
                if seen_bssids.contains(&bssid) {
                    return;
                }
                seen_bssids.push(bssid);

                let cap = u16::from_le_bytes([frame[34], frame[35]]);
                let mut ssid: &[u8] = b"";
                let mut ch = last_ch;
                let mut rsn = false;
                let mut pos = 36usize;
                while pos + 2 <= frame.len() {
                    let tag = frame[pos];
                    let elen = frame[pos + 1] as usize;
                    if pos + 2 + elen > frame.len() {
                        break;
                    }
                    let val = &frame[pos + 2..pos + 2 + elen];
                    match tag {
                        0 => ssid = val,
                        3 if elen == 1 => ch = val[0],
                        48 => rsn = true,
                        _ => {}
                    }
                    pos += 2 + elen;
                }
                let (sec, sec_code) = if rsn {
                    ("WPA2", wifi::SEC_WPA2)
                } else if cap & (1 << 4) != 0 {
                    ("WEP/WPA", wifi::SEC_WEP_WPA)
                } else {
                    ("Open", wifi::SEC_OPEN)
                };
                {
                    let mut w = WIFI.lock();
                    let idx = w.ap_count as usize;
                    if idx < wifi::MAX_APS {
                        let mut ap = WifiAp {
                            bssid,
                            channel: ch,
                            security: sec_code,
                            signal: 75,
                            ssid_len: ssid.len().min(32) as u8,
                            _pad: [0; 2],
                            ssid: [0; 32],
                        };
                        ap.ssid[..ap.ssid_len as usize].copy_from_slice(&ssid[..ap.ssid_len as usize]);
                        w.aps[idx] = ap;
                        w.ap_count += 1;
                    }
                }
                let ssid_str = core::str::from_utf8(ssid).unwrap_or("<non-utf8>");
                info!(
                    "iwm: W3 ap {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} ch {} [{}] \"{}\"",
                    bssid[0], bssid[1], bssid[2], bssid[3], bssid[4], bssid[5],
                    ch, sec, ssid_str
                );
            }
            _ => {}
        });
        if scan_done {
            break;
        }
        sleep_ms(1);
    }
    info!(
        "iwm: W3 PASS ({} APs found, scan_done={})",
        seen_bssids.len(),
        scan_done
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// W4: Open-network association & 802.3 <-> 802.11 NetDevice data path.

impl Dev {
    fn send_tx_frame(&mut self, sta_id: u8, rate_n_flags: u32, frame: &[u8]) {
        // TX_CMD (0x1c): 4-byte host cmd header + 48-byte iwl_tx_cmd_v6 + 802.11 frame.
        const TX_HDR: usize = 4 + 48;
        if frame.len() + TX_HDR > 2048 {
            return;
        }
        let idx = self.tx_data_idx;
        let total = TX_HDR + frame.len();
        let mut hdr = [0u8; TX_HDR];
        hdr[0] = 0x1c; // TX_CMD
        hdr[2] = idx as u8;
        hdr[3] = DATA_QID as u8;
        // iwl_tx_cmd_v6: len(u16) at +4, flags(u32) at +12, rate_n_flags(u32) at +20, sta_id(u8) at +24
        hdr[4..6].copy_from_slice(&(frame.len() as u16).to_le_bytes());
        hdr[12..16].copy_from_slice(&0x0000_0008u32.to_le_bytes()); // TX_CMD_FLG_ACK
        hdr[20..24].copy_from_slice(&rate_n_flags.to_le_bytes());
        hdr[24] = sta_id;
        self.tx_data_buf.write_bytes(0, &hdr);
        self.tx_data_buf.write_bytes(TX_HDR, frame);

        let tfd = idx * TFD_SIZE;
        self.tx_data_ring.write_bytes(tfd, &[0u8; TFD_SIZE]);
        self.tx_data_ring.write::<u8>(tfd + 12, 1);
        let pa = self.tx_data_buf.pa(0).as_usize() as u64;
        self.tx_data_ring.write_bytes(tfd + 13, &(pa as u32).to_le_bytes());
        let hi_len = (((pa >> 32) as u16 & 0xf) | ((total as u16) << 4)).to_le_bytes();
        self.tx_data_ring.write_bytes(tfd + 17, &hi_len);

        let bc = ((sta_id as u16) << 12) | ((frame.len() as u16 + 4) & 0xfff);
        let bc_off = (DATA_QID * 320 + idx) * 2;
        self.bc_table.write::<u16>(bc_off, bc);
        if idx < 64 {
            self.bc_table.write::<u16>(bc_off + 256 * 2, bc);
        }
        self.tx_data_idx = (idx + 1) & (N_TFD - 1);
        self.nic
            .write(HBUS_TARG_WRPTR, ((DATA_QID as u32) << 8) | self.tx_data_idx as u32);
    }
}

/// RSN Information Element for WPA2-PSK (CCMP-128 pairwise + group, PSK AKM).
const RSN_IE_WPA2_CCMP: [u8; 22] = [
    48, 20, // Tag: RSN (48), Length: 20
    0x01, 0x00, // Version 1
    0x00, 0x0f, 0xac, 0x04, // Group cipher: CCMP-128
    0x01, 0x00, // Pairwise cipher count: 1
    0x00, 0x0f, 0xac, 0x04, // Pairwise cipher: CCMP-128
    0x01, 0x00, // AKM count: 1
    0x00, 0x0f, 0xac, 0x02, // AKM: PSK
    0x00, 0x00, // RSN Capabilities
];

/// Builds the 22-byte CCMP AAD (for 3-address 802.11 data frames) and 13-byte CCM nonce.
fn ccmp_aad_and_nonce(hdr: &[u8], addr2: &[u8; 6], pn: u64, priority: u8) -> ([u8; 22], [u8; 13]) {
    let mut aad = [0u8; 22];
    let fc = u16::from_le_bytes([hdr[0], hdr[1]]);
    // Mask FC: clear retry(11), pwr_mgmt(12), more_data(13), order(15); force protected(14)=1;
    // mask subtype bits 4..6 when data frame.
    let masked_fc = (fc & 0x000f) | 0x4000 | (fc & 0x0300);
    aad[0..2].copy_from_slice(&masked_fc.to_le_bytes());
    aad[2..8].copy_from_slice(&hdr[4..10]);   // Addr1
    aad[8..14].copy_from_slice(&hdr[10..16]); // Addr2
    aad[14..20].copy_from_slice(&hdr[16..22]); // Addr3
    let seq = u16::from_le_bytes([hdr[22], hdr[23]]) & 0x000f;
    aad[20..22].copy_from_slice(&seq.to_le_bytes());

    let pn_b = pn.to_be_bytes();
    let mut nonce = [0u8; 13];
    nonce[0] = priority & 0x0f;
    nonce[1..7].copy_from_slice(addr2);
    nonce[7..13].copy_from_slice(&pn_b[2..8]); // PN5..PN0
    (aad, nonce)
}

fn send_eapol_frame(dev: &mut Dev, bssid: &[u8; 6], mac: &[u8; 6], seq: &mut u16, eapol: &[u8]) {
    let mut f = [0u8; 512];
    let s = *seq;
    *seq = seq.wrapping_add(1) & 0x0fff;
    f[0..2].copy_from_slice(&0x0108u16.to_le_bytes()); // Data, ToDS=1
    f[4..10].copy_from_slice(bssid);
    f[10..16].copy_from_slice(mac);
    f[16..22].copy_from_slice(bssid);
    f[22..24].copy_from_slice(&(s << 4).to_le_bytes());
    f[24..30].copy_from_slice(&[0xaa, 0xaa, 0x03, 0x00, 0x00, 0x00]);
    f[30..32].copy_from_slice(&0x888eu16.to_be_bytes());
    let n = eapol.len().min(f.len() - 32);
    f[32..32 + n].copy_from_slice(&eapol[..n]);
    dev.send_tx_frame(0, 0x0000_000a, &f[..32 + n]);
}

/// Extracts the 16-byte GTK and Key ID from unwrapped IEEE 802.11i Key Data Elements (KDEs).
fn extract_gtk_kde(kd: &[u8]) -> Option<([u8; 16], u8)> {
    let mut off = 0usize;
    while off + 2 <= kd.len() {
        let tag = kd[off];
        if tag == 0xdd {
            let len = kd[off + 1] as usize;
            if off + 2 + len > kd.len() {
                break;
            }
            // GTK KDE: OUI 00:0f:ac, type 0x01, key_id/tx(1B), reserved(1B), GTK(16B) -> len >= 22
            if len >= 22 && kd[off + 2..off + 6] == [0x00, 0x0f, 0xac, 0x01] {
                let key_id = kd[off + 6] & 0x03;
                let mut gtk = [0u8; 16];
                gtk.copy_from_slice(&kd[off + 8..off + 24]);
                return Some((gtk, key_id));
            }
            off += 2 + len;
        } else {
            break;
        }
    }
    None
}

/// Executes the IEEE 802.11i 4-way EAPOL-Key handshake and returns `(tk, Option<(gtk, gtk_id)>)`.
fn eapol_4way_handshake(
    dev: &mut Dev,
    bssid: &[u8; 6],
    mac: &[u8; 6],
    ssid: &str,
    passphrase: &str,
    seq: &mut u16,
) -> KResult<([u8; 16], Option<([u8; 16], u8)>)> {
    use maxos_crypto::kdf::{wpa2_pmk, wpa2_prf512};
    use maxos_crypto::mac::hmac::HmacSha1;

    let pmk = wpa2_pmk(passphrase.as_bytes(), ssid.as_bytes());
    let mut snonce = [0u8; 32];
    crate::random::fill(&mut snonce)?;

    // Wait for M1 (EAPOL-Key with Pairwise=1, Ack=1, MIC=0).
    let mut anonce = [0u8; 32];
    let mut replay1 = [0u8; 8];
    let mut got_m1 = false;
    for _ in 0..2000 {
        dev.rx_drain(|pkt| {
            if got_m1 || pkt.code != 0xc1 || pkt.len < 4 + 32 + 99 {
                return;
            }
            let bc = u16::from_le_bytes([pkt.data[0], pkt.data[1]]) as usize;
            let frame = &pkt.data[4..(4 + bc).min(pkt.len)];
            if frame.len() < 32 + 99 {
                return;
            }
            let fc = u16::from_le_bytes([frame[0], frame[1]]);
            if (fc >> 2) & 0x3 != 2 {
                return;
            }
            let hdr_len = if ((fc >> 4) & 0xf) & 0x8 != 0 { 26 } else { 24 };
            if frame.len() < hdr_len + 8 + 99 {
                return;
            }
            let llc = &frame[hdr_len..hdr_len + 8];
            if llc[..8] != [0xaa, 0xaa, 0x03, 0x00, 0x00, 0x00, 0x88, 0x8e] {
                return;
            }
            let eapol = &frame[hdr_len + 8..];
            if eapol.len() < 99 || eapol[1] != 3 || eapol[4] != 2 {
                return;
            }
            let key_info = u16::from_be_bytes([eapol[5], eapol[6]]);
            // Pairwise (1<<3), Ack (1<<7), no MIC (1<<8 == 0)
            if (key_info & 0x0188) == 0x0088 {
                replay1.copy_from_slice(&eapol[9..17]);
                anonce.copy_from_slice(&eapol[17..49]);
                got_m1 = true;
            }
        });
        if got_m1 {
            break;
        }
        sleep_ms(1);
    }
    if !got_m1 {
        return Err(Error::TIMED_OUT);
    }

    let ptk = wpa2_prf512(&pmk, bssid, mac, &anonce, &snonce);
    let mut kck = [0u8; 16];
    let mut kek = [0u8; 16];
    let mut tk = [0u8; 16];
    kck.copy_from_slice(&ptk[0..16]);
    kek.copy_from_slice(&ptk[16..32]);
    tk.copy_from_slice(&ptk[32..48]);

    // Build and send M2 (99 + 22 = 121 bytes EAPOL).
    let mut m2 = [0u8; 121];
    m2[0] = 2; // EAPOL v2
    m2[1] = 3; // EAPOL-Key
    m2[2..4].copy_from_slice(&(117u16).to_be_bytes());
    m2[4] = 2; // RSN Key Descriptor
    m2[5..7].copy_from_slice(&0x010au16.to_be_bytes()); // Ver 2 (AES), Pairwise, MIC
    m2[7..9].copy_from_slice(&16u16.to_be_bytes());
    m2[9..17].copy_from_slice(&replay1);
    m2[17..49].copy_from_slice(&snonce);
    m2[97..99].copy_from_slice(&(RSN_IE_WPA2_CCMP.len() as u16).to_be_bytes());
    m2[99..121].copy_from_slice(&RSN_IE_WPA2_CCMP);
    let mic2 = HmacSha1::mac(&kck, &m2).into_bytes();
    m2[81..97].copy_from_slice(&mic2[..16]);
    send_eapol_frame(dev, bssid, mac, seq, &m2);

    // Wait for M3 (Pairwise=1, Install=1, Ack=1, MIC=1 -> 0x01c8).
    let mut replay3 = [0u8; 8];
    let mut gtk_out: Option<([u8; 16], u8)> = None;
    let mut got_m3 = false;
    for _ in 0..2000 {
        dev.rx_drain(|pkt| {
            if got_m3 || pkt.code != 0xc1 || pkt.len < 4 + 32 + 99 {
                return;
            }
            let bc = u16::from_le_bytes([pkt.data[0], pkt.data[1]]) as usize;
            let frame = &pkt.data[4..(4 + bc).min(pkt.len)];
            if frame.len() < 32 + 99 {
                return;
            }
            let fc = u16::from_le_bytes([frame[0], frame[1]]);
            if (fc >> 2) & 0x3 != 2 {
                return;
            }
            let hdr_len = if ((fc >> 4) & 0xf) & 0x8 != 0 { 26 } else { 24 };
            if frame.len() < hdr_len + 8 + 99 {
                return;
            }
            let llc = &frame[hdr_len..hdr_len + 8];
            if llc[..8] != [0xaa, 0xaa, 0x03, 0x00, 0x00, 0x00, 0x88, 0x8e] {
                return;
            }
            let eapol = &frame[hdr_len + 8..];
            if eapol.len() < 99 || eapol[1] != 3 || eapol[4] != 2 {
                return;
            }
            let key_info = u16::from_be_bytes([eapol[5], eapol[6]]);
            if (key_info & 0x01c8) == 0x01c8 && eapol.len() <= 512 {
                let mut check = [0u8; 512];
                check[..eapol.len()].copy_from_slice(eapol);
                check[81..97].fill(0);
                let calc = HmacSha1::mac(&kck, &check[..eapol.len()]).into_bytes();
                if maxos_crypto::ct::eq_bytes(&calc[..16], &eapol[81..97]).into_bool() {
                    replay3.copy_from_slice(&eapol[9..17]);
                    let kd_len = u16::from_be_bytes([eapol[97], eapol[98]]) as usize;
                    if (key_info & 0x1000) != 0 && kd_len >= 24 && 99 + kd_len <= eapol.len() {
                        let mut unwrapped = [0u8; 512];
                        if let Ok(plen) = maxos_crypto::cipher::aes_key_unwrap_128(
                            &kek,
                            &eapol[99..99 + kd_len],
                            &mut unwrapped,
                        ) {
                            gtk_out = extract_gtk_kde(&unwrapped[..plen]);
                        }
                    }
                    got_m3 = true;
                }
            }
        });
        if got_m3 {
            break;
        }
        sleep_ms(1);
    }
    if !got_m3 {
        return Err(Error::TIMED_OUT);
    }

    // Build and send M4 (99 bytes EAPOL).
    let mut m4 = [0u8; 99];
    m4[0] = 2;
    m4[1] = 3;
    m4[2..4].copy_from_slice(&95u16.to_be_bytes());
    m4[4] = 2;
    m4[5..7].copy_from_slice(&0x030au16.to_be_bytes()); // Ver 2, Pairwise, MIC, Secure
    m4[9..17].copy_from_slice(&replay3);
    let mic4 = HmacSha1::mac(&kck, &m4).into_bytes();
    m4[81..97].copy_from_slice(&mic4[..16]);
    send_eapol_frame(dev, bssid, mac, seq, &m4);

    Ok((tk, gtk_out))
}

/// Associates the Intel 7265D to an open Wi-Fi network matching `ssid` and registers `wlan0`.
pub fn connect_open(ssid: &str) -> KResult<()> {
    connect(ssid, None)
}

/// Associates the Intel 7265D to an open or WPA2-PSK Wi-Fi network matching `ssid` and registers `wlan0`.
pub fn connect(ssid: &str, passphrase: Option<&str>) -> KResult<()> {
    let target = {
        let w = WIFI.lock();
        if w.flags & wifi::FLAG_PRESENT == 0 {
            return Err(Error::UNSUPPORTED);
        }
        let n = w.ap_count as usize;
        let mut found = None;
        for ap in w.aps.iter().take(n) {
            let len = (ap.ssid_len as usize).min(32);
            if &ap.ssid[..len] == ssid.as_bytes() {
                found = Some(*ap);
                break;
            }
        }
        found.ok_or(Error::NOT_FOUND)?
    };

    let use_wpa2 = match (target.security, passphrase) {
        (wifi::SEC_OPEN, None) => false,
        (wifi::SEC_WPA2, Some(pw)) if (8..=63).contains(&pw.len()) => true,
        (wifi::SEC_WPA2, _) => return Err(Error::INVALID),
        (wifi::SEC_OPEN, Some(_)) => false,
        _ => return Err(Error::UNSUPPORTED),
    };

    let mut guard = IWM_DEV.lock();
    let dev = guard.0.as_mut().ok_or(Error::UNSUPPORTED)?;
    let mac = WIFI.lock().mac;

    // 1. PHY_CONTEXT_CMD (0x08): ADD context 0 on target.channel (2.4 GHz, 20 MHz).
    let mut phy = [0u8; 40];
    phy[0..4].copy_from_slice(&0u32.to_le_bytes()); // id_and_color
    phy[4..8].copy_from_slice(&1u32.to_le_bytes()); // action = ADD
    phy[12..16].copy_from_slice(&0u32.to_le_bytes()); // band = 2.4 GHz
    phy[16] = target.channel;
    let _ = dev.send_cmd(0x08, &phy, true).map_err(|_| Error::IO)?;

    // 2. MAC_CONTEXT_CMD (0x28): ADD STA MAC context 0.
    let mut mac_cmd = [0u8; 100];
    mac_cmd[0..4].copy_from_slice(&0u32.to_le_bytes()); // id_and_color
    mac_cmd[4..8].copy_from_slice(&1u32.to_le_bytes()); // action = ADD
    mac_cmd[8..12].copy_from_slice(&5u32.to_le_bytes()); // mac_type = STA
    mac_cmd[20..26].copy_from_slice(&mac);
    mac_cmd[28..34].copy_from_slice(&target.bssid);
    let _ = dev.send_cmd(0x28, &mac_cmd, true).map_err(|_| Error::IO)?;

    // 3. BINDING_CONTEXT_CMD (0x2b): bind MAC 0 + PHY 0.
    let mut bind = [0u8; 28];
    bind[0..4].copy_from_slice(&0u32.to_le_bytes()); // id_and_color
    bind[4..8].copy_from_slice(&1u32.to_le_bytes()); // action = ADD
    bind[8..12].copy_from_slice(&0u32.to_le_bytes()); // macs[0]
    bind[24..28].copy_from_slice(&0u32.to_le_bytes()); // phy
    let _ = dev.send_cmd(0x2b, &bind, true).map_err(|_| Error::IO)?;

    // 4. ADD_STA (0x18): AP station (sta_id = 0) and broadcast station (sta_id = 1).
    let mut sta = [0u8; 32];
    sta[4..8].copy_from_slice(&0u32.to_le_bytes()); // mac_id = 0
    sta[8..12].copy_from_slice(&(1u32 << DATA_QID).to_le_bytes());
    sta[16] = 0; // sta_id = 0
    sta[20..26].copy_from_slice(&target.bssid);
    let _ = dev.send_cmd(0x18, &sta, true).map_err(|_| Error::IO)?;

    // 5. TIME_EVENT_CMD (0x29): aggressive STA assoc window.
    let mut te = [0u8; 36];
    te[0..4].copy_from_slice(&0u32.to_le_bytes()); // id_and_color
    te[4..8].copy_from_slice(&1u32.to_le_bytes()); // action = ADD
    te[8..12].copy_from_slice(&1u32.to_le_bytes()); // id = TE_BSS_STA_AGGRESSIVE_ASSOC
    te[24..28].copy_from_slice(&1000u32.to_le_bytes()); // duration (TU)
    let _ = dev.send_cmd(0x29, &te, true).map_err(|_| Error::IO)?;

    // 6. Send 802.11 Open Authentication (FC 0x00b0) and wait for Auth Resp.
    let mut auth = [0u8; 30];
    auth[0..2].copy_from_slice(&0x00b0u16.to_le_bytes());
    auth[4..10].copy_from_slice(&target.bssid);
    auth[10..16].copy_from_slice(&mac);
    auth[16..22].copy_from_slice(&target.bssid);
    auth[24..26].copy_from_slice(&0u16.to_le_bytes()); // Open System
    auth[26..28].copy_from_slice(&1u16.to_le_bytes()); // Seq 1
    dev.send_tx_frame(0, 0x0000_000a, &auth);

    let mut auth_ok = false;
    for _ in 0..500 {
        dev.rx_drain(|pkt| {
            if pkt.code == 0xc1 && pkt.len >= 4 + 30 {
                let f = &pkt.data[4..pkt.len];
                let fc = u16::from_le_bytes([f[0], f[1]]);
                if fc & 0x00fc == 0x00b0 && f.len() >= 30 {
                    let status = u16::from_le_bytes([f[28], f[29]]);
                    if status == 0 {
                        auth_ok = true;
                    }
                }
            }
        });
        if auth_ok {
            break;
        }
        sleep_ms(1);
    }
    if !auth_ok {
        return Err(Error::TIMED_OUT);
    }

    // 7. Send 802.11 Association Request (FC 0x0000) and wait for Assoc Resp.
    let slen = (target.ssid_len as usize).min(32);
    let mut assoc = [0u8; 96];
    let mut pos = 24usize;
    assoc[0..2].copy_from_slice(&0x0000u16.to_le_bytes());
    assoc[4..10].copy_from_slice(&target.bssid);
    assoc[10..16].copy_from_slice(&mac);
    assoc[16..22].copy_from_slice(&target.bssid);
    let cap: u16 = if use_wpa2 { 0x0411 } else { 0x0401 }; // ESS + Privacy when WPA2
    assoc[pos..pos + 2].copy_from_slice(&cap.to_le_bytes());
    assoc[pos + 2..pos + 4].copy_from_slice(&10u16.to_le_bytes()); // listen interval
    pos += 4;
    assoc[pos] = 0; // IE: SSID
    assoc[pos + 1] = slen as u8;
    assoc[pos + 2..pos + 2 + slen].copy_from_slice(&target.ssid[..slen]);
    pos += 2 + slen;
    let rates: [u8; 8] = [0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24];
    assoc[pos] = 1; // IE: Supported Rates
    assoc[pos + 1] = rates.len() as u8;
    assoc[pos + 2..pos + 2 + rates.len()].copy_from_slice(&rates);
    pos += 2 + rates.len();
    if use_wpa2 {
        assoc[pos..pos + RSN_IE_WPA2_CCMP.len()].copy_from_slice(&RSN_IE_WPA2_CCMP);
        pos += RSN_IE_WPA2_CCMP.len();
    }
    dev.send_tx_frame(0, 0x0000_000a, &assoc[..pos]);

    let mut aid = 0u16;
    let mut assoc_ok = false;
    for _ in 0..500 {
        dev.rx_drain(|pkt| {
            if pkt.code == 0xc1 && pkt.len >= 4 + 30 {
                let f = &pkt.data[4..pkt.len];
                let fc = u16::from_le_bytes([f[0], f[1]]);
                if fc & 0x00fc == 0x0010 && f.len() >= 30 {
                    let status = u16::from_le_bytes([f[26], f[27]]);
                    if status == 0 {
                        aid = u16::from_le_bytes([f[28], f[29]]) & 0x3fff;
                        assoc_ok = true;
                    }
                }
            }
        });
        if assoc_ok {
            break;
        }
        sleep_ms(1);
    }
    if !assoc_ok {
        return Err(Error::TIMED_OUT);
    }

    // 8. MODIFY MAC_CONTEXT_CMD with is_assoc = 1 and assoc_id.
    mac_cmd[4..8].copy_from_slice(&2u32.to_le_bytes()); // MODIFY
    mac_cmd[40..44].copy_from_slice(&1u32.to_le_bytes()); // is_assoc = 1
    mac_cmd[48..52].copy_from_slice(&(aid as u32).to_le_bytes());
    let _ = dev.send_cmd(0x28, &mac_cmd, true);

    // 9. W5: 4-way EAPOL-Key handshake when WPA2-PSK.
    let mut seq = 1u16;
    let (tk, gtk_opt) = if use_wpa2 {
        eapol_4way_handshake(dev, &target.bssid, &mac, ssid, passphrase.unwrap(), &mut seq)?
    } else {
        ([0u8; 16], None)
    };

    {
        let mut c = W4_CONN.lock();
        c.associated = true;
        c.bssid = target.bssid;
        c.mac = mac;
        c.seq = seq;
        c.ccmp = use_wpa2;
        c.tk = tk;
        c.tx_pn = 1;
        c.rx_pn = 0;
        if let Some((gtk, gid)) = gtk_opt {
            c.gtk_set = true;
            c.gtk_id = gid;
            c.gtk = gtk;
            c.gtk_rx_pn = 0;
        } else {
            c.gtk_set = false;
            c.gtk = [0u8; 16];
            c.gtk_rx_pn = 0;
        }
    }
    {
        let mut w = WIFI.lock();
        w.flags |= wifi::FLAG_CONNECTED;
        w.active_ssid = target.ssid;
        w.active_ssid_len = target.ssid_len;
        w.active_signal = target.signal;
    }
    let mut reg = IWM_NET_REGISTERED.lock();
    if !*reg {
        *reg = true;
        net::register(&IWM_NET);
    }
    net::wake();
    info!("iwm: W4 associated to \"{}\" (aid={})", ssid, aid);
    Ok(())
}

impl NetDevice for IwmNet {
    fn name(&self) -> &str {
        "wlan0"
    }
    fn mac(&self) -> [u8; 6] {
        W4_CONN.lock().mac
    }
    fn link_up(&self) -> bool {
        W4_CONN.lock().associated
    }
    fn mtu(&self) -> usize {
        1500
    }
    fn receive(&self, budget: usize, f: &mut dyn FnMut(&[u8])) -> usize {
        let mut guard = IWM_DEV.lock();
        let Some(dev) = guard.0.as_mut() else { return 0 };
        let mut count = 0usize;
        dev.rx_drain(|pkt| {
            if count >= budget || pkt.code != 0xc1 || pkt.len < 4 + 32 {
                return;
            }
            let byte_count = u16::from_le_bytes([pkt.data[0], pkt.data[1]]) as usize;
            let frame_end = (4 + byte_count).min(pkt.len);
            let frame = &pkt.data[4..frame_end];
            if frame.len() < 32 {
                return;
            }
            let fc = u16::from_le_bytes([frame[0], frame[1]]);
            let ftype = (fc >> 2) & 0x3;
            let subtype = (fc >> 4) & 0xf;
            if ftype != 2 {
                return;
            }
            let hdr_len = if subtype & 0x8 != 0 { 26 } else { 24 };
            let protected = (fc & 0x4000) != 0;
            let mut dec_buf = [0u8; 1600];
            let plain: &[u8] = if protected {
                let ccmp_hdr = &frame[hdr_len..hdr_len + 8];
                let key_id = (ccmp_hdr[3] >> 6) & 0x03;
                let is_mcast = (frame[4] & 1) != 0;
                let c = W4_CONN.lock();
                if !c.ccmp || frame.len() < hdr_len + 8 + 8 + 8 {
                    return;
                }
                let use_gtk = (is_mcast || key_id != 0) && c.gtk_set;
                let key = if use_gtk { c.gtk } else { c.tk };
                let prev_pn = if use_gtk { c.gtk_rx_pn } else { c.rx_pn };
                drop(c);
                let pn = ((ccmp_hdr[7] as u64) << 40)
                    | ((ccmp_hdr[6] as u64) << 32)
                    | ((ccmp_hdr[5] as u64) << 24)
                    | ((ccmp_hdr[4] as u64) << 16)
                    | ((ccmp_hdr[1] as u64) << 8)
                    | (ccmp_hdr[0] as u64);
                if pn <= prev_pn {
                    W4_CONN.lock().rx_drop += 1;
                    return;
                }
                let enc_start = hdr_len + 8;
                let enc_end = frame.len() - 8;
                let plen = enc_end - enc_start;
                if plen > dec_buf.len() || plen < 8 {
                    W4_CONN.lock().rx_drop += 1;
                    return;
                }
                dec_buf[..plen].copy_from_slice(&frame[enc_start..enc_end]);
                let mut tag = [0u8; 8];
                tag.copy_from_slice(&frame[enc_end..]);
                let mut addr2 = [0u8; 6];
                addr2.copy_from_slice(&frame[10..16]);
                let prio = if subtype & 0x8 != 0 { frame[24] & 0x0f } else { 0 };
                let (aad, nonce) = ccmp_aad_and_nonce(&frame[..24], &addr2, pn, prio);
                if maxos_crypto::aead::Aes128Ccm::new(&key)
                    .open_in_place(&nonce, &aad, &mut dec_buf[..plen], &tag)
                    .is_err()
                {
                    W4_CONN.lock().rx_drop += 1;
                    return;
                }
                let mut c = W4_CONN.lock();
                if use_gtk {
                    c.gtk_rx_pn = pn;
                } else {
                    c.rx_pn = pn;
                }
                &dec_buf[..plen]
            } else {
                if frame.len() < hdr_len + 8 {
                    return;
                }
                &frame[hdr_len..]
            };
            let llc = &plain[..8];
            if llc[..6] != [0xaa, 0xaa, 0x03, 0x00, 0x00, 0x00] {
                return;
            }
            let payload = &plain[8..];
            let mut eth = [0u8; 1536];
            if 14 + payload.len() > eth.len() {
                W4_CONN.lock().rx_drop += 1;
                return;
            }
            eth[0..6].copy_from_slice(&frame[4..10]); // DA
            eth[6..12].copy_from_slice(&frame[16..22]); // SA (Addr3 when FromDS=1)
            eth[12..14].copy_from_slice(&llc[6..8]); // EtherType
            eth[14..14 + payload.len()].copy_from_slice(payload);
            f(&eth[..14 + payload.len()]);
            count += 1;
        });
        count
    }
    fn tx_slot(&self) -> Option<(*mut u8, usize)> {
        let mut c = W4_CONN.lock();
        if !c.associated {
            return None;
        }
        c.tx_pending = true;
        Some((c.tx_buf.as_mut_ptr(), 1514))
    }
    fn tx_commit(&self, len: usize) {
        let mut c = W4_CONN.lock();
        if !c.tx_pending || len < 14 || len > 1514 {
            c.tx_pending = false;
            return;
        }
        c.tx_pending = false;
        let seq = c.seq;
        c.seq = c.seq.wrapping_add(1) & 0x0fff;
        let use_ccmp = c.ccmp;
        let tk = c.tk;
        let pn = c.tx_pn;
        if use_ccmp {
            c.tx_pn += 1;
        }
        let mut f80211 = [0u8; 1620];
        let fc: u16 = if use_ccmp { 0x4108 } else { 0x0108 }; // ToDS=1 (+ Protected if CCMP)
        f80211[0..2].copy_from_slice(&fc.to_le_bytes());
        f80211[4..10].copy_from_slice(&c.bssid);
        f80211[10..16].copy_from_slice(&c.mac);
        f80211[16..22].copy_from_slice(&c.tx_buf[0..6]);
        f80211[22..24].copy_from_slice(&(seq << 4).to_le_bytes());
        let plen = len - 14;
        let total = if use_ccmp {
            let pn_b = pn.to_le_bytes();
            f80211[24..32].copy_from_slice(&[pn_b[0], pn_b[1], 0x00, 0x20, pn_b[2], pn_b[3], pn_b[4], pn_b[5]]);
            f80211[32..38].copy_from_slice(&[0xaa, 0xaa, 0x03, 0x00, 0x00, 0x00]);
            f80211[38..40].copy_from_slice(&c.tx_buf[12..14]);
            f80211[40..40 + plen].copy_from_slice(&c.tx_buf[14..len]);
            let (aad, nonce) = ccmp_aad_and_nonce(&f80211[..24], &c.mac, pn, 0);
            let tag = maxos_crypto::aead::Aes128Ccm::new(&tk)
                .seal_in_place(&nonce, &aad, &mut f80211[32..40 + plen]);
            f80211[40 + plen..48 + plen].copy_from_slice(&tag);
            48 + plen
        } else {
            f80211[24..30].copy_from_slice(&[0xaa, 0xaa, 0x03, 0x00, 0x00, 0x00]);
            f80211[30..32].copy_from_slice(&c.tx_buf[12..14]);
            f80211[32..32 + plen].copy_from_slice(&c.tx_buf[14..len]);
            32 + plen
        };
        drop(c);

        if let Some(dev) = IWM_DEV.lock().0.as_mut() {
            dev.send_tx_frame(0, 0x0000_000a, &f80211[..total]);
        }
    }
    fn tx_flush(&self) {}
    fn rx_dropped(&self) -> u64 {
        W4_CONN.lock().rx_drop
    }
}

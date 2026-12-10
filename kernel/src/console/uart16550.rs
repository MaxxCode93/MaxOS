//! 16550A-compatible UART on x86 I/O ports (COM1 = 0x3F8): interrupt-driven input; output
//! written a FIFO burst at a time by whoever holds the console's transmitter (see `console`),
//! the transmit interrupt telling when the FIFO has room again or kicking the console's drain
//! thread.
//!
//! The interface mirrors what `console` needs from a UART. The "interrupt mask" the console
//! keeps is the IER register (`INT_RX`, `INT_TX` are IER bits). A 16550 has no raw-status
//! register: "latched" means the transmitter is empty (enabling the THRE interrupt while it is
//! raises it at once, which is the property the console relies on).

use crate::arch::cpu::{inb, outb};

const RBR_THR: u16 = 0;
const IER: u16 = 1;
const IIR_FCR: u16 = 2;
const LCR: u16 = 3;
const MCR: u16 = 4;
const LSR: u16 = 5;

/// Receive-data-available interrupt (also fires on the FIFO's character timeout).
pub const INT_RX: u32 = 1 << 0;
/// Transmit-holding-register-empty interrupt.
pub const INT_TX: u32 = 1 << 1;
const LSR_DR: u8 = 1 << 0;
const LSR_THRE: u8 = 1 << 5;
const LCR_8N1: u8 = 0x03;
const LCR_DLAB: u8 = 0x80;
/// Enable and clear both FIFOs, 14-byte receive trigger.
const FCR_INIT: u8 = 0xC7;
/// DTR | RTS | OUT2 (OUT2 gates the interrupt line to the interrupt controller).
const MCR_INIT: u8 = 0x0B;
/// 16550A FIFOs are 16 entries deep.
pub const FIFO_DEPTH: usize = 16;
/// COM1's legacy ISA interrupt (IOAPIC GSI 4, edge, active high).
pub const COM1_IRQ: u32 = 4;

#[derive(Clone, Copy)]
pub struct Uart16550 {
    base: u16,
}

impl Uart16550 {
    /// An unclaimed I/O port reads 0xFF: there is no UART there.
    pub fn present(&self) -> bool {
        inb(self.base + LSR) != 0xff
    }

    pub const fn new(base: u16) -> Self {
        Self { base }
    }

    pub fn base(&self) -> u16 {
        self.base
    }

    #[inline]
    fn rd(&self, reg: u16) -> u8 {
        inb(self.base + reg)
    }

    #[inline]
    fn wr(&self, reg: u16, v: u8) {
        outb(self.base + reg, v)
    }

    /// 115200 8N1, FIFOs on, interrupts off (the console unmasks what it needs).
    pub fn init(&self) {
        self.wr(IER, 0);
        self.wr(LCR, LCR_DLAB);
        self.wr(0, 1); // divisor 1 = 115200 baud (low byte)
        self.wr(1, 0); // (high byte)
        self.wr(LCR, LCR_8N1);
        self.wr(IIR_FCR, FCR_INIT);
        self.wr(MCR, MCR_INIT);
    }

    /// The interrupt enable register (the console keeps a copy, so changing it costs one write).
    pub fn imsc(&self) -> u32 {
        self.rd(IER) as u32
    }

    pub fn set_imsc(&self, imsc: u32) {
        self.wr(IER, imsc as u8);
    }

    /// Enables the receiver interrupt; returns the new interrupt mask.
    pub fn enable_rx(&self, imsc: u32) -> u32 {
        self.wr(MCR, MCR_INIT);
        self.set_imsc(imsc | INT_RX);
        // Drop anything received before the interrupt was enabled.
        while self.read_byte().is_some() {}
        imsc | INT_RX
    }

    /// Next received byte, if any (the RX interrupt clears once the FIFO is drained).
    pub fn read_byte(&self) -> Option<u8> {
        if !self.present() || self.rd(LSR) & LSR_DR == 0 {
            return None;
        }
        Some(self.rd(RBR_THR))
    }

    /// Nothing to acknowledge: the receive interrupt drops when the FIFO is empty.
    pub fn ack_rx(&self) {}

    /// The transmit FIFO is empty (a burst of `FIFO_DEPTH` bytes fits).
    pub fn tx_empty(&self) -> bool {
        self.rd(LSR) & LSR_THRE != 0
    }

    /// Is a masked-in transmit interrupt pending?
    pub fn tx_irq_pending(&self) -> bool {
        self.imsc() & INT_TX != 0 && self.tx_empty()
    }

    /// Would unmasking the transmit interrupt raise it? (True while the transmitter is empty.)
    pub fn tx_irq_latched(&self) -> bool {
        self.tx_empty()
    }

    /// Clears a transmit interrupt (reading IIR acknowledges the THRE source).
    pub fn clear_tx_irq(&self) {
        let _ = self.rd(IIR_FCR);
    }

    /// Writes `b` (at most `FIFO_DEPTH` bytes, already translated) into an empty FIFO.
    pub fn write_fifo(&self, b: &[u8]) {
        debug_assert!(b.len() <= FIFO_DEPTH);
        #[cfg(feature = "selftest")]
        super::tests::writing(b);
        for &c in b {
            self.wr(RBR_THR, c);
        }
    }

    /// Writes `s` (LF -> CRLF), polling for an empty FIFO once per `FIFO_DEPTH` bytes: the
    /// panic path, which owns nothing.
    pub fn write_bytes(&self, s: &[u8]) {
        let mut room = 0;
        let mut put = |c: u8| {
            if room == 0 {
                while !self.tx_empty() {
                    core::hint::spin_loop();
                }
                room = FIFO_DEPTH;
            }
            self.wr(RBR_THR, c);
            room -= 1;
        };
        for &b in s {
            if b == b'\n' {
                put(b'\r');
            }
            put(b);
        }
    }
}

impl core::fmt::Write for Uart16550 {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.write_bytes(s.as_bytes());
        Ok(())
    }
}

# MaxOS

Sistema operativo personal en **Rust desde cero**, sin crates de terceros. Es el port a
**x86_64** de [vibeOS](https://github.com/DimitriFourny/vibeOS) (arm64/QEMU), con el
objetivo de arrancar y funcionar en un PC físico. Ya arranca hasta el escritorio en
QEMU, en VirtualBox y en un portátil real desde USB.

![Escritorio de MaxOS](docs/screenshots/desktop.png)

## Qué funciona

- Cargador UEFI propio con splash, kernel x86_64, SMP con TLB shootdown (opt-in:
  `smptest`, `maxcpus=N`) e interrupciones PCI por MSI-X/MSI/INTx.
- Drivers: virtio, AHCI, PS/2, e1000/e1000e, USB xHCI/EHCI/UHCI (HID y almacenamiento,
  con hot-plug).
- Escritorio con compositor propio y más de 40 programas: Archivos, Editor, Terminal,
  Ajustes, Monitor, shell y utilidades clásicas, lector web y agente de IA.
- Interfaz en **español e inglés**, con cambio de idioma en caliente y teclado
  latinoamericano.
- «Este equipo» en Archivos: automontaje, montaje/expulsión segura, menú contextual,
  renombrado y formateo de unidades con protecciones.

| Sistema de archivos | Acceso |
|---|---|
| MaxFS (propio), FAT12/16/32, exFAT, NTFS | lectura y escritura |
| ext2/ext3/ext4 | solo lectura |
| Linux Swap, Btrfs, XFS | detección |

## Compilar y probar

Requiere Linux o WSL2, `qemu-system-x86`, `ovmf` y el Rust fijado en
`rust-toolchain.toml`.

```sh
cargo xtask x86 --userland --gui --ps2 --run                 # escritorio con userland en QEMU
cargo xtask x86 --selftest --append "test" --run           # self-tests del kernel
cargo xtask x86 --selftest --append "test" --cpu host --qemu "-enable-kvm -smp 4" --run
cargo test -p maxos-fs -p maxos-fat -p maxos-exfat -p maxos-ntfs -p maxos-ext -p maxos-i18n
cargo xtask run                                            # arm64, objetivo original
```

Para VirtualBox: EFI64, chipset ICH9, discos SATA y ratón USB tablet.
`tools/mk_test_disks.sh` crea discos de prueba para no tocar discos reales.

## Estructura

```
kernel/    el kernel            boot/efi/  cargador UEFI
libs/      26 bibliotecas propias (fs, fat, exfat, ntfs, ext, gfx, ui, wm, net,
           http, tls, ssh, crypto, i18n, agent, rt…)
user/      compositor y aplicaciones
xtask/     compilar, crear imágenes y ejecutar/probar en QEMU
tools/     utilidades del host    assets/  fuentes y /etc de la imagen
```

El estado detallado y la bitácora de decisiones están en
[`MaxOS_PROYECTO.md`](MaxOS_PROYECTO.md).

## Licencia

MIT (ver [`LICENSE`](LICENSE)), conservando los avisos de vibeOS. Fuentes Lato y
Source Code Pro: SIL OFL 1.1.

Sistema experimental de uso personal: pruébalo en una máquina virtual o desde una USB,
nunca sobre un disco con datos que te importen.

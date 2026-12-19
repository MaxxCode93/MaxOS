# MaxOS

Sistema operativo personal, no comercial, escrito en **Rust desde cero** (sin crates de
terceros). MaxOS es el port a **x86_64** de
[vibeOS](https://github.com/DimitriFourny/vibeOS), que nació para arm64 en QEMU con
escritorio gráfico. El objetivo final de este port es claro: **arrancar y funcionar en un
PC x86_64 físico**. QEMU (q35) es el banco de pruebas y VirtualBox (ICH9) el paso
intermedio.

> **Estado al 18 de diciembre de 2026** (decisión 192 de la bitácora): MaxOS arranca en
> QEMU, en VirtualBox y en un portátil real (Intel i3-1115G4) desde USB hasta el
> escritorio. La línea de trabajo actual es el almacenamiento: vista «Este equipo» en
> Archivos, montaje/expulsión dinámica, formateo y renombrado de unidades, y drivers de
> lectura/escritura para MaxFS, FAT12/16/32, exFAT y NTFS, más ext2/ext3/ext4 en solo
> lectura.

![Escritorio de MaxOS](docs/screenshots/desktop.png)

## Qué hay hoy

### Arranque y kernel

- Cargador UEFI propio (`boot/efi`, `BOOTX64.EFI`): lee ACPI (MADT, MCFG, FADT/DSDT),
  construye un device tree sintético para el kernel y pinta el splash con el logo desde
  el primer momento. En pantalla solo se ve la pantalla de carga; el log queda en RAM/USB
  y solo se muestra con `screenlog` o ante un pánico.
- Kernel x86_64 con syscalls propias, consola serie 16550 (o log en pantalla sin UART),
  reloj TSC + LAPIC TSC-deadline, y **SMP** con TLB shootdown (por lotes): batería de
  self-tests 149/149 en KVM `-smp 4`; en el portátil real probado con 2 CPU. SMP sigue
  siendo opt-in (`smptest`, `maxcpus=N`) hasta cerrar su validación en hardware.
- Interrupciones PCI sin depender de q35: MSI-X → MSI simple → INTx (con tabla `_PRT`
  leída por el cargador) → sondeo como último recurso.
- Drivers: virtio (gpu/blk/net/input), AHCI, PS/2, e1000/e1000e (pasos 1-2 del driver
  para la Intel I219 del portátil hechos y probados en QEMU; falta la prueba en el
  portátil con cable), RTC, RDRAND y USB completo: xHCI, EHCI y UHCI, HID
  (teclado/ratón/tableta, hubs, dispositivos compuestos, hot-plug) y almacenamiento
  masivo Bulk-Only como dispositivo de bloques.
- Verificado en tres entornos: **QEMU q35**, **VirtualBox ICH9** (arranque completo en
  ~390 ms) y **portátil físico** desde una USB Kingston hasta el escritorio, con ratón
  USB por xHCI/MSI sobreviviendo a desenchufar y volver a enchufar.

### Escritorio y aplicaciones

- Compositor y shell propios (barra, lanzador, menú, conmutador), tema «Lagoon»,
  resolución configurable (`res=WxH`) y splash animado con el logo (nodo pulsante, sin
  barra de carga).
- Más de 40 programas en `user/`: Archivos, Editor, Terminal, Ajustes, Monitor, Calculadora,
  Widgets, Acerca de, shell `sh` y las utilidades clásicas (`grep`, `sed`, `tar`, `gzip`,
  `curl`, `wget`, `ping`, `sshd`, …), además de un lector web y un agente de IA con
  herramientas (con su propio stack HTTP/TLS/SSH en `libs/`).
- **Idiomas inglés y español** (`libs/i18n`): selector en Ajustes, cambio en caliente,
  shell y aplicaciones gráficas traducidas (725 entradas en el catálogo ES), teclado
  latinoamericano (ñ, acento muerto, ¿ ¡, AltGr+Q = @) y reloj de 12 h por defecto.

![Archivos y Editor](docs/screenshots/files-editor.png)

### Almacenamiento: «Este equipo»

La fase B3 convirtió Archivos en un gestor de unidades estilo Windows:

- Vista **«Este equipo»** con tarjetas por volumen (nombre, modelo, bus, capacidad,
  barra de uso, política de acceso) y árbol de carpetas en la barra lateral.
- **Automontaje** al arrancar y en hot-plug USB, montaje/expulsión dinámica
  («Seguro para quitar»), menú contextual (Abrir, Montar/Expulsar, Formatear…,
  Renombrar…/F2, Propiedades) y renombrado de unidades.
- Formateo desde la interfaz en **MaxFS, FAT32, exFAT o NTFS**, con confirmación
  destructiva y protecciones: el disco del sistema y los volúmenes protegidos nunca se
  formatean, y un NTFS marcado *dirty* se monta en solo lectura por seguridad.
- Archivos además navega `.zip` y `.tar` como carpetas, tiene Quick Look con `Espacio`
  y caché LRU instantánea de carpetas sobre el listado en streaming.

| Sistema de archivos | Lectura | Escritura | Formatear | Notas |
|---|---|---|---|---|
| MaxFS (propio, copy-on-write) | ✅ | ✅ | ✅ | Lee imágenes legacy `VIBEFS` |
| FAT12 / FAT16 / FAT32 | ✅ | ✅ | FAT32 | Nombres largos LFN + 8.3 |
| exFAT | ✅ | ✅ | ✅ | |
| NTFS | ✅ | ✅ | ✅ | *Dirty* ⇒ solo lectura |
| ext2 / ext3 / ext4 | ✅ | — | — | Bloques indirectos y *extents* |
| Linux Swap, Btrfs, XFS | detección | — | — | Se identifican en «Este equipo» |

## Estructura del repositorio

```
kernel/        maxos-kernel   el kernel (x86_64 y arm64)
boot/efi/      maxos-efi      cargador UEFI (BOOTX64.EFI / BOOTAA64.EFI)
libs/abi/      maxos-abi      ABI kernel <-> usuario: syscalls, errores, structs
libs/fs/       maxos-fs       MaxFS, sistema de archivos copy-on-write
libs/fat/      maxos-fat      FAT12/16/32      libs/exfat/  maxos-exfat  exFAT
libs/ntfs/     maxos-ntfs     NTFS              libs/ext/    maxos-ext    ext2/3/4 (lectura)
libs/gfx/      maxos-gfx      gráficos 2D y texto TrueType
libs/ui/       maxos-ui       toolkit de widgets (tema «Lagoon»)
libs/wm/       maxos-wm       motor del compositor y shell de escritorio
libs/proto/    maxos-proto    protocolo cliente <-> compositor
libs/term/     maxos-term     núcleo del emulador de terminal
libs/net/      maxos-net      pila IPv4: Ethernet, ARP, ICMP, UDP, TCP, DHCP
libs/http/     maxos-http     URLs, DNS, cliente HTTP/1.1
libs/html/     maxos-html     lector de páginas web (extracción de texto)
libs/json/     maxos-json     JSON estricto (RFC 8259)
libs/crypto/   maxos-crypto   SHA-2, ChaCha20-Poly1305, AES-GCM, X25519, Ed25519…
libs/tls/      maxos-tls      cliente TLS 1.3 con validación X.509
libs/ssh/      maxos-ssh      servidor SSH-2
libs/agent/    maxos-agent    núcleo del agente de IA
libs/i18n/     maxos-i18n     idiomas (en/es)
libs/rt/       maxos-rt       runtime de usuario    libs/app/  maxos-app  framework de apps
libs/fdt/      maxos-fdt      device tree           libs/text/ maxos-text texto
libs/flate/    maxos-flate    DEFLATE/gzip          libs/archive/ maxos-archive  zip/tar
user/          más de 40 programas: compositor, files, editor, terminal, settings, sh…
xtask/         herramienta del host: compilar, crear imágenes, ejecutar y probar en QEMU
tools/         utilidades (mk_test_disks.sh crea discos de prueba FAT/exFAT/NTFS…)
assets/        fuentes (Lato, Source Code Pro) y /etc de la imagen
docs/          capturas y material de marca
```

## Compilar y ejecutar

Requisitos: Rust estable fijado en `rust-toolchain.toml` (1.100.1, con los targets
`x86_64-unknown-none`, `x86_64-unknown-uefi` y los de arm64), Linux o WSL2 con Debian
(`xtask` usa `std::os::unix`), `qemu-system-x86` y `ovmf` para x86_64.

```sh
# x86_64: escritorio en QEMU
cargo xtask x86 --gui --ps2 --run
cargo xtask x86 --gui --ps2 --append "debug res=1280x800 ps2" --run

# x86_64: batería de self-tests del kernel (ojo: `cargo xtask test` a secas es para arm64)
cargo xtask x86 --selftest --append "test" --run
cargo xtask x86 --selftest --append "test" --cpu host --qemu "-enable-kvm -smp 4" --run

# Tests de host de las bibliotecas puras
cargo test -p maxos-fs -p maxos-fat -p maxos-exfat -p maxos-ntfs -p maxos-ext -p maxos-i18n -p maxos-abi
cargo test -p maxos-efi        # mitad pura del cargador UEFI

# arm64 (el objetivo original de vibeOS)
cargo xtask run                # escritorio en QEMU (virt)
cargo xtask test               # self-tests del kernel + suite de usuario
```

Para **VirtualBox**: EFI64, chipset **ICH9** (obligatorio), 1024 MiB, discos SATA,
`--usbxhci on --mouse usbtablet --keyboard ps2`, COM1 redirigido a un log, y ventana sin
modo escalado (`GUI/Scale false`) con `EfiGraphicsResolution` igual al `res=` de arranque.
`tools/mk_test_disks.sh` genera discos de prueba (en blanco, FAT16/32, exFAT, NTFS) para
probar «Este equipo» sin tocar discos reales.

Algunos self-tests de tiempo son sensibles al jitter del anfitrión (WSL/KVM); ante un
fallo de ese tipo, la comparación válida es contra la base (`git stash`), no contra el
número absoluto.

## Reglas del proyecto

1. **Cero crates de terceros**: solo `core` y `alloc` (`std` solo en herramientas del
   host y tests).
2. **Rust estable**, sin nightly ni `build-std`; toolchain fijada en el repo.
3. **Ligero y rápido**: sin busy-waiting (las CPU en reposo duermen con `hlt`/`wfi`),
   todo dirigido por interrupciones y eventos.
4. **`unsafe` confinado** y justificado con comentarios `// SAFETY:`.
5. **Listo para SMP**: estado compartido tras locks o por CPU, sin `static mut`.
6. Un cambio no está terminado hasta que los tests pasan.

## Documentación

- [`MaxOS_PROYECTO.md`](MaxOS_PROYECTO.md) — documento maestro y bitácora del port:
  estado, arquitectura, entorno y el registro de decisiones (hasta la Dec. 192). Es la
  referencia actualizada del proyecto; este README es solo la portada.
- [`CLAUDE.md`](CLAUDE.md) — contrato de arquitectura heredado de vibeOS (reglas,
  layout, kernel, gráficos, comandos).
- [`docs/screenshots/`](docs/screenshots/) y [`docs/branding/`](docs/branding/) —
  capturas, logo del splash y maqueta de «Este equipo».

## En curso y pendiente

- Cerrar la verificación de B3/V8-V9 (NTFS escritura, formateo multi-FS, ext) compilando
  el sistema completo y probando en QEMU, VirtualBox y PC real.
- Driver de red Intel I219: probar en el portátil con cable (la wifi Intel queda
  aparcada, necesita firmware).
- Decidir cuándo SMP pasa a ser el valor por defecto y validarlo en hardware real.
- Portar `cargo xtask e2e` a x86 (hoy solo compila para arm64).
- Terminal y ayuda de comandos en español (I3c); `_PRT` de ACPI por métodos AML;
  pánico visual con splash.

## Licencia y aviso

MIT (ver [`LICENSE`](LICENSE)); se conservan los avisos del proyecto original vibeOS.
Las fuentes Lato y Source Code Pro son SIL OFL 1.1.

MaxOS es un sistema experimental de uso personal: pruébalo en una máquina virtual o desde
una USB, nunca sobre un disco con datos que te importen. Las funciones de formateo son
destructivas por diseño.

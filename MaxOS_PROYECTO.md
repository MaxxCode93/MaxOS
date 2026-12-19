# MaxOS — Documento maestro

> **IA que retome esto:** lee este archivo al inicio de cada sesión. Resume el estado, respeta las reglas de trabajo y actualiza las secciones 5 y 6 cuando haya cambios.

---

## 1. Qué es y objetivo final
**MaxOS** es un sistema operativo personal en **Rust desde cero** (sin crates de terceros, `core` + `alloc`), port a **x86_64** de [vibeOS](https://github.com/DimitriFourny/vibeOS) (MIT; conservar avisos de copyright; fuentes Lato y Source Code Pro bajo SIL OFL 1.1).

- **Objetivo final:** arrancar y funcionar en un **PC x86_64 físico** (USB de arranque, hardware real). QEMU `q35` es el banco de pruebas rápido y VirtualBox (`ICH9`) el paso intermedio.

---

## 2. Reglas de trabajo y entrega
- **Entrega directa a `main` (regla vigente del usuario):** NO generar archivos `.patch` ni `.py` para descargar; la IA hace commit y **`git push` directo a `main` en `github.com:MaxxCode93/MaxOS`**, y el usuario ejecuta `git pull` en local.
- **Comandos al final:** la IA incluye **siempre** al final de cada respuesta los comandos exactos para actualizar y probar.
- **Reglas técnicas:**
  - Cero crates externos (`core` + `alloc`), Rust estable (`rust-toolchain.toml`, `1.100.1`), sin busy-wait (`hlt`), todo `unsafe` documentado con `// SAFETY:`, listo para SMP.
  - Cambios pequeños, verificables y un commit por hito.
  - **Seguridad de discos:** nunca escribir en `sda` (Dahua 1 TB con datos del usuario) ni en discos protegidos salvo doble confirmación explícita en **Archivos** (`FORMAT_ERASE_PROTECTED = 0x80`).
  - Actualizar este `MaxOS_PROYECTO.md` cuando se cierre un hito (mantenerlo compacto).

---

## 3. Entorno y comandos esenciales
- **Host:** Windows + WSL2 Debian como `root` en `~/vibeOS` (rama `main`, `qemu-system-x86`, `ovmf`, `python3`). Compilar siempre en WSL (`xtask` usa `std::os::unix`).
- **Arrancar escritorio completo en QEMU (con userland + KVM):**
  ```sh
  cargo xtask x86 --userland --gui --ps2 --cpu host --qemu "-enable-kvm -smp 4" --run
  ```
  *(Nota: sin `--userland` QEMU no adjunta `system.img` y el kernel dice `no system image` / `cannot start /Apps/init`).*
- **Arrancar con disco de datos persistente (`/Data`):** añadir `--data <ruta_a_data.img>` (crear discos de prueba con `tools/mk_test_disks.sh`).
- **Self-tests del kernel:**
  - Pruebas de archivos/rutas: `cargo xtask x86 --selftest --release --append "test=fs" --cpu host --qemu "-enable-kvm -smp 4" --run`
  - Batería completa: `cargo xtask x86 --selftest --release --append "test" --cpu host --qemu "-enable-kvm -smp 4" --run` *(nota: `net_works_without_large_free_blocks` puede disparar el watchdog `irqwatch` de 15 ms en `frame.rs:112`)*.
  - `cargo xtask test` a secas no vale para x86; usar siempre `cargo xtask x86 --selftest ...`.
- **Opciones de kernel / UI útiles:** `--append "debug res=1280x800 ps2"`; `lang=es|en`; `smptest` / `maxcpus=N` / `nosmp`; `pci=nomsi`; `screenlog` / `screenpause=N`.
- **VirtualBox:** EFI64, chipset **ICH9 obligatorio**, 1024 MiB, SATA (`maxos.vdi` p0, `data.vdi` p1), `--usbxhci on --mouse usbtablet --keyboard ps2`, COM1 → `maxos.log`, `GUI/Scale false`, `EfiGraphicsResolution` = `1280x800`.
- **Portátil / USB (`~/mkvdi.sh`):** genera `/mnt/c/vm/maxos.img` (128 MiB) con `tools/maxlog.py` (`usblog=LBA,2048,ID`). Usar `"debug ps2"` (el splash es por defecto). Para leer `maxos-usb.log` desde Windows (PowerShell Admin), leer los sectores de la USB Kingston desde `$lba0 + 1` hasta `MAXOSLOG-v1`.

---

## 4. Arquitectura esencial
- **Cargador (`boot/efi`):** UEFI propio en `x86_64` (`BOOTX64.EFI`). Lee ACPI (`MADT`, `MCFG`, `FADT`→`DSDT`/`_PRT`), construye un DT sintético, configura mapa directo (`0xffff_8000_0000_0000`) y kernel (`0xffff_ffff_8000_0000`) y salta a `kmain`. ESP: `\EFI\BOOT\BOOTX64.EFI`, `\maxos\kernel.bin`, `cmdline.txt`, opcional `system.img`.
- **Kernel (`kernel/`):** `arch/x86_64` (GS base → `PerCpu` alineado a 128 B, syscalls `rax`, consola 16550 + drain thread, reloj TSC + LAPIC TSC-deadline, SMP opt-in con `smptest` y TLB shootdown por lotes).
- **Interrupciones y PCI:** IPIs `0-14`, timer `16`, GSI IOAPIC `32-207`, MSI/MSI-X encima. En x86 no se reasignan BARs (`enumerate_trusted`); prioridad MSI-X → MSI simple → INTx → sondeo.
- **USB (`drivers/xhci.rs`):** enumeración/control/bulk por sondeo con `USB_BUSY` + `USB_IRQ_GUARD`; soporte ep0 FS, hubs USB2, hot-plug (`usb-hotplug`), almacenamiento Bulk-Only + volcado de log en RAM hacia la USB.
- **Jerarquía de archivos propia de MaxOS (`libs/abi/src/paths.rs`):**
  ```text
  /
  ├── MaxOS/        (Config/, Fonts/ — imagen base en solo lectura)
  ├── Apps/         (programas del sistema y aplicaciones — solo lectura)
  ├── Data/         (disco persistente maxos-fs: Users/Max/{Desktop,Documents,Downloads,Pictures,Music}, Config/, Temp/)
  └── Storage/      (discos externos, particiones extra y USBs: /Storage/<dev>)
  ```

---

## 5. Estado actual (hitos completados ✅)
- **A17 — VirtualBox (ICH9) ✅:** arranque completo (~390 ms), AHCI, `/Data`, xHCI HID, PS/2, e1000 por GSI 19 vía `_PRT`, compositor.
- **A18–A20 — Hardware real (portátil Intel i3-1115G4) + USB ✅:** arranque desde USB Kingston hasta el escritorio, PS/2, ratón USB con MSI simple, ep0 FS (`8→64`), hubs USB2 en QEMU y **hot-plug USB en hardware real**; `sda` interno protegido.
- **A21 — SMP y TLB shootdown ✅:** trampolín AP, `maxcpus=N`, TLB shootdown por lotes de 16 con self-tests y controles negativos en verde (`smptest`).
- **B1 — Splash de arranque ✅:** logo con nodo turquesa pulsante sin pausas ni barra, traspaso limpio al compositor, verificado en QEMU y portátil.
- **B2 — Idiomas (ES/EN) + teclado latinoamericano ✅:** `libs/i18n` con catálogo verificado por test (`sources.rs`), cambio en caliente en barra/menú/Ajustes, reloj 12 h por defecto, distribución `latam` (`ñ`, acentos, `¿ ¡`, `@`).
- **B3 — Almacenamiento «Este equipo» ✅:** escaneo GPT/MBR, `MaxFS`, `FAT12/16/32` (R/W), `exFAT` (R/W), `NTFS` (R/W), `ext2/3/4` (RO), hot-plug y expulsión segura, política de unidades protegidas con doble confirmación (`FORMAT_ERASE_PROTECTED`).
- **B4 — Identidad MaxOS y notificaciones ✅:** renombrado `vibe` → `Max`, centro de notificaciones y toasts (`7028165`).
- **Dec. 205 (2026-12-19) — Jerarquía propia de MaxOS (Fases 1–3) ✅:**
  - `33b725e..5ec6f0a`: todas las rutas centrales migradas a `maxos_abi::paths` (`kernel`, `libs`, `user`, `xtask`, `dialogs.rs`).
  - `0a97235..fb0afc8`: directorio virtual `/Storage` en el VFS para discos/USBs y creación automática de `Users/Max/{Desktop,Documents,Downloads,Pictures,Music}` en `init`.
  - `494128e`: activada la jerarquía `/MaxOS`, `/Apps`, `/Data`, `/Storage` (`test=fs` **12/12 PASS en 63 ms**).
- **Dec. 206 (2026-12-19) — Pulido de `Archivos` estilo Windows ✅:**
  - Barra lateral unificada con scroll único (`c72ea85`), sin chevrons en carpetas vacías y sin auto-expandir `Este equipo` al pulsar `LUGARES` (`a025cf2`).
  - Breadcrumbs clickeables solo en su texto (`Este equipo › Unidad › carpeta`) con edición al hacer clic fuera y restauración al perder el foco (`0f1b683`, `1b07b73`, `f8d658a`).
  - Eliminados sufijos `(sdb)`/`(sda1)`, `SISTEMA` oculto por defecto con interruptor en menú `...`, actualización en tiempo real de `Mostrar archivos ocultos` / `Mostrar archivos del sistema` en `Este equipo`, y guardado de preferencias por usuario en `/Data/Users/Max/.files.conf` (`92a360c`, `90b2645`, `bd396bc`, `6cd7781`, `c3f2213`).
- **Escritorio interactivo (Pasos D1–D3) ✅:**
  - **D1 (`fb126ba`, `787f48c`):** iconos en el Escritorio (`Este equipo` + `/Data/Users/Max/Desktop`), cuadrícula, selección con 1 clic y apertura con doble clic.
  - **D2 (`984fc03`, `7c0ecf9`, `b136438`):** menú contextual con clic derecho en el fondo (`Nueva carpeta`, `Terminal`, `Actualizar`, `Ajustes`) y sobre iconos (`Abrir`, `Eliminar`, `Actualizar`), más recarga automática por `(mtime, size)` de `Desktop/`.
  - **D3:** nuevo icono `Icon::Computer` para `Este equipo`, pastilla semitransparente para legibilidad del texto sobre cualquier fondo, arrastrar y soltar iconos en la cuadrícula con guardado en `.positions`, mover archivos/carpetas al soltarlos sobre una carpeta, renombrar inline (`Renombrar` en el menú contextual), soporte de accesos directos `.link` y fijar apps al escritorio con clic derecho en el lanzador.

- **Papelera (`Trash`) en `Archivos` y Escritorio (Pasos T1–T3) ✅:**
  - **T1 (`6128443..a1ec33c`):** `TRASH_DIR` (`/Data/Users/Max/.Trash`), módulo compartido `libs/app/src/trash.rs`, `Papelera` en `LUGARES` de `Archivos`, envío a papelera al eliminar en `/Data`, **Restaurar** / **Vaciar papelera** y soporte de `this-pc:` / `TRASH_DIR` como argumento inicial.
  - **T2–T3:** icono **Papelera** en el Escritorio (con punto indicador cuando tiene elementos), apertura en `Archivos`, menú contextual (**Abrir** / **Vaciar papelera**), envío a `.Trash/` al eliminar o arrastrar iconos sobre la Papelera, y recarga automática por `(mtime, size)` de `.Trash/`.

- **Integración `Archivos` ↔ Escritorio y atajos Windows ✅:**
  - En `Archivos`: opción **Enviar al escritorio** (crea acceso directo `.link`), `Shift+Delete` (borrado permanente directo) y `Alt+D` (barra de direcciones).
  - En Escritorio (`libs/wm` + `user/compositor`): navegación con flechas, `Enter`, `F2`, `F5`, `Delete`, `Shift+Delete`, `Ctrl+Shift+N`, `Ctrl+C`/`Ctrl+X`/`Ctrl+V` y **Pegar** en el menú contextual del fondo (compatible con el portapapeles de `Archivos`).

---

## 6. Siguiente paso (activo)
1. **Batería y porcentaje real genérico (cualquier PC/portátil x86_64) — corrección pendiente de probar en el portátil:**
   - Base en `boot/efi/src/main.rs` (`acpi,rsdp` en `/chosen`), `kernel/src/drivers/acpi_bat.rs` (tablas → namespace AML → evaluador acotado de `_STA`, `_BIF`/`_BIX`, `_BST`, `_PSR`) y `kernel/src/drivers/ec.rs`.
   - **Causa de que no se viera en el portátil:** el parser AML calculaba mal el final de cada bloque (`PkgLength` ya incluye sus propios bytes: era `p + pb + plen`, ahora `p + plen`), así que se perdían los dispositivos vecinos (`BAT0`, `AC`, `EC`) y se corrompía el opcode siguiente a cada `Package`/`Buffer`.
   - **Corrección:** `PkgLength` bien calculado; el intérprete admite `Name` locales de método, `Store(x, Index(PKG, n))`, `DerefOf`; ya no depende de `_STA`; `_BIX` si `_BIF` viene a cero; porcentaje con valores sin recortar; solo se acepta una lectura ACPI verosímil y, si no, se usa la lectura directa del EC (offsets de la DSDT del portátil). `init` y las primeras lecturas dejan líneas `acpi:` / `ec:`.
   - 3 tests de host (`bst_bif_with_local_names_and_index_stores`, `zeros_are_rejected`, `adjacent_devices_are_all_found`) pasaron con un `_BST`/`_BIF` ensamblados a mano.
   - **Pendiente:** compilar en WSL y probar en el portátil con `"debug ps2"` y `usblog`; si sigue sin verse, mirar las líneas `acpi:` (dispositivos hallados, `_STA`/`_BST`/`_BIF` crudos) y `ec: battery read through ...`.
2. **Validación en QEMU / hardware real** de la integración `Archivos` ↔ Escritorio y atajos Windows (`18ef9ba`).

---

## 7. Preguntas abiertas
- **Hardware real:** ¿traerán otros PCs `_PRT` con métodos AML (`If`/`LNKx`) o múltiples puentes PCI no cubiertos por el parser actual? ¿Funcionan teclado USB y hub USB físicos en el portátil?
- **VirtualBox / QEMU:** vigilar si vuelve a aparecer el bloqueo puntual del cursor PS/2 en QEMU GTK o `compositor: needs the display and input handles` al final de `maxos.log` en VirtualBox.
- **Portátil:** NIC `8086:15fc` y Wi-Fi `8086:095a` aún sin driver; `console_output_keeps_interrupt_latency_low` y `net_works_without_large_free_blocks` pueden saltar por timing de `irqwatch` en anfitriones lentos.

# MaxOS — Documento maestro (versión compacta)

> **IA que retome esto:** lee este archivo y `CLAUDE.md` del repo. **Regla:** al acabar cada trabajo con cambios, entrega este archivo actualizado (sec. 5 y 6). Detalle histórico completo: `MaxOS_HISTORIAL.md` (NO lo leas salvo que haga falta; busca con `grep`).
> Última actualización: 2026-12-10 (tarde). A17 ✅; UI VirtualBox ✅; A18 ✅ escritorio en PC físico; A19: 1, 2a, 2b ✅, **2c-A ✅ en el portátil (el kernel escribe en la Kingston)**, **2c-B (log continuo en la USB, `apply-a19-paso2c-b.py`) aplicado, compila y funciona en QEMU ✅ (comienzo del log verificado); pendiente: comprobar el final del log y el ratón en QEMU, y probar en el portátil.**

## 1. Qué es
MaxOS = port x86_64 **personal, no comercial** de vibeOS (https://github.com/DimitriFourny/vibeOS; SO en Rust, antes solo arm64/QEMU). Licencia MIT (conservar avisos); fuentes Lato/Source Code Pro: SIL OFL 1.1.
**🎯 OBJETIVO FINAL: arrancar y funcionar en un PC x86_64 físico.** QEMU q35 = banco de pruebas; VirtualBox (ICH9) = paso intermedio. Orden: interrupciones PCI sin depender de q35 (MSI-X + `_PRT`) → VirtualBox → PC real (USB de arranque, serie para depurar) → SMP con TLB shootdown. Toda decisión debe valer en hardware real, no solo q35.

## 2. Forma de trabajo
- Sin Claude Code: trabajo por chat. La IA da comandos/parches **pequeños y verificables**; el usuario ejecuta y pega la salida. Parches como `apply-*.py` idempotentes (revertir con `git checkout <fichero>`). Ahorrar tokens: no pegar logs enormes, filtrar con `grep`/`sed`.
- Reglas heredadas: cero crates de terceros (`core`+`alloc`), Rust estable (1.100.1, `rust-toolchain.toml`), sin busy-wait (`hlt`), `unsafe` con `// SAFETY:`, listo para SMP, un cambio acaba cuando los tests pasan. Un commit por hito.
- La IA tiene autorización para decidir lo técnico; se registra en sec. 4 (revisable). Todo local, sin push (renombrar `origin` a `upstream`).
- Si la IA tiene sandbox: montar Rust/QEMU y compilar antes de entregar; si no, marcar "sin compilar". No sacar conclusiones de un test sin compararlo con la base (`git stash`).

## 3. Entorno
Windows + WSL2 Debian como root, `~/vibeOS`. **Rama: `main`** (`origin/main` = 42c1618; el doc antiguo decía `x86_64-port`). `python3` disponible. Paquetes: `qemu-system-x86`, `ovmf`. Compilar solo en WSL (`xtask` usa `std::os::unix`).
- Imagen/QEMU: `cargo xtask x86 [--selftest --append "test"] [--gui --ps2] [--data IMG] [--cpu host --qemu "-enable-kvm"] --run`; `--append "debug res=1280x800 ps2"`; `pci=nomsi` fuerza INTx.
- **`cargo xtask test` a secas no vale para x86** (compila el kernel para otro destino: errores `x86_64 in arch` / `unknown register ecx`). Para x86 usar `xtask x86 --selftest --append "test" --run`. (Falta confirmar cómo se pasa el destino a `xtask test`: `xtask/src/main.rs:658` y `:934`.)
- Laboratorios en `~/maxos-lab/` (`hello-uefi`, `loader-lab`). **`~/mkvdi.sh "ARGS"`** (un solo argumento = línea de arranque; ya acepta un `--append` inicial y lo ignora) genera `/mnt/c/vm/maxos.img` (128 MiB) para VirtualBox.
- Tests del cargador (host): `cargo test -p vibe-efi` (16 tests con `intx_gsi_prefers_prt`; ojo: no compila `main.rs`, eso lo hace `mkvdi.sh`).
- **VirtualBox:** EFI64, **chipset ICH9 obligatorio** (PIIX3 no da xHCI), 1024 MiB, SATA (`maxos.vdi` p0, `data.vdi` p1), `--usbxhci on --mouse usbtablet --keyboard ps2`, COM1 → `maxos.log`. Ventana sin modo escalado (`GUI/Scale false`) y `EfiGraphicsResolution` = `res=` para ver nítido.

## 4. Arquitectura y decisiones esenciales
- **Cargador** `boot/efi` (solo x86_64; `efi.rs`, `lib.rs` puro y probado en `tests.rs`, `main.rs` UEFI): lee ACPI (RSDP→XSDT→MADT, MCFG, FADT→DSDT), construye un **DT sintético** (`x86_tree_pci(madt, ecam, prt)` en `lib.rs`: `/serial@3f8` `maxos,uart16550`, `maxos,apic`, `maxos,ioapic` (+`gsi-base`,`id`; el 1º con phandle 1 = padre del `interrupt-map`), `/cpus`, nodo `pci-host-ecam-generic` con `ranges` e `interrupt-map` de 32 slots×4 pines, memoria/initrd/bootargs/fb vía `patch`). Entrega: modo largo, IRQ off, ExitBootServices hecho; tablas de arranque propias (2 MiB, identidad + mapa directo `0xffff_8000_0000_0000` + kernel `0xffff_ffff_8000_0000`); ABI `kmain` SysV `rdi`=dtb `rsi`=kernel_pa `rdx`=TSC. ESP: `\EFI\BOOT\BOOTX64.EFI`, `\maxos\kernel.bin` (cabecera `MAXOSKRN`), `cmdline.txt`, `system.img` opcional.
- **Kernel** (`kernel/`, fachada `arch/x86_64`): GS base → `ArchCpu`; syscalls `rax`=nº, args `rdi rsi rdx r10 r8 r9`, vuelta con `iretq`; sin SSE; kernel `relocation-model=static`; consola 16550 en E/S 0x3F8; reloj TSC (calibrado con PIT) + LAPIC TSC-deadline; **SMP desactivado** (falta trampolín real→largo y TLB shootdown, deuda obligatoria antes de SMP); sin SMAP.
- **Numeración de interrupciones:** intid 0-14 IPI (vector 0xF0+n), 16 temporizador (0xE0), 32-207 = GSI del IOAPIC (vector 0x30+gsi); MSI-X usa intids por encima de los pines del IOAPIC (`Apic::msi_intids/msi_dest`, `pci/irq.rs::x86_msi`). Nivel ⇒ activo bajo (PCI); flanco ⇒ alto.
- **PCI:** driver `drivers/pci` sobre ECAM del DT; `PCI_MEM32/64` amplias (mem64 `0x8_0000_0000..0xfd_0000_0000`) para que el modo *keep* no mueva el BAR del framebuffer GOP. MSI-X con fallback a INTx. Los drivers piden `d.intx()` (`pci/mod.rs:228`) y registran con `irq::register_spec`.
- **INTx:** `intx_gsi(prt, dev, pin)` (`lib.rs`): usa la tabla `_PRT` leída por el cargador si la entrada es válida (GSI < 256), si no `q35_intx_gsi` (regla ICH9, solo q35; respaldo).
- **Pruebas:** self-tests (147) en TCG; los de tiempo son inestables por el anfitrión WSL (dec. 54/56). CMCI solo si `IA32_MCG_CAP` bit 10 (dec. 55). **Nota 2026-12-10:** ver "Tests rotos" en sec. 5.
- **Dec. 61 (A17):** el enrutado INTx en VirtualBox/PC real sale del `_PRT` de ACPI leído por el cargador **sin intérprete AML**: parser de bytes del `Package` (`PR01`). Limitaciones: si `source` es un `LNKx` (como `PR00`) habría que seguir `Device(LNKx)._CRS`; hardware real puede traer varios puentes/`If` (no cubierto).
- Decisión 60: PS/2 activo aunque haya otros dispositivos de entrada (laptops/PCs reales).

## 5. Estado (todo ✅ en QEMU salvo lo indicado)
Cargador+kernel arrancan; virtio (gpu/blk/net/input) por INTx y MSI-X; AHCI (`sdX`, `/data` persiste); PS/2; e1000; RDRAND; RTC CMOS; xHCI + USB tablet y teclado HID (polling→INTx→MSI-X); `--gui`; userland x86_64 arrancando; resolución `res=WxH`.
**VirtualBox (ICH9) ✅:** arranca (`boot complete` ~390 ms), AHCI sda/sdb, `/data`, 2 HID por xHCI (INTx), PS/2, compositor, `net: link up` (~6,9 s) y DHCP.

**A17 (`_PRT`):**
- Pasos 1-2 ✅: DSDT, `PR01` en 0xc34 (APIC), 120 elementos = slots 2..31 × 4 pines.
- Paso 3a ✅: el cargador imprime `ACPI: PRT slot N: g0 g1 g2 g3`. Slot 3 = `19 20 21 22` (e1000 00:03.0 INTA → GSI 19); slot 12 = `20 21 22 23` (xHCI → 20). Patrón VirtualBox: `GSI = 16 + ((slot+pin) & 7)`.
- **Paso 3b ✅ (commit 6b3f9ae; compila, arranca en VirtualBox):** `prt_report`/`dump_prt` devuelven `Option<[[u32;4];32]>`, `probe_acpi` devuelve `(madt, ecam, prt)`, `x86_tree_pci(madt, ecam, prt.as_ref())`, `x86_tree` pasa `None`, test `intx_gsi_prefers_prt`. `cargo test -p vibe-efi` ok. En VirtualBox: `bootargs "debug res=1280x800 ps2"` llega bien (arreglo de `mkvdi.sh`), xHCI sigue con INTx y 2 HID, e1000 `link down` al arrancar y `link up` a ~6,9 s.
- **Paso 4 ✅ (`apply-a17-paso4.py`):** en VirtualBox el e1000 recibe sus IRQs por GSI 19 (intid 51) gracias al `_PRT`; `icr_or`=0x8085 (LSC, TXDW, RXT0): el `link up` llega por IRQ LSC a ~5,6 s (antes ~6,9 s por sondeo). El diagnóstico (`IRQS`, log desde `link_up` al llegar a 1,2,4,8…) queda en `e1000.rs`.

**UI en VirtualBox ✅ (2026-12-10):** se veía borrosa y con escala rara por `GUI/Scale=true` (modo escalado de la ventana, con un tamaño guardado de proporción distinta a 1280x800), NO por el kernel (GOP/simplefb/compositor correctos a 1280x800, `x8r8g8b8`, stride 5120). Arreglo: `VBoxManage setextradata MaxOS GUI/Scale false` y borrar `GUI/LastNormalWindowPosition` y `GUI/LastScaleWindowPosition`; Ver → Modo escalado desmarcado; `VBoxInternal2/EfiGraphicsResolution` = `1280x800`. Si vuelve a verse mal, mirar esto antes de tocar el kernel.

**Tests (2026-12-10):** `elf_accepts_valid` fallaba porque `proc/tests.rs` fijaba `e_machine` 183 (aarch64); ahora usa `NATIVE_EM`/`OTHER_EM` por `cfg(target_arch)` y pasa. Tras el arreglo: 1 de 3 pasadas dio 147/147; las otras 2 fallaron en `console::tests::console_output_keeps_interrupt_latency_low` (latencia, anfitrión WSL; sin comparar con la base).

## 6. Siguiente paso
1. ~~Commit de 3b~~ y ~~UI de VirtualBox~~ hechos.
2. ~~Paso 4~~ hecho.
3. ~~`elf_accepts_valid`~~ hecho. (UI en VirtualBox ya hecha.)
4. A18 hecho (abajo). Siguiente: entrada en el portátil; después MSI en e1000, SMP, personalización.
5. **A19 en curso:** 2a ✅, 2b ✅, 2c-A ✅ (QEMU y portátil), 2c-B ✅ en QEMU (parcial). **Siguiente:** (a) QEMU: comprobar que el log llega hasta `init: boot complete` y que no sale `usblog flush failed` (comandos en "A19 2c-B: pruebas"); (b) QEMU `--gui --ps2`: el ratón/teclado USB no se congelan tras el volcado; (c) portátil: `mkvdi.sh "debug ps2 screenlog screenpause=15"`, Rufus DD, arrancar, y extraer el log con el script de PowerShell; (d) commit del hito; (e) 2c-C: volcado periódico (hilo/temporizador) para lo posterior a `screen::hold()`; (f) después, lo que siguiera: ratón USB en el portátil (¿mueve el cursor?), MSI/INTx real (`_PRT` por métodos), SMP.

### A18 ✅ MaxOS arranca hasta el escritorio en PC físico (2026-12-10)
**PC:** portátil Intel i3-1115G4 (Tiger Lake), x2APIC, ECAM 0xc0000000, GOP 1920x1080 en 0x40_0000_0000, sin UART. USB: `~/mkvdi.sh "debug ps2 screenlog screenpause=15"` → Rufus modo DD, Secure Boot OFF.
**Arreglos:** consola sin UART; TSC por CPUID (PIT acotado); `screenlog` (`console/screen.rs`, páginas con `screenpause=SEG`); **dec. 62:** en x86 no se reasignan BARs PCI (`enumerate_trusted`). Esto último era el cuelgue visible.
**Pendiente:** teclado y ratón no responden. `apply-a18-hold.py` (**sin compilar**) deja 30 s la última página; leer líneas `ps2:`, `xhci`/`usb`, `pci:`.
**Deuda:** `_PRT` real son métodos (`If (PICM) Return(AR0x)`), no cubierto; `PCI_MEM32` solapa el ECAM; boot tables del cargador no mapean el framebuffer alto.

### A19 (siguiente): entrada USB y log en la USB
**Log del portátil (4ª prueba):** SATA interno Dahua 1 TB como `sda` (con datos del usuario: **nunca escribir**). xHCI x2 (00:0d.0 con 5 puertos, 00:14.0 con 16): reset y No-Op ok, **ningún dispositivo enumerado** (ni la USB de arranque); la fase tarda 5 ms, sospecha: se miran los puertos sin esperar tras el reset (≥100 ms). PS/2: `keyboard ok, mouse absent`. Todo INTx cae en intid 48 (respaldo q35; el `_PRT` real no se lee), así que las IRQ pueden no llegar. NIC 8086:15fc y Wi-Fi 8086:095a sin driver.
**Decisión:** el usuario descarta el log vía RAM+reinicio. Plan: (1) enumeración USB; (2) mass storage (bulk, SCSI); (3) fichero `\maxos\log.txt` preasignado y contiguo con una marca, que el kernel sobrescribe por sectores (sin escribir código FAT; solo en la USB y tras verificar la marca).
**Pendiente:** adjuntar `C:\vm\a19.txt` (xhci, ps2, `mkvdi.sh`) y decir si el teclado integrado responde.

**A19 paso 1 `apply-a19-usb.py` (sin compilar):** en el código los puertos se miraban sin alimentar ni esperar. Añade traspaso BIOS→SO del xHCI, Port Power, 300 ms, hasta 16 puertos, y log de los primeros bytes del teclado PS/2 (pulsar teclas en la página de 30 s). Touchpad del portátil roto (no cuenta). Intel xHCI no tiene MSI-X: puede faltar MSI o el `_PRT` para el ratón USB.
**Paso 2 (tras ver la USB enumerada):** mass storage + `log.txt`, desarrollable en QEMU con `usb-storage`.

### A19 resultados (prueba 5, PC físico, `debug_ps2 screenlog screenpause=15`)
- **Teclado PS/2 ✅** (el usuario confirma que responde). Touchpad roto, no cuenta.
- **xHCI 00:14.0 (16 puertos, ahora sí enumera):** puerto 7 = `b349:b186` clase 0xef/2/1 (IAD, probablemente cámara integrada; sin HID, se ignora); puerto 8 = **ratón USB `093a:2510`** (LS, HID 3/1/2, 8 botones, informe de 4 bytes) ✅ enumerado (falta comprobar que mueve el cursor); puerto 10 (FS, ¿Bluetooth?) `GET_DESCRIPTOR` falla con código 3 (babble), se ignora; **puerto 13 SuperSpeed**: `portsc 0x00221203` = CCS=1, **PED=1 ya habilitado**, U0, CSC/WRC activos. El kernel le hace *reset* y falla con `port not enabled after reset`. Hipótesis: es la USB de arranque (USB3); en puertos USB3 no se hace reset, ya están en U0 → Enable Slot + Address Device directo con speed id 4. **Por confirmar con VID:PID.**
- xHCI 00:0d.0 (5 puertos, Thunderbolt/USB4): sin dispositivos.
- Los tiempos de etapa (p. ej. `virtio ... 15011473 us`) están inflados por las pausas de `screenpause=15`; no son lentitud real.
- Todo INTx sigue en intid 48 (respaldo q35). **El almacenamiento USB debe ir por sondeo del event ring, sin depender de IRQ.**

### A19 paso 2a ✅ (prueba 6, `apply-a19-paso2a.py`; compiló y funcionó)
Puerto 13 (USB3, ya habilitado en U0): el kernel salta el reset y enumera: `slot 4 port 13 speed 4: usb 3.20, class 0/0/0, ep0 max packet 9 (=512), id 0951:1666` (Kingston DataTraveler, **es la memoria de arranque**), `no HID interface in configuration 1`. Ratón USB `093a:2510` enumerado (mueve el cursor: pendiente de confirmar). Puerto 10 (FS) sigue con `GET_DESCRIPTOR` código 3: `enumerate` supone ep0=8 para speed 1; no hace falta, se deja. Teclado PS/2 ✅.
**Pendiente 2b:** ver `configure` (líneas 830-951), `Dev`/constantes (1-160), `Xhci` (480-560) y `drivers/block.rs` para: leer interfaz clase 8/6/0x50 (bulk-only), configurar endpoints bulk IN/OUT, CBW/CSW, SCSI READ CAPACITY/READ(10)/WRITE(10), **por sondeo**; no registrarlo como disco normal hasta tener marca verificada.

### A19 paso 2b (`apply-a19-paso2b.py`, **sin compilar**; aplica limpio sobre el `xhci.rs` subido, llaves balanceadas)
Sonda **solo lectura** de USB mass storage Bulk-Only, por sondeo, dentro de `enumerate` (antes de `configure`; no toca el camino HID): configura endpoints bulk, INQUIRY, READ CAPACITY(10), READ(10) de LBA 0..2 y escribe `usbms: ...` (firma 55AA, cabecera GPT, GUID del disco, LBA de la partición 1). No escribe ni registra disco en `block.rs`. El `Storage` se guarda en `Xhci.storage` (la memoria DMA debe vivir). Límites conocidos: sin recuperación de STALL (clear halt); si un xHCI solo tuviera la memoria y ningún HID, `init` lo detiene (`x.hid.is_empty()`), irrelevante aquí (el 00:14.0 tiene el ratón). **Para 2c:** el IRQ (`xhci_irq`) y el sondeo de almacenamiento comparten el event ring ⇒ hará falta un candado/flag (el handler solo reconoce y sale si hay una transferencia de almacenamiento en curso).

**2b en QEMU ✅ (prueba 7; compila y funciona):** `usb-storage` en un `qemu-xhci,id=xhci2` aparte (`--qemu "-device qemu-xhci,id=xhci2 -drive if=none,id=stick,file=/tmp/stick.img,format=raw -device usb-storage,drive=stick,bus=xhci2.0"`; sin xHCI propio da `No 'usb-bus' bus found`). Salida: `usbms: slot 1 USB 46f4:0001 iface 0: bulk IN 0x81 (dci 3, mps 1024, burst 15), OUT 0x02 (dci 4...)`, `INQUIRY type 0x0 'QEMU' 'QEMU HARDDISK'`, `262144 blocks of 512 bytes (128 MiB)`, `LBA0 55AA true, GPT header true, disk GUID 2848b31f8ab0054a9c6c9fc1934cbc82, partition 1: LBA 2048..247807`. El GUID cambia en cada `mkvdi.sh` (sgdisk -o): al probar en el portátil debe coincidir con el de la imagen grabada. **Siguiente:** misma imagen en el portátil (Kingston `0951:1666`, puerto 13).

**2b en el portátil ✅ (prueba 8, 2026-12-10; misma imagen que QEMU, grabada con Rufus DD en la Kingston):** xHCI 00:14.0, puerto 13 (SS, ya en U0, sin reset): `slot 4 port 13 speed 4: usb 3.20, id 0951:1666`, `usbms: ... iface 0: bulk IN 0x81 (dci 3, mps 1024), OUT 0x02 (dci 4)`, `INQUIRY type 0x0 vendor 'Kingston' product 'DataTraveler 3.0'`, ~34020 MiB (unos 69,6 M bloques de 512 B), `LBA0 55AA true, GPT header true, disk GUID 2848b31f8ab0054a9c6c9fc1934cbc82` = **el mismo GUID de la imagen** ⇒ leemos la memoria correcta por USB3 en hardware real. Partición 1 `LBA 2048..247807` (lectura de la foto con OCR; coherente con QEMU). Resto del arranque normal (ratón USB `093a:2510`, teclado PS/2, `simplefb 1920x1080`, `net: no network device`, `no usable data disk`, sda Dahua intacto). **Resuelto:** el dispositivo del puerto 13 SÍ es la USB de arranque.

### A19 paso 2c-A (`apply-a19-paso2c.py`; compila; QEMU ✅, portátil pendiente)
Qué hace: (1) crea `~/maxlog.py` y parchea `~/mkvdi.sh` (copia en `~/mkvdi.sh.bak`): mete `\maxos\log.txt` (1 MiB = 2048 sectores, contiguo, cada sector lleva `MAXOSLOG-v1 id=<ID> s=<n>`), calcula su LBA absoluto (+2048 de la partición), comprueba contigüidad y añade `usblog=LBA,2048,ID` al final de `cmdline.txt` (también lo imprime al acabar). (2) parchea `kernel/src/drivers/xhci.rs` (revertir: `git checkout kernel/src/drivers/xhci.rs`): campo `Storage.log`, `write_sectors` (WRITE(10); solo dentro de la zona verificada y **nunca el sector 0**), `usblog_test` (verifica marca+ID en el sector 0 y el último, escribe el sector 1 con un texto, SYNCHRONIZE CACHE opcional, relee y compara) y la llamada al final de la sonda. Sin `usblog=` no hace nada; `sda` no se toca (el código solo existe sobre el dispositivo USB mass storage).
**Salida esperada:** `usbms: usblog area verified: LBA a..b id XXXXXXXX` y `usbms: usblog write test OK at LBA N (read back identical)`. Avisos posibles: `marker for sector K not found` (LBA o ID mal), `write refused`, `read-back differs`.
**Riesgos de compilación a vigilar:** nombres que el parche da por existentes en `xhci.rs`/`bootargs` (`crate::bootargs::value`, `ST_DATA`, `ST_DATA_MAX`, `st.mem.write`, `self.bot`, `read_sectors`, macros `info!/warn!`, `alloc::format!`). Si falla, pegar los errores de `rustc`.
**Pasos de prueba:** (a) WSL: copiar y aplicar el parche, `~/mkvdi.sh "debug res=1280x800 ps2"` (anotar la última línea `usblog=...`); (b) QEMU: `cp /mnt/c/vm/maxos.img /tmp/stick.img` y lanzar con `--append "debug usblog=LBA,2048,ID"` (en QEMU el cmdline sale de xtask, no del de la imagen) más el `--qemu` de 2b; comprobar con `dd if=/tmp/stick.img bs=512 skip=$((LBA+1)) count=1 | head -c 120` que el sector 1 contiene el texto `MAXOS usblog test`; (c) portátil: Rufus DD, Secure Boot OFF, foto de las líneas `usbms:`; luego conectar la USB a Windows y abrir `\maxos\log.txt` (la línea 2 debe ser el texto de prueba).
**2c-A en QEMU ✅ (prueba 9):** `mkvdi.sh` dio `usblog=6022,2048,81a090e8`; salida: `usbms: usblog area verified: LBA 6022..8069 id 81a090e8` y `usbms: usblog write test OK at LBA 6023 (read back identical)`. El GUID de esta imagen es `aa08885722211041a54a07eeb52eb47f` (cambia en cada `mkvdi.sh`); en el portátil debe salir ese mismo. Comprobación externa: `dd if=/tmp/stick.img bs=512 skip=6023 count=1 2>/dev/null | head -c 120`.
**Leer el log desde Windows (2026-12-10):** la ESP de la Kingston no recibe letra en el Administrador de discos y `wsl --mount \\.\PHYSICALDRIVE1` falla con `ERROR_INVALID_DRIVE` (USB). Sirve leer sectores con PowerShell admin (solo lectura): `$fs=[IO.File]::Open('\\.\PHYSICALDRIVE1','Open','Read','ReadWrite'); $b=New-Object byte[] 512; $fs.Seek([long]6023*512,'Begin')|Out-Null; $fs.Read($b,0,512)|Out-Null; [Text.Encoding]::ASCII.GetString($b,0,110); $fs.Close()` (número de disco por `Get-Disk`; **no el de la Dahua**). Estado de fábrica comprobado en la Kingston antes del test: LBA 6023 = `MAXOSLOG-v1 id=81a090e8 s=000001`. Tras el test real debe leerse `MAXOS usblog test: ...`.
**2c-A en el portátil: prueba 10 ❌ (causa: cmdline vacío por el bug de `mkvdi.sh`, ver abajo); prueba 11 ✅:** tras arrancar desde la Kingston con la imagen `usblog=6022,2048,81a090e8`, la lectura por PowerShell dejó el LBA 6023 en `MAXOSLOG-v1 id=81a090e8 s=000001` (sin cambios). Pendiente: foto de las líneas `usbms:`/`usblog` para saber si el kernel no lo intentó, se negó a escribir, o escribió y no se persistió. Sospecha si sale `write test OK`: caché de escritura de la Kingston (el parche ignora el resultado de SYNCHRONIZE CACHE; habría que comprobarlo y no ignorarlo).
**Prueba 11 ✅ (2026-12-10, imagen con `usblog=6022,2048,373842e3`, cmdline corregido):** antes del arranque el LBA 6023 = `MAXOSLOG-v1 id=373842e3 s=000001`; tras arrancar el portátil desde la Kingston, leído con PowerShell: LBA 6023 = `MAXOS usblog test: sector written by the kernel over xHCI Bulk-Only (LBA 6023)` y LBA 6024 intacto (`s=000002`). **Queda demostrado: el kernel escribe en la USB en hardware real, solo dentro de la zona verificada.** (No se pidieron las fotos de `usbms:`; no hacen falta.)
**Ojo (prueba 10):** esa imagen se generó con los args de VirtualBox (`debug res=1280x800 ps2`), sin `screenlog screenpause=15`, y en el portátil no hubo páginas ni pausa ⇒ no se pudieron fotografiar las líneas `usbms:`. **Para el portátil usar siempre:** `~/mkvdi.sh "debug ps2 screenlog screenpause=15"`. Cada `mkvdi.sh` cambia ID, LBA y GUID: leer el sector `LBA+1` de la última línea `usblog=`.
**Causa encontrada (prueba 10, 2026-12-10):** el `cmdline.txt` que genera xtask tiene 2 líneas (comentario `# MaxOS kernel command line ...` + argumentos). El parche de `mkvdi.sh` hacía `tr -d '\r\n'`, lo que pegaba todo en una sola línea que empezaba por `#` ⇒ el cargador la ignoró entera y el kernel arrancó **sin argumentos** (sin `screenlog`, sin `usblog` ⇒ ni pausas ni test). En QEMU no se vio porque los args van por `--append`. **Arreglo:** `echo "$(grep -v '^[[:space:]]*#' $CMDF | tr -d '\r\n') usblog=..." > /tmp/cmdline.new`. Comprobación obligatoria tras cada `mkvdi.sh`: `mtype -i /mnt/c/vm/maxos.img@@1M ::/maxos/cmdline.txt` (ruta real: `\maxos\cmdline.txt`) debe ser una sola línea de args, sin `#`. Nota: `apply-a19-paso2c.py` sigue llevando el parche viejo de `mkvdi.sh`; solo importa si se vuelve a aplicar sobre un `mkvdi.sh` sin parchear.
**Diseño 2c-B (decidido 2026-12-10, pendiente de ver código):** datos del repo: todo mensaje pasa por `console::log(level,args)` (`console/mod.rs`, hoy llama a `screen::line(args)` y `emit`); `emit` puede llamarse desde IRQ ⇒ **no escribir en la USB desde ahí**. `xhci_irq` (xhci.rs:463) drena el event ring sin candado; el `Storage` vive en `Xhci.storage` (Xhci filtrado, accedido por puntero `ctx`); panic en `kernel/src/panic.rs`. Plan: (1) en `log()` añadir una captura de la línea formateada (con CRLF) en un búfer lineal en RAM (~64 KiB, spinlock apto para IRQ; se queda con lo primero y cuenta lo perdido); (2) `usblog_flush()` por sondeo vuelca el búfer a `log.txt` desde el sector 2 (el 1 queda como prueba; **nunca el 0 ni el último**; relleno con espacios del sector parcial, que se reescribe en el siguiente volcado); tras volcar se compacta el búfer; si se llena la zona, se para y se anota; (3) se llama desde puntos seguros (fin de cada etapa de `init`, cambio de página de `screenlog`, panic con `try_lock` y tiempo límite); (4) candado: flag atómico `STORAGE_BUSY`; `xhci_irq` solo reconoce y sale si está activo; **riesgo:** el sondeo de almacenamiento no debe tragarse eventos HID (hay que reenviar los ajenos a `dispatch`, o el ratón se queda sin reanclar). Hace falta ver: `xhci.rs` 930-1030 (poll de transferencia), `init` 1391-1440, `next_event`/`dispatch`, el spinlock del kernel, etapas de `init`, `screen.rs` 60-110, `panic_write`.
**2c-B, hallazgos (código visto):** `bulk()` ya reenvía a `dispatch` los eventos de otros endpoints (el riesgo de perder eventos HID está cubierto) y espera con `crate::sched::sleep(1 ms)` ⇒ **el volcado solo vale en contexto de hilo** (no en IRQ ni con spinlock); en panic hará falta una variante sin `sleep` (espera acotada con `spin_loop`). `next_event` no es atómico ⇒ el candado frente a `xhci_irq` es obligatorio (en modo ocupado: solo `USBSTS.EINT` + `IMAN`, sin tocar ERDP ni drenar). `SpinLock` en `kernel/src/sync/spinlock.rs`; etapas de arranque en `kernel/src/init.rs:79`. Falta ver: API de `SpinLock`, cola de `xhci::init` (cómo se filtra `Xhci` y se registra el IRQ, líneas 1440-1530), `init.rs` 55-100, `screen::line`, y dónde está `panic_write`.
**2c-B `apply-a19-paso2c-b.py` (2026-12-10, SIN COMPILAR; anclas probadas solo contra un repo simulado):** toca `xhci.rs`, `console/mod.rs`, `init.rs` (revertir: `git checkout` de los tres y reaplicar 2c). Implementado tal como el diseño: `console::log` → `xhci::usblog_capture(tag,args)` (RAM, 64 KiB, CRLF, cabecera `[ s.us Nc]` idéntica a la de consola); `usblog_flush()` (solo hilo) vuelca por sondeo a `log.txt` desde el sector 2 (0=marca, 1=prueba 2c-A, último=marca; zona llena ⇒ se para); candado `USB_BUSY` (en `xhci_irq` solo reconoce) y drenaje final con IRQ enmascaradas para no dejar el HID sin rearmar; un xHCI con almacenamiento y sin HID ya no se detiene; volcado tras cada etapa de `init` y antes de `screen::hold()`; `panic_write` copia el texto y hace volcado de emergencia con esperas por `spin_loop`. Las rutas de `SpinLock` e `Instant` las descubre el script leyendo los `use` del repo (aviso si no las encuentra). **Límites conocidos:** (a) mensajes posteriores a `hold()` no se vuelcan hasta el panic (falta volcado periódico: 2c-C); (b) el panic usa `USBLOG.lock()` y se colgaría si el panic ocurre dentro de la captura; (c) se escribe 1 sector por comando (lento pero simple); (d) lo que `write_raw`/consola de usuario escriban no se captura (solo `log` y panic).
### A19 2c-B: pruebas (2026-12-10)
**QEMU ✅ parcial (prueba 12):** con `~/mkvdi.sh "debug ps2 screenlog screenpause=15"` → `usblog=6022,2048,44a347ca`; se copió `maxos.img` a `/tmp/stick.img` y se lanzó con `--append "debug usblog=6022,2048,44a347ca"` + `--qemu "-device qemu-xhci,id=xhci2 -drive if=none,id=stick,file=/tmp/stick.img,format=raw -device usb-storage,drive=stick,bus=xhci2.0"`. Resultado: `mtype -i /tmp/stick.img@@1M ::/maxos/log.txt` muestra la marca (sector 0), el texto de prueba (sector 1) y **el log del kernel desde la primera línea** (`MaxOS: kernel at 0x1800000 ... bootargs`, `boot: UEFI firmware`, `stage: mm::init`, `irq: APIC`, `cpu0: signature...`). Lo pegado estaba cortado por `head -c`; **no se ha mirado aún el final del log**.
**Comprobar el final (QEMU):** `mtype -i /tmp/stick.img@@1M ::/maxos/log.txt | tr -d '\r' | grep -a "boot complete\|usblog flush failed\|xhci:" | tail` ; ver el final: `mtype -i /tmp/stick.img@@1M ::/maxos/log.txt | tr -d '\r' | sed -n '/boot complete/,+3p'`.
**Comprobar el ratón USB (QEMU):** `cargo xtask x86 --gui --ps2 --append "debug usblog=LBA,2048,ID" --qemu "<el mismo -device ...>" --run` y mover el ratón tras el arranque: debe seguir moviendo el cursor (si se congela, el candado `USB_BUSY`/drenaje final de `usblog_flush_all` falla).
**Portátil (pendiente):** (1) `~/mkvdi.sh "debug ps2 screenlog screenpause=15"` (apuntar `usblog=LBA,2048,ID`; comprobar con `mtype -i /mnt/c/vm/maxos.img@@1M ::/maxos/cmdline.txt` que es UNA línea sin `#`); (2) Rufus DD a la Kingston, Secure Boot OFF; (3) arrancar (con `screenpause=15` cada página dura 15 s); (4) en Windows, PowerShell **como administrador**, extraer el log (cambiar `$lba0` por el LBA de `usblog=`; el script busca la Kingston por nombre, NUNCA la Dahua):
```powershell
$d = Get-Disk | Where-Object FriendlyName -like 'Kingston*'
if (-not $d) { "No encuentro la Kingston"; return }
$lba0 = 6022
$fs = [System.IO.File]::Open("\\.\PHYSICALDRIVE$($d.Number)",'Open','Read','ReadWrite')
$buf = New-Object byte[] 512
$sb = New-Object System.Text.StringBuilder
for ($k = 1; $k -lt 2047; $k++) {
  $fs.Seek([long]($lba0+$k)*512,'Begin') | Out-Null
  $fs.Read($buf,0,512) | Out-Null
  $t = [Text.Encoding]::ASCII.GetString($buf)
  if ($k -ge 2 -and $t.StartsWith('MAXOSLOG-v1')) { break }   # sector sin escribir
  [void]$sb.Append($t)
}
$fs.Close()
$sb.ToString().TrimEnd() | Set-Content C:\vm\maxos-usb.log -Encoding ASCII
"guardado en C:\vm\maxos-usb.log"
```
El fichero resultante (`C:\vm\maxos-usb.log`) trae el log completo del arranque en el portátil (sin fotos): buscar `xhci:`, `usbms:`, `usblog`, `warn`. Si el portátil se cuelga o no arranca con 2c-B: volver a la imagen de 2c-A (`git stash` o `git checkout` de los tres ficheros + reaplicar `apply-a19-paso2c.py`) para aislar.
**Estado del repo:** los parches 2c-A y 2c-B están aplicados en el working tree de `~/vibeOS` (rama `main`); **sin commit todavía** (hacer un commit por hito: `git add -A && git commit -m "A19 2c: log USB"` tras confirmar QEMU).
**Aprendido (resumen):** (1) `mkvdi.sh` NO acepta los args de VirtualBox para el portátil: usar siempre `"debug ps2 screenlog screenpause=15"`; (2) `wsl --mount` falla con USB y la ESP no recibe letra en Windows ⇒ leer sectores crudos con PowerShell; (3) el `cmdline.txt` de xtask tiene un comentario `#` en la primera línea: nunca pegar líneas; (4) los parches se escriben "sin compilar": si el parche no compila, `mkvdi.sh` muestra los errores de `rustc` (pegarlos).
**Para 2c-B (log continuo) — plan original:** el IRQ (`xhci_irq`) y el sondeo comparten el event ring ⇒ candado/flag; 2c-A no lo necesita porque la prueba corre en `enumerate`, antes de activar INTx.

### A19 paso 2 (plan original): USB mass storage + log sin parser FAT
1. **2a (pequeño):** puertos USB3: si `PED=1` y PLS=U0, saltar el reset y direccionar con el speed id del puerto; imprimir VID:PID en cada enumeración (incluida la de clase 8/6/0x50 = mass storage). Verificar en el PC que aparece la USB.
2. **2b:** driver Bulk-Only (CBW/CSW, SCSI INQUIRY, READ CAPACITY(10), READ(10), WRITE(10)), configurar endpoints bulk, **por sondeo**. Probar primero en QEMU con `-device qemu-xhci -device usb-storage,drive=...` (sin reiniciar el portátil). Primero solo lectura.
3. **2c (log):** `mkvdi.sh` crea `\maxos\log.txt` de tamaño fijo (p. ej. 1 MiB) contiguo, con marca `MAXOSLOG-v1` + ID aleatorio, calcula su LBA absoluto en la imagen y lo pasa en `cmdline.txt` (`usblog=LBA,SECTORES,ID`). Rufus DD copia bit a bit, así que el LBA vale en la USB. El kernel **no parsea FAT**: lee ese LBA, verifica marca e ID y solo entonces sobrescribe sectores. Volcado al llenar un sector, cada N líneas y en panic. Windows ve `log.txt` normal.
**Reglas de seguridad:** nunca escribir en `sda` (Dahua con datos del usuario) ni en ningún dispositivo sin marca+ID verificados; relleno del fichero con espacios/saltos de línea para que el Bloc de notas lo lea.
**Hace falta del repo (para hacer el parche):** `ls kernel/src/drivers/usb* kernel/src/drivers/xhci*`, `wc -l` de ellos, y el cuerpo de la función que hace el reset de puerto y la de Address Device; además `cat ~/mkvdi.sh`.

### Receta estándar (la IA debe dar SIEMPRE todos los comandos completos)
**WSL** (parche + imagen):
```bash
cp /mnt/c/Users/*/Downloads/apply-XXX.py ~/      # el parche descargado
cd ~/vibeOS && python3 ~/apply-XXX.py && ~/mkvdi.sh "debug res=1280x800 ps2"
```
**PowerShell** (VM `MaxOS`, controlador `SATA`):
```powershell
$vb="C:\Program Files\Oracle\VirtualBox\VBoxManage.exe"
& $vb controlvm MaxOS poweroff
& $vb storageattach MaxOS --storagectl SATA --port 0 --device 0 --medium none
& $vb closemedium disk C:\vm\maxos.vdi
Remove-Item C:\vm\maxos.vdi
& $vb convertfromraw C:\vm\maxos.img C:\vm\maxos.vdi --format VDI
& $vb storageattach MaxOS --storagectl SATA --port 0 --device 0 --type hdd --medium C:\vm\maxos.vdi
& $vb startvm MaxOS
```
Esperar ~15 s, `& $vb controlvm MaxOS poweroff` y en **WSL**: `grep -n "ACPI:\|bootargs\|e1000\|net:" /mnt/c/vm/maxos.log`.
QEMU: `cd ~/vibeOS && cargo xtask x86 --gui --ps2 --run`. Tests x86: `cargo xtask x86 --selftest --append "test" --run`. Tests del cargador: `cargo test -p vibe-efi`.

## 7. Preguntas abiertas
- ¿Hardware real traerá `_PRT` por rutas distintas (varios puentes, `If`, `LNKx`)? (no cubierto)
- ¿`console_output_keeps_interrupt_latency_low` falla también en la base (`git stash`) o es el anfitrión WSL?
- ~~A18: teclado/ratón~~ PS/2 teclado ✅, ratón USB enumerado (falta probar movimiento). ~~¿Es la USB de arranque el dispositivo del puerto 13?~~ Sí (Kingston 0951:1666, GUID coincide).
- `second_woken` intermitente; sin confirmar causa.
- `utest` (tests de userland) pendientes de `system.img`.

## 8. Plantilla para retomar con otra IA
> Port vibeOS a x86_64 (MaxOS, uso personal). Adjunto `MaxOS_PROYECTO.md` y `CLAUDE.md`. WSL2 Debian como root en `~/vibeOS`. Sin agente de código: tú das comandos/parches, yo pego la salida. Lee, di en qué fase estamos y propón el siguiente paso pequeño y verificable. Al terminar, devuélveme el documento actualizado. Sé eficiente con los tokens.

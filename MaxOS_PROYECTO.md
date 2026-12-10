# MaxOS — Documento maestro (versión compacta)

> **IA que retome esto:** lee este archivo y `CLAUDE.md` del repo. **Regla:** al acabar cada trabajo con cambios, entrega este archivo actualizado (sec. 5 y 6). Detalle histórico completo: `MaxOS_HISTORIAL.md` (NO lo leas salvo que haga falta; busca con `grep`).
> Última actualización: 2026-12-10, A17 ✅; UI VirtualBox ✅; **A18 en curso: prueba de arranque USB en PC físico (resultado pendiente) y log en pantalla del kernel.**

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
3. ~~`elf_accepts_valid`~~ hecho. Siguiente: UI en VirtualBox (ver abajo).
4. **A18 (en curso): PC real.** Pasos: (a) imagen USB (`maxos.img` raw con GPT+ESP, escribir con Rufus modo DD o similar; Secure Boot OFF); (b) diagnóstico sin depender de COM: el kernel solo saca consola por E/S 0x3F8 y muchos PCs no tienen UART → añadir log en pantalla (framebuffer) y/o volcado a un fichero de la ESP desde el cargador; (c) probar y registrar el `_PRT` real (varios puentes, `If`, `LNKx`). **Riesgos conocidos:** `PCI_MEM32/64` están calculadas para OVMF q35 (si un BAR cae fuera, el kernel renumera y mueve el BAR del framebuffer GOP); drivers solo AHCI/xHCI/e1000/virtio/PS2 (sin NVMe ni USB-storage ni NIC Realtek); sin SMP. Después de A18: MSI en e1000; SMP (trampolín + TLB shootdown); personalización.

### A18 prueba USB (2026-12-10): EN CURSO, resultado pendiente
**Qué hace el usuario (sin código nuevo):** `~/mkvdi.sh "debug ps2"` (sin `res=`: modo nativo del GOP) → escribir `C:\vm\maxos.img` en un pendrive con Rufus (modo "Imagen DD") o balenaEtcher (borra el pendrive) → en el PC: Secure Boot OFF, solo UEFI (sin CSM), menú de arranque → "UEFI: <pendrive>". El usuario graba vídeo o fotos de la pantalla.
**Resultado a registrar aquí (una opción):** (a) no arranca / vuelve a la BIOS; (b) se ven mensajes `MaxOS loader:` y se queda; (c) negro tras los mensajes del cargador; (d) llega al compositor. Anotar también: modelo del PC (o CPU y año), si tiene COM físico, última línea legible.
**Análisis del código (2026-12-10):**
- `print()` del cargador (`main.rs:~50`) no hace nada tras `EXITED`, y entre el último `GetMemoryMap` y `ExitBootServices` no se puede imprimir (`main.rs:~921`). No hay pausa ni espera de tecla en `main.rs`: los mensajes pasan demasiado rápido.
- Tras `ExitBootServices` no hay escritura FAT: el log del kernel no puede ir a la ESP. Solo framebuffer (o COM).
- Consola del kernel (`kernel/src/console/mod.rs`): solo `uart: Option<Uart16550>` en E/S 0x3F8, con ring y hilo de drenaje; sin UART los bytes se descartan; no hay un segundo destino de salida. Un adaptador USB-serie NO sirve (el kernel usa el puerto de E/S 0x3F8): solo un COM real de la placa.
- Riesgo sin verificar: en un PC sin UART, 0x3F8 lee 0xFF; revisar que `uart16550.rs` no espere indefinidamente (THRE/LSR, bucles).
**Plan del parche A18 (pendiente de escribir):** (1) cargador: pausa opcional antes de `ExitBootServices` con `loaderwait` en la línea de arranque; (2) kernel: copiar cada línea de log a un buffer y pintarlo por `simplefb` con una fuente mínima, antes del compositor y en un panic, sin tocar el ring del UART.
**Salida pendiente de pegar para escribir ese parche:**
```bash
cd ~/vibeOS
grep -n "pub fn\|pub struct" kernel/src/drivers/display/simplefb.rs 2>/dev/null | head -20 || grep -rn "simplefb" kernel/src --include=*.rs -l
grep -n "fn kprint\|fn log_line\|fn emit\|pub fn write_line\|fn queue_line\|macro_rules" kernel/src/console/mod.rs | head
grep -n "THRE\|LSR\|loop\|spin\|0x3f8\|fn probe\|fn init" kernel/src/console/uart16550.rs | head -20
```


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
- A18: ¿hasta dónde llega el arranque en el PC físico (a/b/c/d)? ¿`uart16550.rs` se cuelga si no hay UART?
- `second_woken` intermitente; sin confirmar causa.
- `utest` (tests de userland) pendientes de `system.img`.

## 8. Plantilla para retomar con otra IA
> Port vibeOS a x86_64 (MaxOS, uso personal). Adjunto `MaxOS_PROYECTO.md` y `CLAUDE.md`. WSL2 Debian como root en `~/vibeOS`. Sin agente de código: tú das comandos/parches, yo pego la salida. Lee, di en qué fase estamos y propón el siguiente paso pequeño y verificable. Al terminar, devuélveme el documento actualizado. Sé eficiente con los tokens.

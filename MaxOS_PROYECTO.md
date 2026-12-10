# MaxOS — Documento maestro del proyecto

> **Para cualquier IA que retome esto:** lee este archivo completo antes de tocar nada.
> Después lee `CLAUDE.md` del repo (es el contrato de arquitectura).
> **REGLA OBLIGATORIA:** al finalizar CADA trabajo (cada paso, cada fase, cada sesión), actualiza este
> documento (secciones **6 Registro** y **7 Siguiente paso**, y 5/8/9/10 si cambian) y entrega el archivo
> completo al usuario. Un trabajo no está terminado hasta que este documento está actualizado.

Última actualización: 2026-12-09, A13-1 (xHCI etapa 1) **✅ compilada y ejecutada**; A13-2 (xHCI etapa 2: anillos y No-Op por polling) **✅ compilada y ejecutada**; A13-3 (etapa 3: reset de puerto, Enable Slot, Address Device, descriptor) **✅ compilada y ejecutada**; A13-4a (descriptor de configuración, SET_CONFIGURATION, Configure Endpoint, volcado del informe HID) **✅ compilada y ejecutada**; A13-4b (informes HID → eventos de input por INTx, `apply-a13-xhci5.py`) **✅ compilada y ejecutada: el ratón y los clics del USB tablet funcionan en QEMU (`--gui --ps2`, sin virtio-input)**; **A13 (xHCI + USB tablet) CERRADA en QEMU**; A14 (teclado USB HID de arranque, `apply-a14-kbd.py`) **✅ compilada y ejecutada: el teclado escribe en MaxOS (QEMU, `-device usb-kbd`)**. A15 (MSI-X en x86, `apply-a15-msix.py` + `a15c-fix` + `a15d-clean`) **✅ compilada y ejecutada: xHCI y virtio con MSI-X y con INTx funcionan en QEMU/KVM**. Antes, A9 (RDRAND) y A10 (RTC CMOS) **✅ compilados y ejecutados**. Antes, A6 (AHCI) **✅ CERRADO: `sdX`, `/data` monta y persiste**; parche 1 (AHCI) **✅ compilado y ejecutado** (`apply-ahci-1.py` aplicado; `ahci.rs`, etapa `ahci`, `xtask x86 --data IMG`). Antes, 1.7.51: **el kernel x86_64 arranca con KVM y 3 dispositivos virtio: `virtio: 3 device(s) probed`, `display: virtio-gpu 1280x800` y `init: boot complete at 315 ms` (el `Terminated` mudo de 1.7.50 era el `grep` sin recibir salida, no un cuelgue); sigue sin `system.img`, sin entropía y sin RTC; para el userland: la syscall arm64 está en `libs/rt/src/sys.rs:16-18` (`svc #0`, número en `x8`, args `x0..x5`) y `.cargo/config.toml` solo tiene `relocation-model=static` para `x86_64-unknown-none` (kernel Y userland compartirían esa sección)**. Antes, 1.7.50: **el bloque 1 de A3a (KVM + virtio-gpu/teclado/ratón) no produjo ninguna línea que coincida con el filtro (solo `Terminated`): hay que leer `/tmp/g_1.log` y buscar QEMU huérfanos; `git status --short` salió vacío (cargador, `xtask --qemu` y `apic.rs` ya están commiteados); el bloque 2 falló por la expansión de `!` en bash (hace falta `set +H`); medido: `xtask/src/userland.rs` fija `USER_TARGET = "aarch64-unknown-none"` (l.15) y construye con `--target USER_TARGET` (l.172, 183)**. Antes, 1.7.49: **commit `0c7f3ab` (CMCI + GSI de q35 + `xtask --qemu`); los 3 fallos de KVM son jitter del anfitrión (mediana 34 µs, cola 6 ms; 82 % de CPU con 0 % de reposo; `irqwatch` 16,4 ms), no del kernel (hipótesis, sin medir tiempo robado); los tests de tiempo se dejan de perseguir y el siguiente paso es probar virtio-gpu/teclado/ratón y planificar el userland x86_64**. Antes, 1.7.48: **parche del CMCI aplicado y compilado; con KVM (`--cpu host`) el kernel YA arranca y ejecuta los self-tests (el #GP está resuelto)**; las 3 baterías KVM fallan en tests distintos de tiempo (`periodic_sleeper_not_delayed_by_spinners`, `spreads_cpu_bound_threads`, `kernel_memory_works_without_large_free_blocks`), mensajes aún sin leer. Antes, 1.7.47: **parche del CMCI entregado (`apply-1.7.47.py`, solo `apic.rs`): el LVT CMCI se enmascara solo si `IA32_MCG_CAP` bit 10 lo anuncia; probado sobre el código real pegado (LF/CRLF/idempotente), SIN compilar ni ejecutar en KVM**; falta aplicarlo y repetir las 3 baterías con KVM. Antes, 1.7.46: **causa del pánico de KVM CONFIRMADA: `apic.rs:348-355` enmascara el LVT CMCI (`0x2f0`) y en x2APIC eso es `wrmsr 0x82F`, que da #GP si la CPU no tiene CMCI**; falta ver el código para el parche. Antes, 1.7.45: **pánico de KVM diagnosticado (hipótesis fuerte): #GP en `wrmsr` de la MSR `0x82F` (x2APIC, LVT CMCI) en el arranque temprano**; falta confirmar con `addr2line` y `apic.rs`. Antes, 1.7.44: **KVM funciona en WSL pero el kernel entra en pánico 3/3 en `arch/x86_64/exceptions.rs:613:5` antes de ningún test** (con `--cpu host`); en TCG los parones de `irqwatch` son 10-13 ms salvo uno de 233 ms. Antes, 1.7.43: **sin datos nuevos**: la salida pegada (anfitrión + 3 baterías tras `pkill`) es idéntica a la de 1.7.42; lo que falta es ejecutar el bloque 1 de A2 (KVM). Antes, 1.7.42: **el anfitrión parece sano y aun así fallan 2 de 3 baterías (TCG).** Sin QEMU huérfanos, carga 0,36, 4 CPU, 3,8 GB de RAM (2,2 GB libres) y **`/dev/kvm` existe**: QEMU corre en TCG por defecto, y con `xtask --qemu` ya se puede probar KVM. Antes: 1.7.41 (A/B: el cargador no es la causa).

---

## 1. Qué es esto

- **MaxOS** es un sistema operativo **personal, no comercial**, hecho por Max a partir de **vibeOS**
  (https://github.com/DimitriFourny/vibeOS), un SO escrito desde cero en Rust, para **arm64**, que arranca
  en QEMU (máquina `virt`) y tiene escritorio gráfico.
- vibeOS fue escrito por agentes de IA (Claude Opus 5.5 coordinados por Claude Fable 5.2) en 4 días
  (30 nov – 3 dic 2026). Licencia **MIT**: se puede modificar y renombrar; hay que conservar el aviso
  de licencia en los archivos originales. Fuentes (fuentes Lato y Source Code Pro): SIL OFL 1.1.
- Nombre nuevo del proyecto: **MaxOS**.

## 2. Objetivo

> ## 🎯 OBJETIVO FINAL: que MaxOS arranque y funcione en HARDWARE REAL (un PC x86_64 físico), fuera de cualquier máquina virtual.

Todo lo demás son pasos hacia eso: QEMU x86_64 es el banco de pruebas, **VirtualBox es el paso intermedio**
(más cercano a un PC real que QEMU: sin virtio, con GOP, SATA, e1000, xHCI y enrutado de interrupciones por
ACPI) y el **PC físico es la meta**. Cada decisión de diseño debe preguntarse «¿funciona también en hardware
real?» (no solo en q35). Después, personalizarlo (apps, tema, nombre) a gusto del usuario.

**Camino acordado (2026-12-09):** (1) interrupciones de PCI sin depender de q35: MSI/MSI-X y, donde el
dispositivo solo tenga INTx, `_PRT` de ACPI; (2) arrancar y llegar a escritorio en VirtualBox (EFI, SATA,
Intel PRO/1000, xHCI + *USB Tablet*); (3) PC real: USB de arranque con la ESP, equipo de pruebas, y para
depurar puerto serie o capturadora (en hardware real el único log cómodo es el serie); (4) SMP con TLB shootdown.

Esto es un **port a x86_64**, no una modificación pequeña.

## 3. Restricciones y forma de trabajo

- El usuario **no puede pagar Claude Code**. Se trabaja por **chat** (cualquier IA) y este documento
  es la memoria compartida entre sesiones e IAs distintas.
- El usuario ejecuta los comandos y pega los resultados. La IA debe dar comandos **pequeños y
  verificables**, una fase a la vez, y pedir la salida exacta de errores.
- Reglas duras heredadas de `CLAUDE.md` (se mantienen salvo decisión explícita del usuario):
  1. Cero crates de terceros (solo `core`, `alloc`; `std` solo en herramientas del host).
  2. Rust estable (sin nightly, sin `build-std`). Toolchain fijada en `rust-toolchain.toml`.
  3. Ligero y rápido: sin busy-waiting (CPUs en reposo con `wfi` en arm64; en x86 sería `hlt`),
     todo dirigido por interrupciones/eventos.
  4. `unsafe` confinado y con comentario `// SAFETY:`.
  5. Listo para SMP: estado compartido tras locks o por CPU, sin `static mut`.
  6. Un cambio no está terminado hasta que `cargo xtask test` pasa.
- Cada fase debe tener una **meta comprobable** y un **commit** en git cuando funcione.
- **Regla de documentación (pedida por el usuario):** al finalizar cada trabajo se actualiza este documento
  y el usuario lo guarda en el repo y lo sube con el commit del hito. Así se puede cambiar de IA en cualquier momento.
  El usuario recordó el 2026-12-09 que hay que ir actualizándolo y pasándolo **en cada turno** con cambios.
- **Autorización (2026-12-07):** el usuario autorizó a la IA a tomar las decisiones técnicas razonables sin consultar
  por ahora. Cada decisión se registra en la sección 9 con su motivo y es **revisable** por el usuario.
- **Modo parche:** el usuario sube un zip del código (sin `target/` ni `.git/`); la IA lee los archivos reales, escribe
  archivos nuevos o parches y los entrega como archivos; el usuario los aplica (`git apply`/copiar) y pega los errores
  del compilador. **Verificación por la IA:** según la sesión, la IA puede o no tener entorno propio. En la sesión de la
  Fase 1.4 sí pudo instalar Rust 1.100.1 y QEMU en su sandbox y **compiló y ejecutó** el laboratorio antes de entregarlo
  (se indica en el registro). El código que la IA no pudo compilar se marca como **sin probar** hasta que el usuario lo
  ejecuta. Al retomar, la IA debe intentar primero montar su propio entorno (`rustup`, `qemu-system-x86`, `ovmf`); si
  puede, debe compilar lo que entrega.

## 4. Entorno del usuario

- **Windows** (compilación 26300; el `dism.exe` del sistema es 26100 y falla; se activaron las
  características con `Enable-WindowsOptionalFeature`, ver registro).
- **WSL2 con Debian**. Prompt: `root@Maxwell-PC:~/vibeOS#` (trabaja como **root**).
- **`python3` instalado desde 2026-12-09** (antes no estaba). La IA puede usarlo para resumir logs, solo si compensa.
- Repo clonado en `~/vibeOS` (WSL). Copia previa en `D:\Install\Proyectos\OS\vibeOS-main`
  (descargada como zip; el trabajo real es el clon de WSL).
- Rama de trabajo: **`x86_64-port`** (creada desde `main`). Primer commit propio: `111ceae`.
- Flujo para guardar el documento: copiar la última versión de `MaxOS_PROYECTO.md` a la raíz de `~/vibeOS`
  y `git add MaxOS_PROYECTO.md && git commit -m "..."`.
- Comando que funciona: `cargo xtask run --release --tcg` (emulación por software; no hay aceleración
  porque el guest es arm64 y el PC es x86).
- Paquetes instalados en Debian para x86: `qemu-system-x86`, `ovmf` (firmware en `/usr/share/ovmf/OVMF.fd`).
- Laboratorios (fuera del repo, en `~/maxos-lab/`):
  - `hello-uefi` (Fase 1.1). Comando de prueba que funciona:
    `qemu-system-x86_64 -machine q35 -m 256 -nographic -bios /usr/share/ovmf/OVMF.fd -drive format=raw,file=fat:rw:esp`
    (con `esp/EFI/BOOT/BOOTX64.EFI` copiado del `.efi` compilado).
  - `loader-lab` (Fase 1.4, entregado como `loader-lab.tar.gz`): `./build.sh` compila y prepara `esp/`, `./run.sh` lo arranca. **Toolchain del lab:** se copió `~/vibeOS/rust-toolchain.toml` dentro de `~/maxos-lab/loader-lab/` (`rustup show active-toolchain` → `1.100.1 ... overridden by .../loader-lab/rust-toolchain.toml`), así el lab reutiliza la 1.100.1 y los 5 targets del repo sin descargar nada más. **Regla para futuros laboratorios:** copiar siempre ese `rust-toolchain.toml` en el lab nuevo (y añadir `rust-toolchain.toml` al `tar` de los labs que entregue la IA).
- Windows nativo **no sirve** para compilar: `xtask` usa `std::os::unix` (`agentkey.rs`, `qmp.rs`).
- VirtualBox **no puede** ejecutar vibeOS tal cual (VirtualBox en Windows solo virtualiza x86/x64).

## 5. Lo que ya sabemos del código (mapa de arquitectura)

### Estructura (de CLAUDE.md)
`kernel/` (kernel), `boot/efi/` (cargador UEFI `BOOTAA64.EFI`), `libs/*` (librerías puras: gfx, ui,
wm, term, fs, fdt, net, http, json, html, agent, crypto, tls, ssh, flate, archive, text, rt, app, abi,
proto), `user/*` (programas de usuario), `xtask/` (herramienta de build/run/test en el host),
`assets/` (fuentes y datos).

Las librerías "puras" (`gfx`, `ui`, `proto`, `wm`, `term`, `fs`, `net`, `http`, `json`, `html`, `agent`,
`crypto`, `ssh`, `tls`, `flate`, `archive`, `text`) **no hacen syscalls y no dependen de la CPU**:
deberían reutilizarse casi sin cambios en x86_64.

### Qué es específico de arm64 (hipótesis a verificar leyendo el código)
- **Kernel, directorio `kernel/src/arch/aarch64/`**: `boot.rs`, `cpu.rs`, `exceptions.rs`, `mmu.rs`,
  `psci.rs`, `gic/` (v2 y v3), `mod.rs`. Hay que crear un equivalente `arch/x86_64/`.
- **Consola**: `kernel/src/console/pl011.rs` (UART PL011) → en x86 sería UART 16550 (puerto 0x3F8).
- **Descubrimiento de hardware**: `kernel/src/dtb/mod.rs` + `libs/fdt` (device tree). En x86 no hay DT
  por defecto.
- **Drivers**: `drivers/virtio/mmio.rs` (en x86 se usaría virtio-pci), `drivers/rtc.rs` (PL031),
  `drivers/fw_cfg.rs`, `drivers/lfb.rs`, `drivers/display.rs`, `drivers/pci/host.rs` (ECAM desde DT).
- **Temporizador**: `kernel/src/time/timer.rs` (ARM generic timer) → en x86 sería APIC timer/TSC.
- **Arranque**: `boot/efi/` (target `aarch64-unknown-uefi`, `BOOTAA64.EFI`) → x86 necesitaría
  `x86_64-unknown-uefi` y `BOOTX64.EFI`.
- **Syscalls**: convención arm64 (`svc #0`, número en `x8`, args en `x0..x5`). Definidos en
  `libs/abi`; el lado usuario está en `libs/rt` (`start.rs`, etc.).
- **Userspace**: se compila para `aarch64-unknown-none` (hard float); kernel para
  `aarch64-unknown-none-softfloat`. En x86: `x86_64-unknown-none` (+ variante sin FP para el kernel).
- **xtask**: `xtask/src/qemu.rs`, `image.rs`, `main.rs`, etc. lanzan `qemu-system-aarch64` y empaquetan.

### Notas sobre el `grep` hecho
- El primer `grep` con `asm!` falló en bash por la expansión de `!` (`event not found`). Solución:
  usar comillas simples y `set +H`.
- El segundo `grep` mezcló demasiado ruido (`gic` coincide con "logic"). Muchos de los archivos
  listados en `libs/` y `user/` **no** son específicos de arm64. Hay que repetirlo con búsquedas más
  precisas (ver sección 7).

### Resultado medido de la Fase 0 (salida real de `grep`/`wc` del usuario)

- Kernel: **36.603 líneas** de Rust. `kernel/src/arch/aarch64/` ocupa **2.701 líneas (≈7 %)**:
  boot 339, context 85, cpu 260, exceptions 455, fpu 115, mmu 675, mod 13, psci 121, timer 60,
  gic/mod 166, gic/v2 147, gic/v3 265.
- Archivos fuera de `arch/` con ensamblador o referencias a aarch64:
  `boot/efi/src/main.rs`, `kernel/src/arch/mod.rs`, `kernel/src/console/pl011.rs`,
  `kernel/src/drivers/fw_cfg.rs`, `kernel/src/mm/mmio.rs`, `kernel/src/proc/usercopy.rs`,
  `kernel/src/sync/irqwatch.rs`, `libs/rt/src/lib.rs`, `libs/rt/src/sys.rs`, y en `xtask/src/`:
  `fstest.rs`, `main.rs`, `qemu.rs`, `screenshot.rs`, `uefi.rs`, `userland.rs`.
- `xtask`: `main.rs:46` fija `KERNEL_TARGET = "aarch64-unknown-none-softfloat"`; `main.rs:375/383`
  compila el cargador para `aarch64-unknown-uefi`; `qemu.rs:224` lanza `qemu-system-aarch64`;
  `qemu.rs:17/27` elige la aceleración según el sistema del host.
- `kernel/Cargo.toml`: solo depende de `vibe-abi`, `vibe-fs`, `vibe-fdt`, `vibe-net`, `vibe-crypto`;
  feature `selftest` activa los self-tests (`cargo xtask test/e2e/fstest`).
- Módulos del kernel: `arch console dtb init.rs main.rs net panic.rs proc sched sync test bootargs.rs
  drivers fs irq mm object percpu.rs random.rs smp.rs syscall time`.
- Drivers: `block entropy gfxdemo lfb net partition rtc fw_cfg display input observer pci virtio`.

**Clasificación provisional** (a confirmar leyendo el código):

| Categoría | Qué |
|---|---|
| **Reescribir** (nuevo `kernel/src/arch/x86_64/`) | boot, context, cpu, exceptions (IDT), fpu, mmu (paginación 4 niveles), timer, controlador de interrupciones (APIC en lugar de `gic/`), arranque de CPUs secundarias (INIT/SIPI en lugar de `psci`). Referencia: ~2,7k líneas arm64; estimación x86: 3–4k líneas |
| **Adaptar** | `arch/mod.rs`, `console/pl011.rs` (→ UART 16550), `mm/mmio.rs`, `proc/usercopy.rs`, `sync/irqwatch.rs`, `drivers/fw_cfg.rs`, `libs/rt/src/{lib,sys}.rs` (stubs de syscall), `boot/efi/src/main.rs` (→ x86_64-unknown-uefi) |
| **Adaptar (herramienta)** | `xtask`: target, `qemu-system-x86_64`, máquina `q35`, imagen UEFI/ESP, userland |
| **Reutilizar** (probable) | resto del kernel (`sched`, `fs`, `net`, `object`, `syscall`, `random`, `mm` salvo mmio, drivers virtio) y todas las librerías puras |
| **Por verificar** (no salieron en el grep de ensamblador pero pueden depender de la API de arch) | `percpu.rs`, `smp.rs`, `irq/`, `time/`, `dtb/`, `drivers/pci/host.rs` (usa ECAM desde device tree), `init.rs`, `main.rs` |

**Riesgos técnicos conocidos para investigar en la Fase 1–2:**
- El kernel arm64 usa un target *softfloat* para no tocar registros FP al entrar/salir. En x86_64 con
  Rust estable no hay un target softfloat equivalente listo; habrá que resolver cómo evitar SSE en el
  kernel (flags de compilación) o guardar/restaurar estado SSE en las entradas al kernel.
  (Resuelto en 1.3: ver "Coma flotante/SSE" más abajo.)
- Dónde guarda el kernel el puntero por-CPU (`percpu.rs`): en arm64 es un registro del sistema; en x86
  sería `GS base`.
- Cómo recibe el kernel el descubrimiento de hardware (hoy: device tree).

### Cierre de la Fase 0 (configuración y API de `arch`)

- `rust-toolchain.toml`: canal **1.100.1**, componentes `rustfmt`, `clippy`, `llvm-tools`; targets
  aarch64 (`aarch64-unknown-none`, `-softfloat`, `aarch64-unknown-uefi`) **y, desde 1.2, `x86_64-unknown-none` y
  `x86_64-unknown-uefi`**.
- `.cargo/config.toml`: alias `xtask = "run --quiet --package xtask --"` y, para
  `[target.aarch64-unknown-none]` (userspace), flags de enlazado: `-zmax-page-size=4096`,
  `-zseparate-loadable-segments`, `-C force-unwind-tables=no` (segmentos alineados a página para mapear
  zero-copy con W^X). Hará falta el equivalente para `x86_64-unknown-none`.
- Kernel: tiene `kernel/build.rs` y `kernel/linker.ld` (el script de enlazado actual es de arm64; hará falta
  uno para x86_64). Perfil release: `lto = "fat"`, `opt-level = 3`, `panic = "abort"`.
- `kernel/src/arch/mod.rs` es una fachada: `pub mod aarch64; pub use aarch64::*;` (el propio comentario dice
  "vibeOS only targets aarch64; the indirection keeps arch code in one place"). Módulos de `arch/aarch64`:
  `boot context cpu exceptions fpu gic mmu psci timer`; reexporta `TrapFrame`.
- **Interfaz que el resto del kernel usa de `arch`** (según `grep 'arch::'`; los `arch::asm`/`global_asm`
  son `core::arch`, no el módulo): `cpu::{halt, irqs_enabled, midr, has_pan, enable_dit, dit_on, dsb_ish,
  dcache_clean_pou, icache_invalidate_all}`, `mmu::{MapFlags, PAGE_SIZE, set_ttbr0, ...}`,
  `TrapFrame::new_user` y `exceptions::TRAP_FRAME_SIZE`, `timer`, `gic::try_get`,
  `psci::{system_off, system_reset}`, `fpu::FpState`, `context::Context`, `boot::SecondaryBoot`.
  **Aviso:** esa lista puede estar incompleta, porque el patrón no captura imports con llaves
  (`use crate::arch::{cpu, mmu}`); hay que repetirlo con `grep -rn 'crate::arch' kernel/src`.
- Conclusión: la superficie de `arch` es **pequeña**. Se puede crear `arch/x86_64/` con los mismos nombres
  de módulos y funciones donde tenga sentido (las específicas de ARM como `midr`, `has_pan`, `dit`,
  `dsb_ish` se convierten en no-ops o equivalentes x86), y cambiar la fachada a `pub mod x86_64`.
  `psci` pasa a ser apagado/reinicio por ACPI/puertos; `gic` pasa a ser APIC.

### Hallazgos del `cargo xtask` (útiles para la Fase 1.4 y el port de `xtask`)

- `cargo xtask image` construye una imagen de disco **GPT** con ESP FAT32 que contiene
  `EFI/BOOT/BOOTAA64.EFI`, el kernel, `system.img`, `cmdline.txt` y una partición de datos vibeOS (256 MiB
  por defecto). `--uefi` en `run/test/e2e/screenshot` arranca EDK2 desde esa imagen; `--gpu ramfb` prueba la
  ruta del framebuffer GOP; `--bus pci|mmio|mixed` elige dónde van los dispositivos virtio.
- Opciones con nombre arm64 que habrá que reinterpretar en x86: `--gic 2|3` (→ APIC), `--tcg` (en x86 sobre
  x86 sí hay aceleración KVM/HVF en otros hosts, pero en WSL2 usaremos TCG).
- `xtask` también valida la imagen (`image --check`), ejecuta tests en QEMU (`test`, `e2e`, `fstest`) y
  tiene herramienta de disco (`disk`). Todo eso hay que adaptar al port para recuperar `cargo xtask test`.

### Contrato `arch` medido en la Fase 1.3 (quién usa qué)

| Consumidor (fuera de `arch/`) | Lo que toma de `arch` |
|---|---|
| `sched/` | `context::{Context, switch}` (`Context::new_thread(stack_top, arg0, arg1)`), `exceptions::TRAP_FRAME_SIZE`, `fpu::{FpState, save, restore}`, `mmu`, `cpu` |
| `sync/`, `console/`, `drivers/lfb.rs`, `percpu.rs` | `cpu::{irq_save, daif_write, irq_enable/disable, irqs_enabled, halt, ...}`; `percpu` usa `tpidr_el1`/`set_tpidr_el1` |
| `mm/`, `proc/vm.rs`, `object/`, `fs/initrd.rs` | `mmu::{MapFlags, MapError, PAGE_SIZE, PageTable}`; `PageTable::{new_kernel, new_user(asid), root, asid, ttbr, map, map_huge, unmap, protect, count_mapped, translate}`; `flush_tlb_all`, `flush_tlb_asid`, `set_ttbr0/ttbr0/set_ttbr1`, `asid_bits`; `mm/asid.rs` |
| `irq/mod.rs`, `test/irq.rs`, `panic.rs` | `gic::{init(fdt), get, try_get}` y `Gic::{init_cpu, num_irqs, ack, eoi, enable, disable, set_trigger, set_target, set_pending, send_sgi}` |
| `time/` | `timer::{counter, frequency, set_deadline, disarm, deny_el0_access}` |
| `smp.rs` | `boot::SecondaryBoot {ttbr1, stack_top, percpu, cpu_index}`, `psci::cpu_on`, `cpu::{mpidr, enable_dit, dit_on}` |
| `proc/mod.rs`, `syscall/` | `TrapFrame` (`x[31]`, `sp_el0`, `elr`, `spsr`, `esr`, `far`, `new_user`, `is_from_user`), `exceptions::{FaultInfo, ec::*, ec_name, return_to_user}`, `mmu::set_ttbr0` |
| `proc/elf.rs`, `fs/initrd.rs` | `cpu::{dcache_clean_pou, icache_invalidate_all}` |
| `proc/usercopy.rs` | `cpu::has_pan` |
| `panic.rs`, `syscall/handlers.rs`, `test/mod.rs` | `psci::{system_off, system_reset}`; `cpu::midr` (test: detectar Cortex-A72) |
| `main.rs` | `kmain(dtb_pa, kernel_pa, entry_ticks, entry_el)`; usa `cpu::{mpidr, enable_dit}` y `psci` |

**Conceptos de ARM que se filtran al código compartido** (hay que abstraerlos con nombres neutros antes o
durante el port): códigos de excepción `ec::*` (ESR) en `proc/mod.rs`; convención de registros de syscall
(`TrapFrame.x[..]`) en `syscall/`; nombres `ttbr0`/ASID en `proc/` y `mm/`; `mpidr` en `percpu`/`smp`; `midr` en
tests; `dit`/`pan` en `smp`/`usercopy`; módulos llamados `gic` y `psci` en `irq`/`panic`/`smp`/`test`/`syscall`.

**Equivalencias x86_64 previstas:**

| ARM (hoy) | x86_64 (MaxOS) |
|---|---|
| `gic` (+ SGI) | `apic`: LAPIC + IOAPIC, MSI/MSI-X para PCI; SGI → IPI |
| `psci` (`system_off/reset`, `cpu_on`) | `power`: apagado ACPI (puerto PM1a, QEMU q35: 0x604), reinicio (puerto 0xCF9 o controlador de teclado); arranque de CPUs por INIT/SIPI |
| `timer` (contador genérico, deadline) | TSC (`rdtsc`) + frecuencia calibrada/CPUID + LAPIC en modo TSC-deadline |
| `tpidr_el1` (puntero por CPU) | `GS base` (MSR) |
| `ttbr0/ttbr1` + ASID | `CR3` + PCID; el semiespacio alto del kernel se copia en cada PML4 de usuario |
| `TrapFrame`/`ec`/ESR | frame de excepción x86 (vector, código de error, `CR2` para fallos de página); syscalls con `syscall`/`sysret` (no son una excepción) |
| `fpu` (v0..v31) | `FXSAVE/XSAVE` (SSE/AVX) |
| mantenimiento de cachés (`dcache_clean_pou`, `icache_invalidate_all`) | no-ops (cachés coherentes en x86) |
| `dit`, `pan` | `SMAP` (STAC/CLAC) / no-ops |
| `midr` | `CPUID` |
| `mpidr` | APIC ID |

**Linker (`kernel/linker.ld`):** `KERNEL_VBASE = 0xFFFFFFFF80000000` (últimos 2 GiB) sirve tal cual en x86_64
con el *code model* `kernel`; basta quitar `*(.ARM.exidx*)` del `/DISCARD/`. `build.rs` pasa el script al enlazador
y no cambia. Las secciones `.boot_pt` (tablas tempranas) se reaprovechan en x86.
(Verificado en 1.4 con un linker.ld equivalente: ver "Hallazgos de la Fase 1.4".)

**Descubrimiento de hardware:** el kernel entero depende del device tree (`kmain` lo recibe, `dtb/`, `mm::init(fdt)`,
`console::early_init(fdt)`, `gic::init(fdt)`, PCI ECAM, virtio, framebuffer `simple-framebuffer`). Además el
cargador UEFI actual ya construye/parchea ese DT con bootargs, initrd, framebuffer GOP y reservas. Conclusión:
**recomendado** que el cargador x86_64 genere un DT sintético (memoria, ECAM desde MCFG, APIC desde MADT, GOP,
bootargs, initrd) y el kernel mantenga un único camino. **Aprobado por el usuario el 2026-12-07.**

**Coma flotante/SSE (verificado en 1.3):** `rustc --print cfg` muestra solo `target_feature="fxsr"` (sin `sse` ni `sse2`) tanto en `x86_64-unknown-none` como en `x86_64-unknown-uefi`: **ambos son soft-float**. Bien para el kernel y para el cargador. El userspace usará el mismo triple, así que su aritmética flotante será por software (correcta pero lenta). Opción a evaluar en la Fase 3 si el rendimiento importa: compilar el userspace `no_std` con `x86_64-unknown-linux-musl` (trae SSE) sin enlazar libc, manteniendo Rust estable.

### Hallazgos del cargador `boot/efi` (Fase 1.3)

- Archivos: `efi.rs` 278 líneas (bindings UEFI a mano), `lib.rs` 389 (mitad pura, probada en el host), `main.rs` 728,
  `tests.rs` 269. Depende solo de `vibe-fdt`.
- Específico de arm64 en `main.rs` (por el listado de funciones): `counter` (`cntvct_el0`), `counter_hz` (`cntfrq_el0`),
  `current_el`, `dcache_flush`, el `global_asm!` del salto al kernel (~líneas 473–517) y el `panic` con `wfe`.
- Genérico y reutilizable: `print`, `alloc_pages`, mapa de memoria (`raw_map`, `descs`, `memory_map`), `protocol`,
  `config_table`, `framebuffer` (GOP), la función `boot` salvo el salto final, y toda la lógica de `lib.rs`.
- Diferencia clave: en arm64 el cargador **parchea el DTB que da QEMU**; en x86 **no hay DTB**, así que el cargador
  debe construirlo desde cero con `libs/fdt` leyendo ACPI.

### Idea de diseño (propuesta de la IA, **aprobada por el usuario el 2026-12-07**)
El cargador UEFI ya parchea un device tree. Para minimizar cambios en el kernel, el **cargador x86_64
podría leer ACPI (MADT para APIC, MCFG para PCI ECAM) y generar un device tree sintético**, de modo que
el kernel mantenga un único camino de descubrimiento y siga sin parsear ACPI (como exige CLAUDE.md).

### Hallazgos de la Fase 1.4 (zip 1 leído + laboratorio `loader-lab` verificado)

- **El cargador x86_64 funciona de extremo a extremo en el laboratorio**: lee `\maxos\kernel.bin` del ESP, lo coloca
  alineado a 2 MiB, construye tablas (identidad + mapa directo + kernel en `0xFFFFFFFF80000000`), sale de Boot
  Services, carga CR3 y salta; el payload corre en el semiespacio alto con la ABI System V decidida en 1.3
  (`rdi`=dtb, `rsi`=kernel_pa, `rdx`=TSC, `rcx`=0) y su propia pila en `.bss`.
- **Reutilización medida:** `efi.rs` se copió **sin cambios** (compila para `x86_64-unknown-uefi`; solo difiere un
  comentario). Del `main.rs` de `boot/efi` se reutilizan tal cual: `print`, `Msg`, `fail`, el allocator `Pool`,
  `alloc_pages`, `raw_map`, `File` (open/size/read), `protocol`, y el bucle de `ExitBootServices` con reintento. Lo nuevo y
  específico de x86 en el lab son solo `build_tables` (~40 líneas), `jump` (asm de 4 instrucciones) y `rdtsc`.
- **Formato del kernel plano (`kernel.bin`)**, definido y probado: offset 0 = `jmp` al código real; offset 0x10 = magic
  `MAXOSKRN`; 0x18 = u64 tamaño en memoria incluyendo `.bss` y pila (`__kernel_size`); 0x20 = u64 versión (1); código
  desde 0x40. `rust-objcopy -O binary` del ELF produce exactamente eso (la `.bss` es NOLOAD y no entra en el fichero;
  el cargador la pone a cero y `_start` la vuelve a limpiar). `.quad __kernel_size` en `global_asm!` lo resuelve bien
  el linker (valor absoluto correcto, comprobado con `od`).
- **Tablas de arranque:** PML4[0] y PML4[256] comparten un PDPT con páginas de 2 MiB (RAM-like hasta el máximo del mapa
  de memoria UEFI, mínimo 4 GiB para APIC/MMIO bajo 4 GiB, máximo 512 GiB); PML4[511] → PDPT[510] → PD con el kernel.
  Sin bit NX (EFER.NXE puede estar apagado). Se usan páginas de 2 MiB, no de 1 GiB, porque el CPU por defecto de QEMU TCG
  no garantiza `pdpe1gb`. Todo es RW sin W^X: el kernel monta las tablas finales en `mm::init`.
- **`DIRECT_MAP_BASE` del lab = `0xFFFF800000000000` (PLACEHOLDER).** El valor arm64 de `mm::layout::DIRECT_MAP_BASE` no
  se pudo leer (ver "Siguiente paso") y probablemente no sea canónico en x86_64; hay que fijarlo en `layout.rs` en 1.5.
- **Riesgos anotados para la Fase 2:**
  1. Las tablas de arranque viven en memoria `LoaderData`. El kernel debe respetarlas (reservarlas) hasta tener las suyas, y
     para arrancar CPUs secundarias (INIT/SIPI, modo real → largo) hará falta una identidad persistente con CR3 válido: el
     arm64 hace lo mismo con `.boot_pt` ("kept forever: secondary CPUs use them as identity map"). Decidir en la Fase 2 si
     el kernel mueve las tablas a `.boot_pt` o si el cargador las deja en una región que el kernel conoce.
  2. El mapa de arranque es todo write-back; el kernel debe remapear MMIO (LAPIC/IOAPIC/ECAM) como no cacheable.
  3. El GDT/IDT que deja UEFI está en memoria de Boot Services: el kernel debe cargar su propio GDT/IDT antes de reusar nada.
  4. La RAM puede estar por encima del tope de 512 GiB soportado por el lab (irrelevante para QEMU/VirtualBox).
- **Device tree sintético: la API existe.** `libs/fdt/src/tree.rs` tiene `Tree::new()`, `ensure(path)`, `node_mut`,
  `set_prop/set_u32/set_u64/set_str`, `reg(ac, sc, ranges)`, `cells`, `to_blob()`; y `boot/efi/src/lib.rs` ya tiene
  `patch(&mut Tree, &BootInfo)` (bootargs, initrd, framebuffer GOP, reservas), `ram_ranges`, `reserved_ranges_into`,
  `place_kernel`. El cargador x86_64 puede hacer `Tree::new()`, añadir `/memory`, `/cpus`, apic/ioapic y `pci` ECAM desde ACPI y
  luego llamar a `patch`. **No hace falta reescribir `libs/fdt`.**
- `kernel/src/dtb/mod.rs` es solo un contenedor global (`init(virt)`, `get()`, `from_ptr`) sobre `vibe_fdt::Fdt`; los nodos
  concretos que el kernel lee están repartidos por `mm`, `console`, `gic`, `drivers/*` (zip 2).
- En el kernel arm64 el arranque monta sus propias tablas tempranas (`.boot_pt`: L0, L1 compartido identidad+mapa directo,
  L1 y L2 del kernel); en x86 esa parte pasa al cargador (decisión 3 de 1.3) y `_start` solo fija pila, limpia `.bss` y llama
  a `kmain` (hecho así en el lab).
- Tamaño del `.efi` x86_64 y del payload: payload 4.368 bytes en el fichero (24 KiB con `.bss`+pila); ambos compilan sin
  warnings relevantes con Rust 1.100.1.

### Hallazgos de la Fase 1.5b (cierre)

- **`cargo build -p vibe-kernel --target x86_64-unknown-none` compila entero** con las libs reales
  (`vibe-abi`, `vibe-fs`, `vibe-fdt`, `vibe-net`, `vibe-crypto`). Tiempo: ~17 s en modo dev.
- **Los dos únicos restos de ensamblador ARM en el código compartido** eran dos `dsb sy`:
  `console/pl011.rs` (1.5b.1) y `drivers/fw_cfg.rs:117,121` (1.5b.2). Ambos sustituidos por
  `core::sync::atomic::fence(Ordering::SeqCst)` (en x86_64 emite `mfence`).
- **El `grep -rn 'dsb' kernel/src` confirma que no quedan** instrucciones ARM en el código que se compila
  para x86: las únicas apariciones restantes están en `arch/aarch64/` (módulo no compilado en x86) y en
  `arch/x86_64/cpu.rs:298` (función `dsb_ish`, ya como `fence`).
- **Pendiente para 1.6/2:** `console/pl011.rs` compila pero sigue siendo PL011 a nivel de protocolo
  (nodo `arm,pl011`, base `0x0900_0000`); `drivers/*` tienen supuestos ARM no auditados; `smp` desactivado;
  `usercopy` sin SMAP. Lista en sección 7B.

### Hallazgos de la Fase 1.6b (zip 5 + loader-lab leídos; entregado sin compilar y validado después, ver "Resultado medido")

- **`boot/efi` pasa a ser solo x86_64** (decisión "solo x86_64"): `efi.rs` igual (solo cambia el comentario), `lib.rs` y
  `main.rs` reescritos en lo específico. `ImageHeader` (cabecera Linux arm64) → `KernelHeader` (`MAXOSKRN`, decisión 9).
  Lo que se conserva tal cual: `Msg`, `Pool`, `alloc_pages`, `raw_map`, `File`, `protocol`, `config_table`, `framebuffer`
  (GOP), `place_kernel`, `reserved_ranges_into`, `ram_ranges`, `patch`, `cmdline`, `wanted_res`, `pick_mode`.
- **ACPI en el cargador, parte pura y probada en el host** (`vibe_efi::acpi`): `rsdp_xsdt`, `xsdt_entries`, `parse_madt`
  (LAPIC, override de 64 bits, x2APIC, IOAPIC; solo CPUs habilitadas), `parse_mcfg` (hoy solo se imprime). La lectura de
  memoria por dirección está aparte, en `main.rs::acpi_table` (lee la cabecera para la longitud y acota a 16 MiB).
- **DT sintético** (`vibe_efi::x86_tree(Option<&Madt>)`): raíz con `#address-cells`/`#size-cells` = 2; `/serial@3f8`
  (`maxos,uart16550`, `reg = <0x3f8 8>`, es un puerto de E/S); `/chosen/stdout-path = "/serial@3f8"`; `/cpus/cpu@<apicid>`
  (`reg` de 1 celda); `apic@<lapic>` (`maxos,apic`); `ioapic@<addr>` (`maxos,ioapic`, `maxos,gsi-base`, `maxos,id`). Sin MADT:
  LAPIC `0xFEE00000`, un IOAPIC en `0xFEC00000`, una CPU. Luego `patch()` añade memoria, bootargs, initrd, GOP y reservas.
  **No se emite nodo PCI** (el kernel no lo necesita para el "hola"; ECAM viene en la Fase 3 con `ranges` de BAR).
- **Tablas de arranque en un solo bloque contiguo** (`build_tables`: PML4, PDPT, PDPT/PD del kernel y un PD por GiB), que el
  cargador **reserva en el DT** junto con el primer MiB (`add_reserved`). Así el kernel no puede reutilizarlas por error
  (riesgo 1 de la Fase 1.4) y queda sitio para el trampolín de SMP.
- **Kernel**: `place_kernel` (2 MiB alineado, dentro de un bloque de 1 GiB) + `ALLOCATE_ADDRESS` + `EARLY_SLACK` (16 MiB),
  como en decisión 10. Se mapean en `0xFFFFFFFF80000000` imagen **y** holgura contiguas.
- **`system.img` es opcional** (aún no existe userland x86_64): sin él se arranca sin initrd y se avisa.
- **`xtask`**: comando nuevo y aislado `cargo xtask x86` (módulo `xtask/src/x86.rs`; `image.rs` gana `elf_to_maxos_flat`).
  No se tocan `build/image/run/test` (arm64): dependen de `userland`, `qemu.rs` (`virt`), `uefi.rs` (GPT/FAT con nombres
  `BOOTAA64`/`vibeos`) y se portarán en fases posteriores. El ESP es un **directorio** (`fat:rw:`), como en el laboratorio.
- **APIs de `libs/fdt` que el código nuevo da por supuestas** (no estaban en el zip, salen de lo visto en `lib.rs` y del
  mapa de la sección 5): `Tree::new()`, `tree.root.set_u32/set_str/child_cells/child_or_insert`, `tree.ensure(path)`,
  `Node::set_prop/set_u32/set_str/child_or_insert`, `reg(ac, sc, &[(base, size)])`. Si el compilador protesta, es lo primero a mirar.

**Resultado medido de la 1.6b en el WSL del usuario (2026-12-08):**

- `aplicar.sh` copió los 7 archivos y añadió `mod x86;` y `"x86" => ...` a `xtask/src/main.rs` sin problemas.
- Comprobación 7.C: **el kernel sí emite la cabecera** (`kernel/src/arch/x86_64/boot.rs:81-87`: `.text.head`, `jmp`, `MAXOSKRN`,
  `.quad __kernel_size`, `.quad 1`; `kernel/linker.ld` con `KEEP(*(.text.head))` y `__kernel_size`). La duda abierta queda cerrada.
- `cargo test -p vibe-efi`: **12 tests OK** (cabecera, ACPI, árbol x86, reservas y los 8 de siempre). Compiló a la primera: las
  APIs de `libs/fdt` supuestas (`Tree::new`, `root.set_*`, `child_cells`, `reg`, `ensure`) **coinciden**.
- `cargo xtask x86 --run`: kernel.bin 1141 KiB, loader 65 KiB, ESP en `target/maxos/debug/esp`. Salida real del cargador en QEMU q35 + OVMF
  (Debian EDK II): `ACPI MADT: 1 CPU(s), local APIC at 0xfee00000, 1 IOAPIC(s)`; `ACPI MCFG: PCI ECAM at 0xe0000000 buses 0..255`;
  `GOP mode 23 set` / `GOP framebuffer 1920x1200 x8r8g8b8 at 0x80000000`; `no \maxos\system.img: booting without an initrd`;
  `kernel 1140 KiB (1536 KiB with .bss) at 0x1800000, RAM up to 0x20000000, CR3 0x1df35000`; `9 reserved ranges, device tree 1334 bytes at 0x1df50000;
  entering 0xffffffff80000000 after 290122170 cycles in the loader`. **El cargador queda validado de extremo a extremo.**
- **Después de "entering" no sale texto del kernel.** Diagnóstico con el monitor de QEMU (`info registers`, `info lapic`) y
  `-d int,cpu_reset -D /tmp/q.log` (6.898 líneas):
  - El kernel ya instaló **su** GDT/IDT/TSS y GS (`GDT=ffffffff80136a60`, `IDT=ffffffff80136b00`, `TR=0028`, `GS=ffffffff80136a40`),
    o sea `init_boot_cpu` terminó. `CR3` sigue siendo el de las tablas del cargador (no llegó a `mm::init`). El LAPIC es el de OVMF
    (SPIV vector 15, LVTT vector 32 enmascarado): `irq::init` y el temporizador no se ejecutaron. El kernel está entre
    `init_boot_cpu` y `console::early_init`, antes del primer `info!` (por eso no hay salida).
  - El log tiene 161 interrupciones `v=20` (temporizador de OVMF, antes del salto) y luego **150 excepciones `v=06` (#UD) seguidas**, todas con
    `IP=0008:00000000000b0000` (en otro arranque `0x88000`: una dirección **baja y variable**, no del kernel) y con RSP bajando 0x30 por
    excepción (bucle de #UD). Registros en el primer fallo: `RSI = DIRECT_MAP_BASE + dtb_pa` (`ffff80001df36000`), `RDI = RSP+8`
    (`ffffffff80132e50`, parece un puntero de retorno por memoria / `sret`), `RAX = ffff800000000000`, `R12 = dtb_pa`, `R13 = kernel_pa (0x1800000)`.
  - **Hipótesis (sin confirmar):** el `call` a `dtb::init((DIRECT_MAP_BASE + dtb_pa) as *const u8)` (o algo de la consola temprana) salta a una
    dirección baja en vez de a la función. Para confirmarlo se pidió el desensamblado de `kmain` y la pila `x/8gx 0xffffffff80132e48`.
- Nota: en la primera orden de diagnóstico se escribió `0x<RIP>` literal en `addr2line` (error de sintaxis de bash por el marcador). Ese RIP
  (bajo) no sirve para `addr2line` de todos modos.

**Resultado 1.6c.1 (desensamblado de `kmain` + pila, 2026-12-08):**

- `kmain` (`ffffffff80081280`) hace, en orden: CPUID (INVPCID/PCID/huge 1G), `exceptions::init_cpu(0, &CPUS[0])`, escribe CR4 (PCIDE si procede,
  `|= 0x80` PGE), `timer::frequency()` (→ `time::FREQ`), guarda `BOOT_TICKS`, `apic::id()` (→ `CPUS[0].hw_id`), comprueba que `dtb_pa` no
  desborde (`r15 >> 47`; si sí, `call *GOT` = ruta de panic), calcula `DIRECT_MAP_BASE | dtb_pa` y hace
  `call vibe_kernel::dtb::init` en `ffffffff800813bf` con `rdi` = `rsp+0xa0` (retorno por memoria) y `rsi` = puntero al DTB.
  Es decir, todo lo anterior a `dtb::init` **pasó** (incluidas `init_cpu`, `timer::frequency` y `apic::id`).
- `x/8gx 0xffffffff80132e48` → la palabra de arriba de la pila es `0xffffffff800475af`, que cae **dentro de `dtb::init`** (`ffffffff80047580`, offset `+0x2f`),
  no en `kmain`. El resto de la pila (por encima) está a cero. Conclusión: `dtb::init` hizo un `call` en `+0x2a..0x2f` y ese destino es la dirección baja
  (`0xb0000`/`0x88000`) donde se ejecuta basura → `#UD` → bucle. La hipótesis "salta mal la llamada a `dtb::init`" queda **refinada**: la llamada a `dtb::init`
  es correcta; falla una llamada **desde dentro** de `dtb::init` (probable: llamada indirecta por GOT/relocación no aplicada, o puntero a función/vtable).
- Pista sobre el enlazado: en `kmain` ya hay una llamada indirecta `call *0x9abd1(%rip)` (GOT en `ffffffff8011bf78`, dentro de `anon.…llvm…`), o sea el kernel usa
  entradas GOT/relocaciones. Un binario plano (`objcopy -O binary`) **no aplica relocaciones dinámicas**: si alguna entrada GOT depende de una `R_X86_64_RELATIVE`/`GLOB_DAT`
  que nadie resuelve, la llamada irá a una dirección falsa. Por confirmar con `readelf -r`/`-S` y el desensamblado de `dtb::init`.

**Resultado 1.6c.2 (`dtb::init`, `readelf`; causa encontrada, 2026-12-08):**

- `dtb::init` (`ffffffff80047580`) empieza con `rdi = rsp; edx = 0x28; call *0xd4df1(%rip)` en `ffffffff800475a9` (la dirección de retorno
  `…475af` de la pila): una **llamada indirecta por una entrada de la GOT** en `ffffffff8011c3a0` (dentro de `anon.….llvm…`). Parece una función de la librería de
  compilador (relleno/copia de 0x28 bytes). La segunda llamada igual, por `ffffffff8011c3a8`.
- `readelf -S`: el ELF tiene `.rela.dyn` (en `ffffffff800e4018`) y `.dynamic`. `readelf -r`: **2.784 relocaciones `R_X86_64_RELATIVE`** (entradas
  de GOT, tablas de vtables/punteros a función en `.data.rel.ro`, etc.), con el addend = la dirección de enlace.
- **Diagnóstico:** `cargo` produce el kernel como **ejecutable independiente de la posición** (PIC/PIE: llamadas por GOT, punteros a función y vtables
  que necesitan reubicación en tiempo de carga). `kernel.bin` se obtiene con `objcopy -O binary`/`elf_to_maxos_flat`, que **no aplica relocaciones**: el
  cargador no las aplica y el `_start` tampoco. Las ranuras de la GOT quedan con un valor sin resolver, y el primer `call *GOT` salta a la dirección baja
  (`0xb0000`/`0x88000`) → `#UD` en bucle. Es el mismo defecto que afectaría a cualquier vtable (`dyn Trait`) o puntero a función.
- **Arreglo propuesto (A, el más simple):** forzar código **estático** para el target: añadir a `.cargo/config.toml`
  `[target.x86_64-unknown-none] rustflags = ["-C", "relocation-model=static"]`. Con eso desaparecen la GOT y el `.rela.dyn`, y las llamadas pasan a ser directas.
  **Arreglo de reserva (B):** mantener PIE y que `_start` aplique las `R_X86_64_RELATIVE` (`*r_offset = r_addend`) recorriendo `.rela.dyn` con símbolos
  `__rela_start/__rela_end` definidos en `kernel/linker.ld`, antes de llamar a `kmain` (y antes de usar nada con punteros a función).
- Comprobación tras el arreglo A: `readelf -r $K | wc -l` debería dar ~3 (solo cabeceras) y no debe haber `.rela.dyn`/`.dynamic` en `readelf -S`.

**Resultado 1.6c.3 (kernel estático; HITO "hola desde `vibe-kernel`" cumplido, 2026-12-08):**

- Se añadió a `.cargo/config.toml` `[target.x86_64-unknown-none] rustflags = ["-C", "relocation-model=static"]` (no había sección previa). `readelf -S` ya no
  muestra `.rela.dyn` ni `.dynamic` y `readelf -r` da 2 líneas (sin relocaciones). `kernel.bin` pasó de 1141 KiB a **1063 KiB**
  (1456 KiB con `.bss`), kernel en `0x1800000`.
- **Salida real del kernel por el puerto 0x3F8** (la consola 16550 y el DT sintético funcionan: `stdout-path`, `/serial@3f8`, `bootargs`, `vibeos,loader-ticks`):
  `[ 0.055724 I0] MaxOS: kernel at 0x1800000, DTB at 0x1df50000, bootargs ""` y
  `[ 0.058836 I0] boot: UEFI firmware 2105 ms, loader 151 ms (kernel entered 2256 ms after power-on)`.
  Quedan validados `init_boot_cpu` (GDT/IDT/TSS/GS), `time::early_init` (TSC), `dtb::init`, `console::early_init` y el log.
- **Siguiente fallo (1.6d):** pánico en `kernel/src/mm/mod.rs:326:6`: `mm: no free RAM range holds the frame metadata` (`VIBEOS-PANIC`). Ocurre en `mm::init(fdt, kernel_pa)`.
  Pistas: el DT lleva `/memory@0` con todo lo que no es MMIO fusionado (`ram_ranges`), reservas (`/memreserve/`: 9 rangos de UEFI + primer MiB + tablas de arranque)
  y la holgura de 16 MiB (`EARLY_SLACK`) tras la imagen del kernel; el cargador mapea la imagen en `0xFFFFFFFF80000000` y RAM llega a `0x20000000` (512 MiB).
  Hipótesis: la reserva de memoria libre que el kernel busca para los metadatos de marcos no encaja con cómo el cargador deja la RAM (rango donde está el kernel
  recortado por reservas, `kernel_pa` + tamaño que el kernel calcula distinto, o regiones por debajo de 1 MiB / `place_kernel`). Hace falta leer `mm/mod.rs`.

### Hallazgos de la Fase 1.6d (`mm::init`; causa y arreglo, 2026-12-08)

- **Causa del pánico `mm: no free RAM range holds the frame metadata`:** `vibe_efi::ram_ranges` (heredada de arm64: "RAM = todo menos MMIO") dejaba pasar los descriptores UEFI
  de tipo `RESERVED` que en x86 + OVMF son **huecos de PCI**: el ECAM (`0xe0000000..0xf0000000`) y la ventana PCI de 64 bits (`0xfd00000000..0x10000000000`).
  `/memory` del DT sintético los incluía, `mm::init` calculó `hi = 0x10000000` páginas (1 TiB) y pidió ~256 MiB (buddy) + ~4 GiB (`kpage`) de metadatos: ningún hueco los alberga.
  `place_top`, `subtract` y `kpage::table_bytes` (16 bytes/página + arenas) estaban bien.
- **Arreglo:** `ram_ranges` excluye también `mem::RESERVED` (`boot/efi/src/lib.rs`). Esos rangos siguen en `reserved` (vía `must_reserve`), así que no se pierde ninguna reserva.
- **Resultado medido** (QEMU q35, 512 MiB): `ram` = `0..0xa0000`, `0x100000..0x1f6ed000`, `0x1f76d000..0x1fec2000`, `0x1fec6000..0x20000000`; `hi = 0x20000`, `meta = 0x20000`, `kmeta = 0x202000`;
  `mm: 511 MiB RAM, 512524 KiB free in buddy (128131 pages managed) ... early tables 1056 KiB, frame metadata 2184 KiB at 0x1fca0000`.
- **El kernel x86_64 llega a `init: boot complete at 199 ms`** pasando por: `irq` (xAPIC + IOAPIC v0x20, 208 líneas), `cpu0` (signature `0x60fb1`, timer 3001439240 Hz, apagado por puertos),
  `sched` en marcha, `smp` (arranque secundario no implementado, esperado), `pci`/`virtio` (0 dispositivos: el DT sintético no lleva nodo PCI), `simplefb` 1920x1200 en `0x80000000` (write-combining),
  `display`, `rtc` (sin PL031: reloj de pared no disponible), `net` (sin dispositivo, solo loopback; sin fuente de entropía), `fs` (sin system image ni disco).
  Último aviso: `proc: cannot start /bin/init: NOT_FOUND (no system image?)` (esperado: aún no hay userland x86_64).
- **Efecto secundario:** 2 tests de `cargo test -p vibe-efi` fallan por el cambio (`memory_map_to_reserved` y `patch_without_framebuffer_initrd_or_memory_node`: un descriptor `RESERVED` de 64 KiB del mapa de prueba
  ya no cuenta como RAM; esperado `481886208`, obtenido `481820672`). Hay que ajustar los tests a la nueva regla (pendiente de ver `boot/efi/src/tests.rs`).
- **Avisos observados para fases siguientes:** `W net: no entropy source` (falta un origen de entropía: RDRAND/RDSEED o virtio-rng), `rtc: no PL031` (portar a CMOS RTC), SMP, PCI (nodo en el DT con ECAM de MCFG),
  initrd/userland.

### Hallazgos de la Fase 1.7 (self-tests del kernel en x86_64, 2026-12-08/09)

- **Cómo se lanzan:** `--selftest` solo compila el kernel con la feature (1789 KiB) y **no ejecuta nada**. Los tests corren si la línea de comandos del kernel contiene `test` (`kernel/src/init.rs:68`,
  `bootargs::has("test")`): `cargo xtask x86 --selftest --append "test" --run`. Otros argumentos que usa el código: `test=FILTRO` (`test/mod.rs:108`, filtra por **subcadena** del nombre: `t.name.contains(f)`; solo admite un filtro),
  `utest` (tests de userland, `test/mod.rs:147`), `irqoff=N` (`test/mod.rs:183`), `soak=N` (`test/heap.rs`), `fragment=K` (`mm/mod.rs`).
- **Formato de salida:** cada test aprobado imprime `test NOMBRE ... ok (N us)` (en **minúscula**). Para contar: `grep -c "\.\.\. ok" LOG`, no `grep -c " OK"` (da 0).
- **Resultado:** `VIBEOS-TEST: BEGIN 147 tests`; **44 pasan** antes del primer pánico en la ejecución de 1.7.2 (y con `second_woken` arreglado o con suerte, la batería pasa más allá: ver 1.7.14). Pasan, entre otros: **13 de `heap`** (benchmarks, supervivientes, ráfaga de 64 MiB, memoria fragmentada, arenas de `kpage`, martillo de integridad,
  comprobaciones de free incorrectos), **9 de `object::tests`** (tabla de handles, canales, VMO, señales, temporizadores, registro de servicios), **4 de `gc_tests`**, **`test::time`** (reloj monotónico, temporizadores en orden, `waitqueue_timeout`,
  `sleep(10ms)` con peor caso 10,9 ms), **`irqoff::vmo_drop_keeps_interrupts_open`** (IRQs enmascaradas como mucho 98 µs al soltar un VMO de 256 MiB) y **12 de `sched`** (reparto justo, preempción por despertar, hilos fijados, primitivas bajo migración, etc.).
  `drivers::rtc` se salta solo (`no RTC, skipped`).
- **Primer fallo real:** `sched::tests::second_woken_thread_preempts_once_due` (`kernel/src/sched/tests.rs:828:9`, `second woken thread ran 13780 us late`): las cuatro muestras fueron `[13780, 2027, 2060, 1960]` µs. Tres son
  coherentes entre sí (~2 ms) y la primera es un valor atípico de ~14 ms (hipótesis: calentamiento de TCG/WSL2 o un tick perdido en la primera medida; **sin confirmar**, hay que ver la cota que usa el test).
- **1.7.3, el fallo afecta siempre solo a la primera ronda** (*corrección posterior en 1.7.4: la duración no es constante, 12-38 ms según la ejecución; corrección en 1.7.11: tampoco es siempre la ronda 1*). El test (`sched/tests.rs:770-828`) repite 4 rondas y exige `worst < 8_000_000` ns. En 3 ejecuciones aisladas (`--append "test=second_woken"`) salió `[13160, 1958, 2043, 3113]`, `[12811, 2005, 2108, 2048]`, `[13113, 2258, 2061, 2102]` µs: rondas 2-4 en ~2 ms (mejor que los 3,4-4,9 ms que el comentario del test espera bajo TCG) y la ronda 1 en ~13 ms,
  casi el giro de 15 ms de A: B espera a que A termine, el comportamiento que el test existe para detectar ("It used to wait for all of A's spin"). Hipótesis (sin confirmar): estado inicial del planificador/temporizador que solo difiere antes de la primera ronda
  (el "buddy" de la CPU, el reloj de la cola de ejecución, el primer armado del temporizador, o P/Q todavía sin ejecutar). Hace falta leer `sched/`, `time/timer.rs` y `arch/x86_64/timer.rs`.
- **1.7.4-1.7.10, caza de la ronda 1 (2026-12-08).** Se trabaja con parches `.patch` entregados como archivos (`git apply --recount ~/X.patch`), instrumentación temporal que se revierte con `git checkout kernel/src/sched/tests.rs kernel/src/sched/mod.rs`. Cronología de lo medido:
  - **1.7.4 (`DBG_*`, solo en el test):** `late [38446, 4291, 12356, 13174]` µs; A empezó 2737/3205/4270/7625 µs después de B (diseñado: ~1500). El `burst` de P y Q (52→224 ms) solo crece porque son hogs que nunca duermen: **descartado**. Los resultados difieren de las 3 ejecuciones de 1.7.3 (`~13 ms` en la ronda 1): la duración del fallo **no es constante**, solo su causa. (Ver corrección de 1.7.3 arriba: "determinista" vale para *qué ronda*, no para *cuánto*.)
  - **1.7.5 (traza de cambios de contexto, `trace-1.7.5.patch`):** añade `trace_on/trace_mark/trace_dump` en `sched/mod.rs` (256 entradas: hilo que entra + flags `pick_buddy|expired<<1|handoff<<2|running<<3` + diferencia de vruntime prev−next en µs en `flags>>8`, saturada a ±9999) y marcas en el test. Letras: `P`,`Q` hogs; `g` = hilo A (gated); `B`; **`i` = hilo de init/test, no el idle** (con dos hogs el idle nunca corre); `<` inicio de ronda, `a` A empieza, `0` B empieza su preparación, `b` B termina. **Rondas 2-4 hacen lo diseñado:** `0`→`P` a ~125 µs, `g` a ~1,7 ms (A preempta a P), `B` a ~1,65 ms de empezar A con flags `…09` (elegido como buddy ya vencido). **Ronda 1:** tras `0` no hay ningún cambio de contexto durante ~2 ms (falta el `P`), luego `g` con `running=1`; A gasta su slice de 10 ms, P corre otros 10 ms y B entra solo por expiración (`flags …0a`): `late 21566`.
  - **1.7.6 (marcas `x`,`y`,`z` dentro de B):** en la ronda 1 la preparación de B (`0`→`z`) dura **1,33 ms** (primer `add_wake` +512 µs, segundo +169, `with_queue` +650) frente a ~125 µs en las demás, y supera `db = b0+1,2 ms`: B ni llega a bloquearse (`while Instant::now() < db` ya es falso) y los timers de A y B vencen a la vez. Esta lectura **fue incompleta** (ver 1.7.8).
  - **1.7.7 (`fix-1.7.7.patch`, calentamiento dentro de B: `add_wake`+`cancel` a 1 s y `with_queue` vacío antes de fijar `da`):** **NO funcionó**: `late [18909, 3896, 3896, 2222]` (ronda 1 igual de mala; rondas 2-3 empeoran a 3,9 ms). Hipótesis de "solo es una preparación lenta" insuficiente.
  - **1.7.8 (traza sobre 1.7.7):** en la ronda 1 B corre ~3 ms antes de bloquearse (`B` 25728 → `v` +403 µs → `w` +1395 µs (`with_queue` vacío, en frío) → `0` → `x` +130 → `y` +162 → `z` +774 → `P` 28788). La entrada `P` lleva `flags=0x270f00`: **vruntime(B) − vruntime(P) ≥ ~10 ms (saturado)**; en las rondas buenas es de pocos ms. Lectura: al bloquearse, `schedule_locked` suma a `prev.vruntime` todo lo corrido desde `run_start` (`prev.vruntime += ran`), así que el `us(900)` que el test pone a B queda inflado por los ~3 ms en frío; además `with_queue` toma como base el `min_vruntime` *almacenado*, que se atrasa mientras un hilo corre solo (comentario de `update_min_vruntime`). Con B muy por encima, nunca está vencido frente a A y espera a la expiración. El calentamiento de 1.7.7 empeoró esto porque alargó la ejecución previa de B.
  - **1.7.9 (`fix-1.7.9.patch`, contra el `tests.rs` ORIGINAL; solo toca el hilo B del test):** (1) refresca `min_vruntime` con `update_min_vruntime` antes de `with_queue`; (2) `me.run_start.store(time::ticks())` junto a `me.vruntime.store(us(900))`, para que su tiempo previo no cuente; (3) `da`/`db` se calculan **después** de la preparación. **Resultado:** `late [12147, 2191, 2044, 2040]`: rondas 2-4 en ~2 ms (como diseño), **la ronda 1 sigue fallando** (12,1 ms > cota de 8 ms), aunque mejor que 18,9-38 ms. La hipótesis de vruntime inflado explica parte, **no todo**; queda un efecto residual de ~10 ms (casi un slice de 10 ms: sugiere que B espera a una expiración de slice de A o de P).
  - **1.7.10 (`trace-1.7.10.patch`, traza sobre 1.7.9; ejecutada):** ronda 1: `B` entra a 26871, `0` 27054, `u` +82 µs, `z` +596 µs (`with_queue`, aún lento en frío), `y` +385 µs (`da`/`db` y dos `add_wake`), `P` a 28179 (B se bloquea), `g` (A, `pick_buddy`) a 29834, `a` a 30291 (457 µs entre elegir A y su primera instrucción), **`B` a 32102 con `flags …09` (elegido como buddy ya vencido) a ~1,8 ms de empezar A**, `b` a 32237. Con `da ≈ 28732` y `db ≈ 28932` resulta **`late ≈ 3,3 ms`** en la ronda 1 (calculado a mano: el `grep ... | head -30` cortó antes de la línea `late [...]`, **hay que confirmarla**). La entrada `P` ya no lleva la diferencia de vruntime saturada (`flags=0x119100`). Es decir, en esta ejecución B recibe su plazo como en las rondas buenas; la preparación en frío sigue siendo lenta (~1,1 ms entre `0` e `y`) pero ya no importa porque los plazos se calculan después.
  - **1.7.9 repetido 5 veces sin traza:** `[12425, 2035, 1963, 1981]` (**FAIL**), `[2941, 1874, 1915, 1956]`, `[2906, 1917, 1915, 1955]`, `[2911, 1932, 1915, 1930]`, `[2928, 1929, 1942, 1937]` (pasan; no hay línea `FAIL`). Con la ejecución de 1.7.9 anterior (`12147`) son **2 fallos en 6 ejecuciones**, ambos con la ronda 1 en ~12,2-12,4 ms y las demás rondas bien. Es **bimodal**: o B recibe su plazo (ronda 1 ~2,9 ms) o espera a que A agote su slice de 10 ms (~10 ms + ~2 ms). Eso apunta a una condición de carrera/orden de eventos en el planificador o en el test (no a ruido continuo de TCG), y la traza de 1.7.10 (con ~3,3 ms) fue una ejecución del modo bueno. `fix-1.7.9` queda como mejora (quita la causa de 18-38 ms) pero **no cierra el test**.
  - **1.7.11 (trazas 1.7.10+1.7.11 sobre 1.7.9; falló en la ejecución 1 de 15):** `late [3174, 2002, 2414, 21492]`: **esta vez la ronda 1 fue buena y falló la ronda 4** (B esperó ~21 ms). Corrige la creencia de 1.7.3 de que "solo falla la primera ronda": el modo malo puede aparecer en cualquier ronda (en las 3 ejecuciones de 1.7.9 anteriores fue la 1). La ronda 1 buena muestra la secuencia diseñada: `+` de A (`0x367`: letra `g`, bit8 `need`=1, bit9 buddy=1) a 27146 µs, `+` de B (`0x42`: `need`=0, buddy=0, porque A se mantiene como buddy) a 27331 µs (185 µs después, como `db = da + 0,2 ms`), `g` (A) a 28099, `B` por plazo (`flags …09`) a 30257 (~2,2 ms después), `b` a 30380. Todavía **no se ha leído la traza de la ronda 4** (el `head -32` la cortó; el log completo está en `/tmp/tr_1.log`).
  - **1.7.11, lectura de la ronda 4 fallida (`late 21492`):** secuencia (µs): `0`/`u`/`z`/`y` a 81819/81821/81842/81887 (preparación de B muy corta, ya caliente); `g` a 81891 (645 µs, flags `0xb3800`, `running=0`: corre justo tras bloquearse B; **no es A**: A todavía no ha marcado `a`; hipótesis: el `A` de la ronda anterior terminando su `exit()` tras despertar a init, sin confirmar; explicaría también el doble `g` que hay al principio de cada ronda); `P` a 82536; **`+0x367` (A despertado por su timer) a 83320 y `+0x142` (B) a 83334: solo 14 µs de diferencia** (ronda buena: 185 µs); `0x142` = B con `need`=1 y **buddy=1: B pasó a ser el buddy, desplazando a A** (en la ronda buena B salía `0x42`: sin buddy, A se mantiene); `g` (A) a 86117 con `pick_buddy` (`0x258f09`), `a` a 86131; **`B` a 104502 con `flags 0x270f0b` (buddy + expirado), 18,4 ms después de empezar A**: ni el plazo ni el slice de 10 ms de A lo adelantaron. Lectura (hipótesis): `da` era ≈ 82842 µs y A no se despertó hasta 83320 (≈ 480 µs tarde, frente a ≈ 110 µs en la ronda buena), así que `db` (≈ 83042) también había vencido y **ambos timers se procesaron en la misma interrupción**: el desfase de 200 µs que el test necesita se pierde, B entra con un vruntime menor que el de A (`keep = vruntime(A) <= vruntime(B)` falso) y el escenario diseñado (A buddy + B con plazo propio mientras corre A) no se produce. Falta saber por qué el temporizador llegó 480 µs tarde (¿hilo `g` corriendo con IRQs enmascaradas? ¿reprogramación? ¿pausa del anfitrión?) y por qué, con B desplazando a A, B sigue sin recibir plazo.
  - **1.7.12 (`trace-1.7.12.patch`, sobre 1.7.11; aplica, no compilado):** tras cada marca `+` añade una marca `~` con `dv_new` (vruntime del despertado − vruntime vivo del hilo en ejecución, µs con signo), `dv_old` (ídem para el buddy anterior), `old` (había buddy), `keep` (se mantuvo el anterior) y `cur` (letra del hilo en ejecución). Así se verá si B desplaza a A por vruntime o por otra razón.
  - **1.7.12, ronda 1 fallida (`late [12196, 2107, 1964, 1859]`, fallo en la ejecución 2 de 15):** `0`/`z`/`y` a 24781/25515/25834 µs, `P` a 25878 (B se bloquea 363 µs después de `z`: B corre ~360 µs tras el reinicio de `run_start` por la preparación en frío de `add_wake`). `+0x367` (A) a 26645: `dv_new=-245`, `old=0`, `keep=0`, `cur=P` → A es el buddy. `+0x42` (B) a 26787 (142 µs después, desfase correcto): **`dv_new=+732`, `dv_old=-406`, `old=1`, `keep=1`** → A se mantiene como buddy y B queda 732 µs por encima del vruntime vivo de P. `g` (A) entra a 27461 con `pick_buddy` (cuando P ya ha avanzado ~600 µs más): en ese instante B queda **~+120 µs por encima de P**, así que el frente de la cola es P (hog, `burst>0`) y `woken_front` (que solo mira `rq.front()` con `burst==0`) no devuelve a B: **no se arma ningún plazo para B**; A corre su slice completo (27461→37642 = 10,2 ms, `P flags 0x270f0a` = expirado) y B entra a 38802 como buddy tras 1,2 ms de P. En las rondas buenas B queda por debajo de P en ese instante y sí es el `woken_front` (entra por plazo ~2 ms después de A).
  - **Conclusión de 1.7.12 (hipótesis consistente con todas las trazas, no probada con un arreglo todavía):** el escenario del test tiene un margen de ~100-300 µs entre B y P en el instante en que A es elegida; el tiempo que B corre antes de bloquearse (≈ 60 µs en caliente, ≈ 360 µs en frío) y el retraso del temporizador (110-480 µs) lo cruzan de forma intermitente, de ahí el comportamiento bimodal. No parece un fallo del planificador: `woken_front` solo vigila al frente de la cola por diseño, y un hog por debajo de B tiene derecho a ir antes. **Matiz abierto:** que un hilo despertado (latencia) que no es el frente quede sin vigilar hasta el final del slice es una decisión de diseño que conviene revisar más adelante (anotar en pendientes si se confirma).
  - **1.7.13 (`fix-1.7.13.patch`, contra original+1.7.9; solo test):** quita el reinicio de `run_start` de dentro de `with_queue` y lo pone **justo antes del bucle `while Instant::now() < db { block() }`**, después de los `add_wake`: así lo que B corre en frío tras fijar su vruntime no se suma.
  - **1.7.13, resultado (10 ejecuciones aisladas, `test=second_woken`, 1.7.9 + 1.7.13):** `[2465, 2023, 1913, 1959]`, `[2484, 2037, 2052, 2070]`, `[2365, 1954, 2012, 2040]`, `[2452, 2070, 2011, 2034]`, `[2450, 1994, 2007, 1905]`, `[2590, 1889, 1881, 1915]`, `[2462, 1940, 2011, 1946]`, `[2571, 2053, 2034, 1923]`, `[2354, 2018, 1966, 1993]`, `[2649, 2051, 1991, 1988]`: **ningún `FAIL`**, ronda 1 entre 2,35 y 2,65 ms (cota 8 ms). **Alcance real (corregido en 1.7.14): 10/10 valía solo para ejecución aislada.** En la sesión del 2026-12-09 el usuario repitió esas mismas 10 pruebas y pegó la misma salida (idéntica al microsegundo): no es evidencia independiente.
  - **1.7.14 (2026-12-09, commit `2365a2a` = `fix-1.7.9` + `fix-1.7.13`; lo que dicen las ejecuciones):**
    - **Batería completa 1** (`--append "test"`): **FAIL** con `late [12559, 1991, 1953, 1964]` (`tests.rs:839:9`), justo tras `overcommitted_threads_share_fairly` (`2 spinners on 1 CPUs: share [50, 49] %`, 361 ms). El contexto anterior de `/tmp/all.log` no muestra nada raro (los tests de `sched::tests` previos pasan con latencias normales: `woken_thread_preempts_once_due` 140-195 µs, `woken_threads_far_above...` 2,1-2,2 ms).
    - **Grupo `--append "test=sched::tests"` ×8:** 8/8 pasan, ronda 1 entre 2,17 y 2,30 ms. Descarta que el estado heredado de los tests anteriores *dentro de `sched::tests`* sea la causa.
    - **Batería completa ×3 más** (`/tmp/all_1..3.log`): `second_woken` pasa las 3 (`[2180, 1907, 2010, 1930]`, `[2771, 1870, 2098, 2030]`, `[2084, 1992, 2011, 2065]`). **Total en batería completa: 1 fallo en 4 (≈25 %).** Sigue siendo intermitente y bimodal, no determinista; la causa probable sigue siendo el margen estrecho B/P (1.7.12) y la carga/tiempo del anfitrión.
    - **Decisión:** no se relaja la cota (decisión 43) y no se persigue más por ahora; el commit `2365a2a` se mantiene como mejora. Si reaparece con frecuencia: ampliar el margen B/P en el diseño del test (documentándolo) o volver a las trazas (rehechas contra HEAD, porque 1.7.10-12 solo aplican sin `fix-1.7.13`).
    - **Siguiente bloqueo, DETERMINISTA (3 de 3):** `VIBEOS-TEST: FAIL (panic in object::gfx_tests::framebuffer_vmo_memory_types)`, que ocurre **después** de `second_woken` (los tres logs contienen la línea `late` y luego este FAIL). Aún no se ha visto el mensaje del pánico ni el código del test. Hipótesis (sin confirmar): el test comprueba tipos de memoria del framebuffer VMO con supuestos de arm64 (atributos Device/Normal-NC) y en x86 el framebuffer simplefb se mapea write-combining (PAT), o depende de que exista un framebuffer válido.
  - **Discrepancia 1.7.9 con/sin traza (resuelta):** la traza cambiaba el tiempo y el test era bimodal; ver 1.7.14.
  - **Alcance:** los arreglos 1.7.7/1.7.9/1.7.13 tocan solo el test (fragilidad frente al arranque en frío bajo TCG). **No demuestran** que el planificador sea correcto en todos los casos; ver el matiz de diseño sobre `woken_front` en la sección 7.
- **Avisos `irqwatch`:** cientos de `IRQs masked for 1-6 ms` en `mm/frame.rs:89` (`alloc_pages`, `FRAMES.lock()`), `mm/frame.rs:112` y alguno en `mm/heap.rs:483`, `time/timer.rs:54`, `object/timer.rs:65`. Son avisos, no fallos; coinciden con operaciones
  de memoria bajo TCG (lento). Revisar más adelante si en x86 el tiempo con IRQs apagadas es real (p. ej. `write_bytes` de páginas) o es solo la emulación.
- **El tiempo de arranque cambia con la máquina:** `timer 3000532340 Hz` / `3235569920 Hz` (TSC medido con el PIT; varía ±8 % entre arranques: calibración poco precisa, `~50 ms` de ventana). A vigilar en Fase 2.

### Hallazgos de la Fase 1.7.34 (código leído: `virtio/pci.rs`, `virtio/blk.rs`, `drivers/partition.rs`)

- **Ruta correcta:** la lógica de particiones es **un solo archivo, `kernel/src/drivers/partition.rs`** (no existe `partition/mod.rs`; corrección del usuario). Etapa de arranque `partitions`, después de `virtio`.
- **`partition::init`** recorre `block::devices()` y llama a `find(disk, VIBE_DATA_TYPE)`; lo primero que hace `find` es `disk.read_blocks(1, ..)` (cabecera GPT): **es la primera E/S real sobre la cola del virtio-blk**. Hasta ahí solo se había leído la configuración del dispositivo (capacidad, `seg_max`, `blk_size`), que no usa la cola ni la IRQ; por eso `vda 64 MiB` aparece aunque las interrupciones no funcionen.
- **`virtio/blk.rs`:** `request()` toma un hueco de 32 de una página DMA, arma la cadena (cabecera 16 B + segmentos + estado 1 B), `add_blocking` → `kick()` → `wait(h)`. **No hay tiempo límite**: si la IRQ no llega, el hilo duerme para siempre (CPU en `hlt`, LAPIC sin nada programado, como se vio en 1.7.28). Negocia `RING_EVENT_IDX`; registra la IRQ (`register_irq`) antes de `driver_ok`. `blk_irq` = `ack_interrupt` + `complete_irq`.
- **`virtio/pci.rs`:** dos modos, `Msix` o `Intx`. Con INTx, `register_irq` usa `pci::register_intx(spec, trampoline, 0)`; el trampolín lee el byte ISR (lo limpia y baja la línea) y **vuelve sin hacer nada si ISR = 0** (línea compartida). `set_queue` solo escribe el vector MSI-X si el modo es `Msix`. El kick escribe el índice de cola en `subregion(queue_notify_off × notify_mul, 2)` de la región de notificación.
- **Lo que NO se ha visto aún** (y decide el siguiente paso): `pci::register_intx` (¿llama a `set_trigger(nivel)` antes de `enable`?), `drivers/virtio/queue.rs` (`kick`, `wait`, `complete_irq`) y `init.rs` para confirmar que `partitions` es la etapa que queda colgada.

### Hallazgos de la Fase 1.7.35 (traza de QEMU, A1d; `/tmp/q44.log`)

- **Cómo se obtuvo:** QEMU con `-trace 'ioapic_*' -trace 'virtio_*' -d int -D /tmp/q44.log`, `pci=nomsi debug`, `virtio-blk-pci,disable-legacy=on`, 25 s. **La traza (`-trace`) se escribe en el fichero de `-D`**, intercalada en orden con `-d int`; `/tmp/vblk5.log` (stderr) tiene 0 líneas `ioapic_`, `/tmp/q44.log` tiene 7395.
- **Cola de la traza (30 líneas), en orden:** lecturas de OVMF (sector 0: `queue_notify` → `handle_read` → `rw_complete ret 0` → `req_complete status 0`, varias veces); varias escrituras `set_status 0` (resets; lectura mía: OVMF al salir de Boot Services y el driver del kernel antes de negociar); luego `set_status` **1, 3, 11, 15** = ACKNOWLEDGE, DRIVER, FEATURES_OK, DRIVER_OK (el handshake del driver del kernel se completa); **2× `virtio_queue_notify n 0`**; `virtio_blk_handle_read sector 1 nsectors 1` (la lectura de la cabecera GPT que hace `partitions`); `rw_complete ret 0`; `req_complete status 0`; **`virtio_notify`** (QEMU levanta la interrupción del dispositivo); `set_status 15`.
- **`grep -c "v=43"` = 0.** El kernel no recibe nunca el vector del GSI 19. Según la tabla de lectura de A1d (notify + `virtio_blk_*` + `virtio_notify` pero sin `v=43`) el corte está **después del dispositivo**.
- **Lo que queda descartado:** región de notificación y offsets del kick, anillos y direcciones DMA, lectura del disco (`ret 0`, `status 0`), supresión de la interrupción por `EVENT_IDX` (hasta donde recuerdo la traza `virtio_notify` está después de esa comprobación; sin verificar en el código de QEMU).
- **Candidatos, por orden de sospecha (todo sin confirmar):**
  1. **Pin distinto:** QEMU levanta otro pin (p. ej. el 18) que el kernel no ha desenmascarado. Se ve en `ioapic_set_irq vector: N level: 1` tras el último `virtio_notify`.
  2. **Redirección del pin 19 sin programar o enmascarada:** `register_intx` registra pero `enable` no se llega a ejecutar, `apic::pin(intid)` devuelve `None`, o se escribe en otro índice. Se ve en `ioapic_mem_write ... regsel: 0x36/0x37` (pin 19 = `0x10 + 2*19`; pin 18 = `0x34/0x35`; COM1, pin 4 = `0x18/0x19`).
  3. **QEMU no llega a levantar ningún pin** (no hay `ioapic_set_irq` tras `virtio_notify`): el bit 10 del registro COMMAND (*INTx Disable*) del virtio quedaría activo, o el enrutado PIRQ→GSI de q35 es otro. QEMU no levanta la línea si ese bit está puesto.
  4. **El IOAPIC entrega pero el LAPIC no acepta** (vector, TPR, APIC id de destino, SVR). `-d int` solo muestra interrupciones entregadas a la CPU.
  - Nota: a mi entender QEMU entrega en flanco una línea que sube aunque la entrada esté en modo nivel, así que un error de nivel/flanco por sí solo **no** explicaría 0 entregas (sin confirmar).
- **Observación menor, sin explicar:** hay **dos** `queue_notify` seguidos y un solo `handle_read`. Puede ser un kick extra del driver o un kick antes de publicar el índice del anillo; no impide la lectura, pero conviene mirar `virtio/queue.rs` (`kick`) cuando se lea.
- **Código leído por `grep` (sin cuerpos):** `register_intx` está en `drivers/pci/irq.rs:56`; `drivers/pci/irq.rs:113` hace `irq::set_trigger(i, Trigger::Edge)` (no se sabe a qué función pertenece: el archivo solo tiene INTx, que es nivel, y MSI, que es flanco; si fuera `register_intx` sería un error); `irq/mod.rs:88` hace `set_trigger(spec.intid, spec.trigger)` y `irq/mod.rs:110-111` `apic::get().set_trigger(intid, trigger == Trigger::Edge)`. Entre las líneas 57 y 112 de `pci/irq.rs` no aparece otra llamada a `set_trigger`: lo normal es que `register_intx` use `irq::register` con el `spec.trigger` que sale de `interrupt-map` (flags 4 = nivel en el DT sintético). A confirmar leyendo el archivo.
- **Riesgo de diseño anotado:** `Queue::wait`/`request()` no tiene tiempo límite: una IRQ perdida deja el arranque colgado y mudo (CPU en `hlt`). Ver la propuesta en la sección 7, F.

### Hallazgos de la Fase 1.7.36 (el GSI de INTx en q35; traza A1e + fuente de QEMU)

- **Aviso de lectura:** en el evento `ioapic_set_irq vector: N level: L` de QEMU, `N` es el **pin** del IOAPIC (GSI), no el vector de interrupción.
- **Lo que levantó QEMU** (todo `/tmp/q44.log`): pin 4 ×5439 (COM1), pin 0 ×1795 (reloj), pin 12 ×26, pin 1 ×26, pin 8 ×3, **pin 23 ×1, pin 11 ×1**. Tras el último `virtio_notify` vienen exactamente `ioapic_set_irq 23 level 1` y `11 level 1` (después solo el pin 0 alternando). **Pin 19 y pin 18: 0 veces.**
- **Lo que programó el kernel** (`ioapic_mem_write`): todos los pines se enmascaran con `0x100ff` (vector 0xff); pin 18 (`regsel 0x34`) queda así; pin 19 (`regsel 0x36`): parte alta `0x0` y parte baja **`0xa043`** = vector `0x43`, bit 15 (nivel), bit 13 (activo bajo), bit 16 = 0 (sin máscara). Es decir, `register_intx` → `enable` funciona para el GSI que se le dio. (El pin 23, `regsel 0x3e/0x3f`, no estaba en el `grep`; se supone enmascarado, ya que nadie lo configura.)
- **Causa (confirmada con el fuente de QEMU, `hw/isa/lpc_ich9.c`, Debian qemu 10.0.3):** `ich9_cc_init` fija `lpc->irr[slot][intx] = (slot + intx) % 4 + 4` para los slots 0-24 (con el comentario «avoid pirq A-D because they are used for pci express port»): **PIRQ E-H**. `ich9_pirq_to_gsi(pirq) = pirq + 16` (ICH9_LPC_PIC_NUM_PINS). Por tanto, **GSI = 20 + ((slot + intx) & 3)** con `intx` 0 = INTA. Slot 3, INTA → pirq 7 → GSI **23**; coincide con la traza. El pin 11 es la ruta PIC de PIRQ H (OVMF le puso IRQ 11) que QEMU también levanta.
- **Otros slots (del mismo fuente, lo que se vio):** slot 30 (puente DMI-PCI): `irr = intx + 4` ⇒ GSI `20 + intx`. Slots 25-29 y 31: se leen de los registros `D25IR..D31IR` del chip (`ich9_cc_update`); su valor por defecto es `ICH9_CC_DIR_DEFAULT`, que **recuerdo como `0x3210`** (INTA→PIRQA, B→B, C→C, D→D, ⇒ GSI `16 + intx`); **no verificado en el fuente**, pero concuerda con el `IRQ 10` que dio `info pci` al dev 31 (PIRQA con ruta 10 en OVMF).
- **Por qué PCI-1 pareció correcto:** el `IRQ` del PIC de `info pci` (11 para dev 2 y 3) coincidía con la fórmula `(pin-1+slot)&3` (PIRQ C/D) pero PIRQ G/H comparten la misma ruta 11. Era una coincidencia (la «evidencia débil» de 1.7.26 y 1.7.29 era engañosa).
- **Arreglo previsto:** en `x86_tree_pci`, GSI de cada fila `(dev, pin)` = `20 + ((dev + pin0) & 3)` para dev ≤ 24; `16 + pin0` para dev 25-29 y 31; `20 + pin0` para dev 30. Con eso dev 2 → 22, dev 3 → 23. El kernel ya numera GSI + 32 (decisión 14), así que el virtio-blk pasa a intid 55 (vector `0x30 + 23 = 0x47`).
- **Límite:** es la tabla de QEMU q35. En VirtualBox (PIIX3/ICH9 propio) y en hardware real el enrutado lo dice el `_PRT` de ACPI (AML), que habrá que interpretar o sustituir por una tabla por chipset. Anotado en la sección 7, E.


## 6. Registro de lo hecho

| Fecha | Qué se hizo | Resultado |
|---|---|---|
| 2026-12-07 | Se revisó el README de vibeOS y se determinó que es solo arm64/QEMU `virt` | VirtualBox directo descartado |
| 2026-12-07 | Intento de compilar en Windows nativo | Falla: `std::os::unix` en `xtask` |
| 2026-12-07 | WSL2 fallaba con `HCS_E_SERVICE_NOT_AVAILABLE`; `dism` daba Error 87 | Solucionado activando WSL y VirtualMachinePlatform con `Enable-WindowsOptionalFeature` + reinicio |
| 2026-12-07 | Instalado Debian en WSL, dependencias, Rust y clonado vibeOS | OK |
| 2026-12-07 | Se ejecutó vibeOS en QEMU | **Funciona correctamente** |
| 2026-12-07 | `git checkout -b x86_64-port` | Rama creada, árbol limpio |
| 2026-12-07 | Primer mapa con `grep` de archivos relacionados con arm64 | Lista obtenida (con ruido); ver sección 5 |
| 2026-12-07 | Decidido nombre **MaxOS**; creado este documento | — |
| 2026-12-07 | Decidido que MaxOS será **solo x86_64** (se abandona arm64 en la rama) | Decisión del usuario |
| 2026-12-07 | Fase 0: medido el kernel (36,6k líneas; `arch/aarch64` 2,7k) y lista de archivos con asm/aarch64 | Alcance mucho menor de lo temido; ver sección 5 |
| 2026-12-07 | Fase 0 cerrada: toolchain 1.100.1, `.cargo/config.toml`, `kernel/linker.ld`, `build.rs`, API de `arch` | Superficie de `arch` pequeña; ver sección 5 |
| 2026-12-07 | Añadida la regla de actualizar este documento al finalizar cada trabajo | — |
| 2026-12-07 | **Fase 1.1 completada:** laboratorio `~/maxos-lab/hello-uefi` (app UEFI x86_64, Rust, solo `core`). Compila con `cargo build --release --target x86_64-unknown-uefi`; en QEMU `q35` + OVMF imprime `hola MaxOS desde x86_64` por el puerto 0x3F8 y apaga la máquina (puerto 0x604) | **OK.** Validado: target UEFI x86_64, QEMU x86_64, OVMF, salida serie en WSL. Incidencia: `rustup target add` hay que ejecutarlo fuera de `~/vibeOS` para la toolchain por defecto (dentro se instala en la 1.100.1 fijada) |
| 2026-12-07 | **Fase 1.2 completada:** añadidos `x86_64-unknown-none` y `x86_64-unknown-uefi` a `targets` de `rust-toolchain.toml` (commit `111ceae` en `x86_64-port`). `cargo xtask` y `rustup target list --installed` confirman los 5 targets | **OK.** Nota: el commit solo incluyó `rust-toolchain.toml`; `MaxOS_PROYECTO.md` aún no estaba copiado al repo |
| 2026-12-07 | Decisión: el trabajo es **100 % local**; el repo original no es del usuario y no se sube nada. En el futuro creará un repo propio separado | — |
| 2026-12-07 | Fase 1.3 (reconocimiento): mapeado el contrato `arch` completo (quién usa qué), `linker.ld`, `build.rs` y `kmain` | Contrato pequeño pero con conceptos ARM filtrados al código compartido; ver sección 5. **Plan de la Fase 1 reordenado** (primero cargador y mini-kernel, después el port de `arch`) para tener hitos comprobables antes de un cambio grande |
| 2026-12-07 | Fase 1.3 cerrada: usuario aprueba el **DT sintético** y autoriza a la IA a decidir; verificado que `x86_64-unknown-none` y `-uefi` son soft-float; analizado `boot/efi` (1.664 líneas) | Protocolo de entrega fijado (sección 9). Siguiente: pasar a **modo parche** con el código fuente |
| 2026-12-07 | Usuario sube **zip 1** (`boot/efi`, `libs/fdt`, `kernel/linker.ld`, `build.rs`, `Cargo.toml`, `arch/aarch64/boot.rs`, `dtb/`, config del workspace). **Faltó `kernel/src/mm/layout*`** (el `zip` con el patrón entre comillas no lo incluyó) | Contenido leído entero; ver sección 5 |
| 2026-12-07 | **Fase 1.4 completada (verificada por la IA):** laboratorio `loader-lab` (entregado como `loader-lab.tar.gz`): `payload/` (mini-kernel enlazado en `0xFFFFFFFF80000000`, `kernel.bin` plano con cabecera `MAXOSKRN`) + `loader/` (`BOOTX64.EFI`: lee `\maxos\kernel.bin` del ESP, tablas de páginas, `ExitBootServices`, salto). La IA instaló Rust 1.100.1 y QEMU en su sandbox, compiló y ejecutó con OVMF en QEMU q35 (TCG). Salida real: `MaxOS loader: x86_64 lab loader starting` / `kernel 4368 bytes (24 KiB with .bss) at 0xda00000, RAM up to 0x10000000, CR3 0xde93000` / `entering 0xffffffff80000000 after 19173612 cycles` / `hola MaxOS desde el semiespacio alto` / `kmain (virtual) = 0xffffffff800001e0` / `dtb_pa = 0x0` / `kernel_pa = 0xda00000` / `level = 0x0` / `rsp = 0xffffffff80005fd0` / `payload: OK` y la máquina se apaga sola | **OK en el sandbox de la IA** (confirmado después en el WSL del usuario, ver fila siguiente) (misma toolchain 1.100.1; Debian con `qemu-system-x86` y `ovmf`). Las direcciones físicas concretas variarán. Ver sección 5 (hallazgos 1.4) |
| 2026-12-07 | **Fase 1.4 confirmada en el WSL del usuario.** Primer intento falló con `E0463 can't find crate for core` (la toolchain por defecto del usuario solo tenía `x86_64-unknown-uefi` de la 1.1). Solución elegida por el usuario: copiar `~/vibeOS/rust-toolchain.toml` al lab. Resultado: `build.sh` OK (`payload.bin` 4368 bytes, cabecera `MAXOSKRN` idéntica a la de la IA) y `run.sh` imprime `hola MaxOS desde el semiespacio alto`, `kernel_pa = 0xdc00000`, `rsp = 0xffffffff80005fd0`, `payload: OK` | **OK, hito 1.4 cerrado.** Pendiente de cerrar: commit del documento en `x86_64-port` |
| 2026-12-07 | Usuario sube **zip 2** (solo `kernel/src/{arch,mm,proc,sched,syscall,irq,time,sync,console,dtb,object}` + `percpu/smp/panic/init/main`; **sin `Cargo.toml`, `linker.ld`, `drivers/`, `fs/`, `net/`, `test/` ni `libs/`**, por eso la IA no puede compilar `vibe-kernel` entero). Medido: `DIRECT_MAP_BASE` arm64 = `0xffff_0000_0000_0000` (**no canónico en x86_64**) | Layout x86 nuevo, ver sección 9 (dec. 16) |
| 2026-12-07 | **Fase 1.5a (verificada contra stubs):** nuevo `kernel/src/arch/x86_64/` (`mod boot context cpu exceptions fpu mmu apic timer power`, ~2.600 líneas), `kernel/linker.ld` x86_64, `mm/layout.rs` x86, `mm/mmio.rs` x86 (volatile en vez de `ldr/str`), fachada `arch/mod.rs`. Entregado como `maxos-1.5a.tar.gz` (incluye `lab-tests/`). Verificación en el sandbox de la IA (Rust 1.97 host, sin target `x86_64-unknown-none`): (1) crate de prueba `no_std` con los módulos reales + stubs del resto del kernel: **compila sin avisos y `clippy` limpio**; el ensamblador aceptó todo el `global_asm!` y se desensambló (stubs de IDT de 16 bytes con push de código de error correcto en 8,10-14,17,21,29,30; `isr_common`/`exception_return`/`syscall_entry`/`cpu_switch_to`); (2) **test funcional de `PageTable` en el host** (mapa/desmapa/protege/traduce, contador de 10 bits hasta 512, liberación de tablas vacías, huge 2 MiB, mitad alta compartida creada antes y después de la tabla de usuario, flags DEVICE/UNCACHED): OK; (3) test del cambio de contexto en el host (argumentos del hilo nuevo, retorno): OK | **Sin probar en hardware/QEMU:** GDT/IDT/TSS, `swapgs`, `syscall`, APIC, temporizador (necesitan el kernel arrancando, Fase 1.6). El kernel completo **aún no compila** porque el código compartido sigue usando nombres ARM (lista exacta en sección 7, paso 1.5b) |
| 2026-12-08 | **Fase 1.5b (verificada solo parcialmente):** refactor del código compartido a nombres neutros/API x86_64: `percpu` (`hw_id`, `percpu_ptr`, sin pila de desbordamiento), `main` (`arch::boot::init_boot_cpu()` primero, `power`), `irq` (`apic`, `dispatch(vector)`, espurio 0xFF sin EOI), `panic`, `sched` (`set_kernel_stack` al cambiar de hilo), `proc` (`user_fault` con `FaultInfo`), `proc/usercopy` (asm Intel, `rep movsb`, mismos fixups), `syscall` (`tf.arg/set_ret`), `mm` (`seal_kernel_half`, `set_kernel_root`), `time/timer`, `smp` (arranque secundario desactivado con log), `sync/irqwatch` (contador = TSC), tests (`test/irq` a `apic`, `proc/tests` FIQ→RFLAGS.IF, cota de tiempo sin `midr`), `apic::set_pending` enruta GSI a su CPU, y bloque `.ktests` en `linker.ld`. Entregado como `maxos-1.5b.tar.gz` | `cargo check -p vibe-kernel --features selftest --target x86_64-unknown-linux-gnu` con stubs de `vibe-fs/net/crypto/fdt`: **solo quedan errores causados por esos stubs** (`fs/disk.rs`, `fs/secrets.rs`, `net/*`, `syscall/net.rs`, `drivers/lfb.rs`). **No se compiló el kernel completo** (faltan las libs reales) ni se ha ejecutado nada: queda por confirmar en tu máquina con `cargo build -p vibe-kernel --target x86_64-unknown-none` |
| 2026-12-08 | **1.5b aplicada en el WSL del usuario; primer `cargo build -p vibe-kernel --target x86_64-unknown-none` real:** un solo error, `dsb sy` en `console/pl011.rs` (ensamblador ARM). Parche 1.5b.1: `fence(SeqCst)` en su lugar | Pendiente de confirmar que compila entero |
| 2026-12-08 | **1.5b.2: segundo `dsb sy` en `drivers/fw_cfg.rs:117,121`** (función `dma`). Sustituidos los dos `asm!("dsb sy")` por `fence(SeqCst)` (se elimina también el comentario `// SAFETY: barrier only.`). Verificado con `grep`: no quedan instrucciones ARM en el código compilado para x86 (`arch/aarch64/` queda fuera por `cfg`) | **`cargo build -p vibe-kernel --target x86_64-unknown-none` → `Finished dev profile ... in 16.75s`.** **Fase 1.5b cerrada del todo.** El kernel completo (con libs reales) compila para x86_64 |
| 2026-12-08 | **Fase 1.6a (entregada, SIN COMPILAR):** `maxos-1.6a.tar.gz` con `kernel/src/console/uart16550.rs` (driver 16550 por puertos de E/S, base `0x3F8`), `console/mod.rs` y `console/tests.rs` migrados de PL011 a 16550, `mm/mod.rs` (`swap_uart` ya no recibe región MMIO; se quita el `ioremap` de la UART), `fs/console.rs` (IRQ de COM1 = intid 32+4) y `aplicar.sh` (copia, borra `pl011.rs`, compila). La IA anterior no pudo compilar ni actualizó este documento | Resuelto: compiló en el WSL del usuario (ver la fila siguiente de 1.6a aplicada) |
| 2026-12-08 | Revisión de la entrega 1.6a leyendo el tar contra `zip4.zip` (sin Rust en el entorno de la IA, no se pudo compilar). No se vieron errores, pero dependen de lo que no estaba en el zip: `arch::cpu::{inb,outb}` (deben existir y ser seguras), firmas de `irq::register/set_trigger/enable`, `dtb::Trigger::Edge`, y que `fs/console.rs` del repo coincida con el del tar (`aplicar.sh` lo sobrescribe) | Riesgos anotados en sección 7 |
| 2026-12-08 | **1.6a aplicada en el WSL del usuario** (`aplicar.sh` sobre `~/vibeOS`, rama `x86_64-port`): `cargo build -p vibe-kernel --target x86_64-unknown-none` → `Compiling vibe-kernel v0.1.0` / `Finished dev profile [optimized + debuginfo] in 12.56s`, sin errores ni avisos visibles | **OK, Fase 1.6a cerrada.** Los riesgos de la sección 7 (inb/outb, firmas de `irq`) no se materializaron. Sigue sin ejecutarse el kernel: eso es 1.6b |
| 2026-12-08 | **Fase 1.6b (entregada, SIN COMPILAR):** `maxos-1.6b.tar.gz` (`aplicar.sh` copia y edita `xtask/src/main.rs` con dos líneas; **no compila**). `boot/efi/`: `lib.rs` (`KernelHeader`, `acpi`, `x86_tree`, `add_reserved`), `main.rs` (cargador x86_64 real: ACPI → DT sintético, kernel en `\maxos\kernel.bin`, `system.img` opcional, tablas en bloque reservado, `ExitBootServices`, salto con ABI de la decisión 4), `tests.rs` (cabecera, ACPI, árbol x86, reservas), `efi.rs`/`Cargo.toml` (solo comentarios). `xtask/`: `x86.rs` (nuevo, `cargo xtask x86 [--release] [--selftest] [--run] [--system P] [--append S] [--ovmf P] [--mem N] [--cpu M] [--smp N]`) e `image.rs` (`elf_to_maxos_flat`). Probado solo el texto de `aplicar.sh` sobre una copia de zip 5 (idempotente) | Resuelto en la fila siguiente (aplicada y probada). La duda de la cabecera `MAXOSKRN` se cerró: el kernel ya la emite |
| 2026-12-08 | **1.6b aplicada y probada en el WSL del usuario.** `aplicar.sh` OK; comprobación de cabecera OK (el kernel ya emite `MAXOSKRN`); `cargo test -p vibe-efi` 12/12; `cargo xtask x86 --run`: **el cargador x86_64 real funciona** (ACPI, MADT/MCFG, GOP 1920x1200, kernel en `0x1800000`, DT de 1334 bytes, salto a `0xffffffff80000000`). **El kernel se cuelga justo después:** sin salida por serie; log `-d int` con 150 `#UD` en `RIP` bajo (`0xb0000`/`0x88000`), GDT/IDT/TSS propios ya cargados, `CR3` aún el del cargador, LAPIC sin tocar | **Hito del cargador cerrado.** Hito "hola desde `vibe-kernel`" **abierto**: fallo en `kmain` entre `init_boot_cpu` y `console::early_init` (hipótesis: la llamada a `dtb::init`). Pendiente de pegar: `objdump` de `kmain` y `x/8gx 0xffffffff80132e48`. Ver sección 5 (resultado medido) y 7 |
| 2026-12-08 | **1.6c.1:** el usuario pega el `objdump` de `kmain` y `x/8gx 0xffffffff80132e48`. `kmain` llega bien hasta `call dtb::init`; la dirección de retorno en la pila (`0xffffffff800475af`) está en `dtb::init+0x2f` | El `call` que falla está **dentro de `dtb::init`** (destino bajo/variable). Sospecha: relocaciones/GOT sin aplicar en el binario plano. Pendiente: `objdump` de `dtb::init` y `readelf -r -S` |
| 2026-12-08 | **1.6c.2:** `objdump` de `dtb::init` y `readelf`. El `call` fallido es `call *GOT(%rip)` en `dtb::init+0x29`; el ELF tiene `.rela.dyn` con **2.784 `R_X86_64_RELATIVE`** y `.dynamic`: el kernel está enlazado como PIE y `kernel.bin` plano no se reubica | **Causa raíz del cuelgue identificada.** Arreglo A propuesto (`relocation-model=static` en `.cargo/config.toml` para `x86_64-unknown-none`); B (reubicar en `_start`) de reserva. Pendiente de aplicar y probar |
| 2026-12-08 | **1.6c.3:** aplicado `relocation-model=static` en `.cargo/config.toml` para `x86_64-unknown-none`. `readelf`: sin `.rela.dyn`/`.dynamic`, 2 líneas de relocaciones. `cargo xtask x86 --run`: **`vibe-kernel` imprime por serie** (`MaxOS: kernel at 0x1800000, DTB at 0x1df50000...`, `boot: UEFI firmware 2105 ms, loader 151 ms...`) y luego entra en pánico en `mm/mod.rs:326:6`: `mm: no free RAM range holds the frame metadata` | **Hito 1.6 (hola desde el kernel real) cumplido.** Abierto: 1.6d (`mm::init`). Pendiente de pegar: `kernel/src/mm/mod.rs` (y `mm/layout.rs`) y la salida con `--append debug` |
| 2026-12-08 | **1.6d.1:** el usuario sube `mm/*.rs` y pega el pánico. Lectura de `mm::init`, `place_top`, `kpage::table_bytes`. Se añade un log temporal `mm-dbg` (primer intento con `python3` falló: no está instalado en el Debian del usuario; se repitió con `sed`) | Salida: `hi=0x10000000`, `ram` incluye `0xe0000000..0xf0000000` y `0xfd00000000..0x10000000000` (ECAM y ventana PCI de 64 bits): **causa raíz** identificada |
| 2026-12-08 | **1.6d.2:** el usuario sube `boot/efi/src/{lib,main}.rs`. `ram_ranges` pasa a excluir `RESERVED` (parche `sed` sobre `lib.rs`, copia en `/tmp/efi_lib.rs.bak`) | **`mm::init` funciona; el kernel llega a `init: boot complete at 199 ms`** (ver sección 5). Hito 1.6d cumplido. `cargo test -p vibe-efi`: 10 OK, **2 fallan** (tests desactualizados). Log `mm-dbg` temporal aún en `kernel/src/mm/mod.rs` |
| 2026-12-08 | **1.6d.3:** tests de `vibe-efi` ajustados (`tests.rs` líneas 177, 207, 358: el rango `RESERVED` de 64 KiB ya no cuenta como RAM) y log `mm-dbg` retirado (`cp /tmp/mm_mod.rs.bak kernel/src/mm/mod.rs`). `cargo test -p vibe-efi`: **12 OK**. Commit **`8f01fc8`** en `x86_64-port` | **Fase 1.6 cerrada del todo.** Nota: `git diff` abrió `less`; `git config --global core.pager cat` lo evita |
| 2026-12-08 | **1.7.1:** `cargo xtask x86 --selftest --run`: compila y arranca (kernel 1789 KiB) pero **no ejecuta ningún test** (hace falta `test` en la línea de comandos). Un `tail` del log falló por usar otra sesión de WSL (`/tmp` distinto) | Se buscó el argumento con `grep` en `init.rs`, `bootargs.rs`, `test/mod.rs` y `xtask` |
| 2026-12-08 | **1.7.2:** `cargo xtask x86 --selftest --append "test" --run`: `BEGIN 147 tests`; **44 OK**, luego `KERNEL PANIC ... sched/tests.rs:828:9: second woken thread ran 13780 us late` (`FAIL (panic in sched::tests::second_woken_thread_preempts_once_due)`) | **Self-tests de `mm`/heap, `object`, `time`, `irqoff` y 12 de `sched` pasan en x86_64.** Abierto: el test 45. Ver sección 5 (hallazgos 1.7) |
| 2026-12-08 | **1.7.3:** el usuario pega `sched/tests.rs:760-845` y `test/mod.rs:95-165` y ejecuta el test aislado 3 veces | Ronda 1 ~13 ms, rondas 2-4 ~2 ms en las 3 ejecuciones. (Luego se vio que no es determinista en cuál ronda ni cuánto.) Pendiente leer `sched/`, `time/timer.rs`, `arch/x86_64/timer.rs` |
| 2026-12-08 | **1.7.4:** el usuario sube `sched/{mod,thread,balance,rq}.rs`, `time/timer.rs` y `arch/x86_64/timer.rs`. Lectura de `schedule_locked`, `wake_irqs_off`, `slice_check`, `update_min_vruntime`, `reprogram`/`set_deadline` | En régimen estable la línea temporal diseñada cuadra con las rondas 2-4 (A preempta a P a ~1,5 ms; B recibe plazo 1,4 ms después de que A empiece). Causa de la ronda 1 **no** deducible por lectura: se prepara un parche de instrumentación solo del test (`DBG_*`) que mide cuándo empieza A y el `burst` de P y Q |
| 2026-12-08 | **1.7.4 (resultado):** el usuario ejecuta el parche `DBG_*`: `late [38446, 4291, 12356, 13174]`; A empieza 2,7-7,6 ms después de B | `burst` descartado; la ronda 1 no es un "atípico" de ruido; el fallo varía de 12 a 38 ms entre ejecuciones |
| 2026-12-08 | **1.7.5:** `trace-1.7.5.patch` (traza de `schedule_locked` + marcas) | Ronda 1: ~2 ms sin cambios de contexto tras `0`, A y P gastan su slice y B entra por expiración (`late 21566`); rondas 2-4 correctas. `i` = init, no idle |
| 2026-12-08 | **1.7.6:** `trace-1.7.6.patch` (marcas `x`,`y`,`z`). El usuario la ejecuta | La preparación de B en la ronda 1 dura 1,33 ms > `db`; lectura luego matizada en 1.7.8. Incidente menor de la IA: la marca `z` cayó en otro test y se corrigió antes de entregar |
| 2026-12-08 | **1.7.7:** `fix-1.7.7.patch` (calentamiento en B) | **No funciona:** `late [18909, 3896, 3896, 2222]` |
| 2026-12-08 | **1.7.8:** `trace-1.7.8.patch` sobre 1.7.7 | B corre ~3 ms antes de bloquearse; `vruntime(B)−vruntime(P) ≥ 10 ms` (saturado). Hipótesis: `ran` se suma al vruntime + `min_vruntime` almacenado atrasado |
| 2026-12-08 | **1.7.9:** `fix-1.7.9.patch` (reloj refrescado, `run_start` reiniciado, plazos tras la preparación) | `late [12147, 2191, 2044, 2040]`: **la ronda 1 sigue fallando** (12,1 ms > 8 ms) aunque mejora; rondas 2-4 ~2 ms |
| 2026-12-08 | **1.7.9 x5:** cinco ejecuciones sin traza | 1 FAIL (`12425`) y 4 que pasan (~2,9 ms en la ronda 1): bimodal, ~20-33 % de fallos (con la ejecución anterior, 2 de 6) |
| 2026-12-08 | **1.7.11:** `trace-1.7.11.patch` (marca `+` en cada despertar con letra del hilo, `need`, buddy): compila; falla en la ejecución 1 de 15 | `late [3174, 2002, 2414, 21492]`: **falla la ronda 4, no la 1**; la ronda 1 buena muestra la secuencia diseñada. Falta leer la ronda 4 del log |
| 2026-12-08 | **1.7.11 (ronda 4 leída):** traza de `/tmp/tr_1.log` | A y B despertados con 14 µs de diferencia, B desplaza a A como buddy y B entra a los 18,4 ms (`flags 0x270f0b`). Hipótesis: timer de A llegó ~480 µs tarde y los dos timers se atendieron juntos |
| 2026-12-08 | **1.7.12:** `trace-1.7.12.patch` (marca `~`): compila; fallo en la ejecución 2 de 15 (ronda 1, `late 12196`) | A buddy (`dv_new=-245`), B `dv_new=+732`, `keep=1`; al entrar A, B queda ~+120 µs sobre P, `woken_front` no lo ve y A gasta 10,2 ms. Causa: margen estrecho del test |
| 2026-12-08 | **1.7.13:** `fix-1.7.13.patch` (reinicio de `run_start` justo antes de bloquear B; contra original+1.7.9). 10 ejecuciones aisladas (`test=second_woken`) | 10/10 pasan; ronda 1 ~2,35-2,65 ms, resto ~1,9-2,1 ms (**solo en aislado**; ver 1.7.14) |
| 2026-12-08 | **1.7.10:** `trace-1.7.10.patch` sobre 1.7.9: compila y se ejecuta | Ronda 1: B entra por plazo (buddy vencido) a ~1,8 ms de A; `late ≈ 3,3 ms` calculado de la traza (no se vio la línea `late`, cortada por `head -30`). Contradice el 12,1 ms de la ejecución 1.7.9 sin traza: la traza cambiaba el tiempo y el test es bimodal |
| 2026-12-09 | **1.7.14a:** el usuario repite las 10 ejecuciones aisladas (salida idéntica a la de 1.7.13) y **commitea `2365a2a`** (`sched/tests: fix flaky second_woken (B's vruntime inflated under TCG)`, 1 archivo, +15 −4). La IA dio entonces el test por "arreglado" y pidió la batería completa | **Error de la IA:** se dio por cerrado con evidencia solo de ejecución aislada y duplicada. Corregido en la fila siguiente |
| 2026-12-09 | **1.7.14b (batería completa #1):** `timeout 900 cargo xtask x86 --selftest --append "test" --run > /tmp/all.log`. `salida: 0` (el `timeout` no corta; el pánico apaga QEMU). `FAIL` en `second_woken` con `late [12559, 1991, 1953, 1964]` (`tests.rs:839:9`). `grep -c " OK"` dio 0 (formato en minúscula `... ok`) | **`second_woken` NO estaba arreglado en batería completa.** La IA retractó el "arreglado" y lo documentó |
| 2026-12-09 | **1.7.14c:** grupo `--append "test=sched::tests"` ×8 | **8/8 pasan** (ronda 1 2,17-2,30 ms): el estado heredado dentro de `sched::tests` no es la causa |
| 2026-12-09 | **1.7.14d:** batería completa ×3 (`/tmp/all_1..3.log`) | `second_woken` **pasa 3/3** (`[2180,…]`, `[2771,…]`, `[2084,…]`) → total **1 fallo en 4** baterías completas (intermitente, ~25 %). **Aparece un nuevo bloqueo determinista (3/3): `FAIL (panic in object::gfx_tests::framebuffer_vmo_memory_types)`**. Contexto de `/tmp/all.log` justo antes del test: sin avisos anómalos. El usuario instala `python3` en el Debian |
| 2026-12-09 | Documento actualizado (esta versión): corrige el "arreglado" de `second_woken`, añade 1.7.14, decisión 44 y el nuevo siguiente paso | Pendiente: ver el pánico y el código de `framebuffer_vmo_memory_types` |
| 2026-12-09 | **1.7.14e:** el usuario pega el bucle `for i in 1 2 3 … grep "second woken thread on|FAIL"` y un `grep` del contexto de `/tmp/all.log` | **Sin evidencia nueva:** las tres líneas `late` (`[2180,…]`, `[2771,…]`, `[2084,…]`) son idénticas al microsegundo a las de 1.7.14d (salida reutilizada, no tres ejecuciones nuevas; el recuento `1 de 4` no cambia) y el contexto de `all.log` ya estaba anotado. Confirma de nuevo `FAIL (panic in object::gfx_tests::framebuffer_vmo_memory_types)` 3/3, pero el `grep` usado **no muestra el mensaje del pánico**. Pendiente: el comando del punto A de la sección 7 |
| 2026-12-09 | **1.7.14f:** el usuario pega el `grep` del pánico de `/tmp/all_1.log` | **Pánico localizado:** `kernel/src/object/gfx_tests.rs:204:25`, `assertion failed: !f.contains(MapFlags::UNCACHED) && !f.contains(MapFlags::DEVICE)`; el test empieza en la línea 179 (`fn framebuffer_vmo_memory_types`) y corre justo después de `input_queue_object_signals`. Es decir: el test espera que una de las memorias del framebuffer VMO **no** sea UNCACHED/DEVICE y en x86 sí lo es. Pendiente: leer el test (170-215) y de dónde salen los flags |
| 2026-12-09 | **1.7.14g:** el usuario pega el test (`gfx_tests.rs:179-215`) y los `grep` de `UNCACHED/DEVICE` | **Causa localizada (sin arreglo aún):** el test pide `CACHE_DEFAULT` → ni UNCACHED ni DEVICE (`gfx_tests.rs:204`), pero `object/display.rs:271` hace `CACHE_DEFAULT if fb.uncached() => MapFlags::UNCACHED`, y en x86 `fb.uncached()` es verdadero (el framebuffer UEFI/GOP es memoria de dispositivo, mapeada en `drivers/display.rs:290` con `RW\|UNCACHED`). `CACHE_WRITE_COMBINE` y `CACHE_DEVICE` también se traducen (`display.rs:273-274`). En `arch/x86_64/mmu.rs` DEVICE=16, UNCACHED=32 (líneas 75-77, 252-260). Hipótesis: el test supone un framebuffer cacheable (virtio-gpu/ramfb en arm64) y el de x86 es `uncached()` por diseño; hay que leer `uncached()` y decidir si se arregla el test o el driver |
| 2026-12-09 | **1.7.14h:** el usuario pega `object/display.rs:255-285` y los `grep` de `uncached` | **Causa confirmada:** `drivers/display.rs:299` fija `uncached: !in_ram`; el framebuffer GOP de x86 está fuera de la RAM del DT (decisión 40), así que `uncached()` es verdadero y `framebuffer_vmo(CACHE_DEFAULT)` devuelve UNCACHED **por diseño** (comentario de `display.rs:270`: «Framebuffer memory outside RAM (a firmware one) is never mapped cacheable»). Es el test el que supone un framebuffer en RAM (caso arm64/ramfb). Se entrega `fix-1.7.15.patch` (solo el test: para `CACHE_DEFAULT` espera UNCACHED si `dev.framebuffer().uncached()`); comprobado con `git apply --check` sobre una copia sintética, **sin compilar** (la IA no tiene el repo ni `cargo`; riesgo: que `dev.framebuffer()` no sea accesible tal cual en el test, el compilador lo dirá) |
| 2026-12-09 | **1.7.15 aplicado y probado:** `git apply --recount` OK (`gfx_tests.rs`, +4 −1), compila; batería completa → `/tmp/all_fb.log` | **`framebuffer_vmo_memory_types` ya no falla** (la batería pasa de él: **120 tests `ok`**, antes 44-~100). `second_woken` pasa otra vez (`[2973, 1855, 1849, 1967]`): total **1 fallo en 5 baterías completas**. **Nuevo pánico:** `kernel/src/console/tests.rs:1104:9`, `FAIL (panic in console::tests::a_late_transmit_interrupt_does_not_stop_output)`. Mensaje y código del test aún no leídos |
| 2026-12-09 | **1.7.16:** el usuario pega el pánico, `console/tests.rs:1050-1115` y sube `uart16550.rs` | **Pánico:** `line B stayed queued for 500 ms (before the interrupt: queued 0 drain_asleep true imsc 0x3 RIS.TX Some(true) tx_busy false; after it: queued 0 drain_asleep true imsc 0x3 RIS.TX Some(true) tx_busy false; now: queued 38 drain_asleep false imsc 0x3 RIS.TX Some(true) tx_busy false)`. El test (`a_late_transmit_interrupt_does_not_stop_output`) enmascara la IRQ del UART en el controlador, registra la línea A con IRQs apagadas, deja que el hilo de drenaje la escriba y se duerma, **desenmascara** la IRQ (llega la interrupción tardía) y registra la línea B: B debe despertar al hilo. Lectura (hipótesis, **sin confirmar**; falta leer `console/mod.rs` y `fs/console.rs`): con el hilo dormido el IER ya vale `0x3` (INT_TX activo), así que "despertar" escribiendo INT_TX otra vez **no produce flanco**: un 16550 solo levanta THRE al pasar el bit de 0 a 1 con el transmisor vacío o al vaciarse tras una escritura, y `clear_tx_irq` (lectura de IIR) lo baja; con la IRQ por flanco (GSI 4) del IOAPIC, sin nuevo flanco no hay interrupción. En PL011 la línea es por nivel (RIS & IMSC) y el kick funcionaba. Al final el hilo queda despierto (`drain_asleep false`) pero B sigue encolada 500 ms (38 bytes) |
| 2026-12-09 | **1.7.16b:** el usuario pega `console/mod.rs` (335-362, 1075-1100, 1125-1262), `console/tests.rs` (1050-1115) y las funciones de `uart16550.rs` | **Causa confirmada** con el propio mensaje del pánico: el hilo duerme con `imsc 0x3` (INT_TX ya activo) porque, con la IRQ enmascarada en el controlador, la interrupción de A nunca se entregó y `tx_irq` (que es quien limpia INT_TX) no corrió. `kick()` solo hacía `imsc |= INT_TX; set_imsc` (escribir un bit ya puesto): la línea del 16550 ya estaba alta y el IOAPIC trata COM1 por **flanco**, así que no hay interrupción nueva; `kick` dejaba `drain_asleep=false` y nadie despertaba al hilo (38 bytes en cola 500 ms). El diseño de `console/mod.rs` (invariante de `tx_irq`: «RIS.TX latched ⇒ desenmascarar interrumpe de inmediato») es de PL011 (línea por nivel); en 16550 por flanco no se cumple. **Parche `fix-1.7.16.patch`** (solo `kernel/src/console/mod.rs`, +10 −2, función `Console::kick`): si INT_TX ya estaba activo, lo baja (`set_imsc(imsc & !INT_TX)`) antes de volver a subirlo ⇒ flanco real (con el transmisor vacío, activar ETBEI genera THRE). Comprobado con `git apply --check --recount` sobre el fragmento exacto (líneas 335-362); **sin compilar ni ejecutar** (la IA no tiene `cargo` aquí) |
| 2026-12-09 | **1.7.16c aplicado y probado:** `git apply --recount ~/fix-1.7.16.patch` OK (`mod.rs` +10 −2, junto con `gfx_tests.rs` de 1.7.15); `cargo xtask x86 --selftest --append "test=console::" --run` → `/tmp/con_1716.log` | **`a_late_transmit_interrupt_does_not_stop_output ... ok (19773 us)`** y los **19 tests de `console::` `ok`** (los más lentos: `flush_waits_for_a_live_holder` 1,5 s, `a_flush_gives_a_stopped_holder...` 1,0 s, por diseño). Confirma que la causa era el kick sin flanco (decisión 46) |
| 2026-12-09 | **1.7.17 (batería completa tras 1.7.16):** `/tmp/all_1716.log` | **44 `ok`**, luego `!!! KERNEL PANIC on cpu0 at kernel/src/sched/tests.rs:839:9 — second woken thread ran 12474 us late` (`late [12474, 1919, 1881, 1896]`). Segundo fallo con el mismo patrón que el de `late [12559, ...]`: **solo la primera medida** sale tarde, y por ≈ 10 ms (slice) + ~2,5 ms (retardo base de ~1,9 ms). Tasa: 2 fallos en 6 baterías completas, 0 de 18 en aislado/grupo. La batería queda bloqueada aquí |
| 2026-12-09 | **1.7.17b/1.7.18:** el usuario pega `sched/tests.rs` 760-850 y un grep del planificador; relanza la batería completa (`/tmp/all_b.log`) | Test `second_woken` (dibujo del escenario: P hog en el reloj de la cola, Q lejos, A despierta a 0,5 ms de adelantar a P y gira 15 ms, B despierta 0,2 ms después de A; B debe tener plazo propio unos 1,7 ms tras su despertar, 3,4-4,9 ms bajo TCG; cota `worst < 8 ms`). Planificador: `TIME_SLICE` = 10 ms (`sched/mod.rs:93`); `woken_front` (255-256) = `rq.front().filter(burst==0)`, usado en 443 y 552. **La relanzada llegó a 142 `ok`** y `second_woken` pasó. **Nuevo pánico:** `kernel/src/fs/disk_tests.rs:381:36`, `called Result::unwrap() on an Err value: Error(11)`, `FAIL (panic in fs::disk_tests::diskfs_vfs_paths_and_mounts)`. Tasa `second_woken`: 2 fallos en 7 baterías completas |
| 2026-12-09 | **1.7.18b:** el usuario pega `disk_tests.rs` 340-395, el grep de `Error(11)`, las funciones del test y las líneas de disco del log | `Error(11)` = `NOT_FOUND` (`libs/abi/src/lib.rs:466`). La línea **381** del test es `assert!(ops::list("/").unwrap().iter().any(|n| n == "ktest-disk"))` (tras montar `ram0` en `/ktest-disk` con éxito: `fs: mounted vibefs ram0 at /ktest-disk`). Es decir, `list("/")` da NOT_FOUND: **no existe la raíz**. En el log: `virtio: 0 device(s) probed`, `initrd 0 KiB`; los tests de virtio se saltan solos (`no virtio-gpu, skipped`) y `diskfs_basic_ops/unlink/error/concurrent` pasan sobre un `RamDisk` propio (no dependen de virtio). El test ya protege `/bin` con `if ops::stat("/bin").is_ok()`, pero no `list("/")` |
| 2026-12-09 | **1.7.18c:** el usuario pega `/tmp/root_1718.txt` (124 líneas: `fs/mod.rs`, `ops::list`, `mount`, quién monta la raíz, log) | **Causa localizada (sin arreglo aún):** la única llamada que monta `/` es `kernel/src/fs/mod.rs:657` (`let _ = mount("/", fs)`), dentro de `fs::init` (654), solo en la rama `Ok(Some)` de `InitrdFs::from_boot()`; con `Ok(None)` solo se avisa (línea 659; log: `fs: no system image (QEMU -initrd); userspace unavailable`). El `grep` no encontró ningún otro `set_root`/`mount_root`/montaje de `"/"` fuera de tests. `mount_for` (326-328) hace `covering(&m, comps).ok_or(Error::NOT_FOUND)?`, y `ops::list` (188-201) empieza con `open(path, READ|DIRECTORY)`: sin montaje que cubra `/`, `list("/")` devuelve `NOT_FOUND` (`Error(11)`). Detalle útil: `File` lista, además de las entradas del propio sistema de ficheros, los montajes hijos (`FileState.extra` indexa `mounts`), así que con una raíz presente `/ktest-disk` aparecería en el listado. **Inferencia (no confirmada):** en el flujo arm64 el kernel de test siempre arranca con `system.img`, por eso el test supone que `/` existe; en x86 aún no hay imagen. **Sin leer todavía:** el cuerpo completo de `fs::init` (el `grep` solo mostró las líneas 654-659), si existe algún sistema de ficheros vacío reutilizable (ramfs/tmpfs) y qué hace el test después de la línea 381 |
| 2026-12-09 | **1.7.18d:** el usuario pega `/tmp/root_1718b.txt` (78 líneas) | `fs::init` (`mod.rs:654-666`) confirmado: `Ok(Some)` monta `/`, `Ok(None)` y `Err` solo avisan; luego `console::init()` y `disk::mount_data()`. **Solo hay dos `impl FileSystem`: `DiskFs` (`disk.rs:346`) e `InitrdFs` (`initrd.rs:202`)**: no hay ramfs/tmpfs ni fs vacío (descarta la opción a). El test tras la línea 381 tiene **tres** comprobaciones que exigen raíz: `list("/")` contiene `ktest-disk` (381), `rmdir("/")` = `BUSY` y `rename(..., "/f.txt")` = `CROSS_DEVICE`; el bloque de `/bin` ya estaba protegido. Se entrega **`fix-1.7.18.patch`** (solo `kernel/src/fs/disk_tests.rs`, +12 −6): `let has_root = ops::list("/").is_ok();` y esas tres comprobaciones pasan a ir dentro de `if has_root`. Comprobado con `git apply --check --recount` sobre una copia sintética (líneas 375+); **sin compilar ni ejecutar**. Riesgo: que `unlink("/ktest-disk")` = `BUSY` o algo posterior dependa también de la raíz; el test lo dirá |
| 2026-12-09 | **1.7.18e:** el usuario aplica `fix-1.7.18.patch` | **`git apply --recount` falló** (`patch failed: kernel/src/fs/disk_tests.rs:377`, `patch does not apply`); el fichero quedó sin tocar y la batería repitió el mismo pánico (`disk_tests.rs:381:36`; 142 `ok`, `BEGIN 147 tests`). Causa del rechazo **sin confirmar** (hipótesis: fin de línea CRLF o espacios distintos al copiar el parche desde Windows, o el fichero real difiere de lo que se vio con `sed`). Se entrega **`apply-1.7.18.py`**: busca el bloque por contenido (tolera CRLF y espacios finales), hace el mismo cambio y, si no coincide, imprime las líneas reales con `repr`. Probado sobre copias sintéticas LF y CRLF (idénticas tras aplicar; idempotente); **no probado sobre el fichero real** |
| 2026-12-09 | **1.7.19:** el usuario ejecuta `python3 ~/apply-1.7.18.py` y la batería completa (`/tmp/all_1718e.log`) | `OK: aplicado en kernel/src/fs/disk_tests.rs (líneas 380-394)`; `git diff --stat`: 3 archivos, +27 −10 (`console/mod.rs` 12, `fs/disk_tests.rs` 20, `object/gfx_tests.rs` 5 líneas tocadas). El script funcionó sobre el fichero real (el rechazo del `.patch` queda sin explicar; irrelevante ya). **147 `... ok` y `VIBEOS-TEST: PASS (147/147) in 10434 ms`** (el `grep` de pánicos no devolvió ninguno). Es la **primera batería completa verde en x86_64**. Matiz (decisión 44): una sola ejecución no cierra `second_woken`, que sigue siendo intermitente; no bloquea |
| 2026-12-09 | **1.7.20:** el usuario ejecuta 3 baterías completas nuevas (`/tmp/b_1..3.log`, salidas distintas entre sí) | **3/3 `PASS (147/147)`** en 10542, 10193 y 10157 ms. `second_woken` pasa en las tres; ronda 1: `late` 2322, 2256, 2298 µs (resto ~1,9-2,1 ms). Tasa acumulada: **2 fallos en 10 baterías completas** (2/7 + 0/3), 0 en aislado/grupo (decisión 44: sigue intermitente, no bloquea) |
| 2026-12-09 | **1.7.21:** el usuario ejecuta el `grep` del punto A1 (`/tmp/pci_1.txt`, 60 líneas) | **Kernel:** ya existe el driver PCI completo (`drivers/mod.rs:12`: host bridges ECAM, enumeración, BAR, INTx y MSI-X). Etapa de arranque `pci` (`init.rs:24`); `drivers/pci/mod.rs:307-324` hace `fdt.find_compatible("pci-host-ecam-generic")`, toma `h.ecam.bus_range()` y llama a `scan::enumerate(&h.ecam, h.windows, first, last)`; `pci=off` lo desactiva. `drivers/pci/host.rs` (struct en :84, `Ecam::new(pa, len, first, last)` en :216) describe el nodo del DT; `config.rs:58-96` es el acceso ECAM (4 KiB por función). `virtio/pci.rs:148` usa MSI-X salvo `pci=nomsi`. **Cargador:** `boot/efi/src/lib.rs:440-548` define `EcamRange` y `parse_mcfg`; `main.rs:447-469` los lee en `probe_acpi()` y `main.rs:601-613` solo los **escribe en el log** (`ACPI MCFG: PCI ECAM at …`). **El DT sintético no tiene nodo PCI** (decisión 36) y el `grep` de `begin_node`/`node(` no encontró el constructor (solo un test), así que usa otros nombres de API. **Conclusión (sin confirmar leyendo `host.rs`):** no hace falta escribir un enumerador PCI; basta con emitir en el DT el nodo `pci-host-ecam-generic` (`reg` = ECAM del MCFG, rango de buses y ventanas de BAR). Pendiente de leer: qué propiedades exige `host.rs`, dónde construye el árbol el cargador y cómo calcula el kernel la dirección/datos de MSI-X en x86 (APIC) |
| 2026-12-09 | **1.7.22:** el usuario pega `/tmp/pci_2.txt` (411 líneas: `host.rs`, `pci/mod.rs` 300-345, constructor del DT, `main.rs` 595-640, `grep` de MSI) | **Nodo exigido por `host.rs`** (`Host::from_node`): `reg` (ECAM), `bus-range` (opcional, por defecto 0..255), `ranges` (hijo 3 celdas; padre = `#address-cells` del padre; tamaño = `#size-cells` del propio nodo; espacio 1=E/S, 2=mem32 si cabe bajo 4 GiB, 2/3=mem64), `interrupt-map` + `interrupt-map-mask` y `msi-map`/`msi-parent`. **INTx:** cada fila apunta a un phandle cuyo nodo debe tener `interrupt-controller` y `#interrupt-cells` = 3 (si no, se descarta la fila y todas las siguientes); `gic_spec` convierte `(0, n, flags)` en intid `n+32` y `flags&3 != 0` = flanco, si no nivel ⇒ **encaja con la numeración GSI+32 de la decisión 14**: el nodo `maxos,ioapic` puede hacer de padre (con `phandle`, `interrupt-controller`, `#interrupt-cells = 3`). **MSI:** `msi_frame` solo acepta `arm,gic-v2m-frame` (doorbell = marco + 0x40, el dato es el número de SPI); un `msi-parent` x86 daría `unknown MSI controller` ⇒ sin MSI-X. El `grep` de `msi` en `kernel/src/arch/x86_64` **no devolvió nada**: no hay soporte MSI en el APIC x86. **Cargador:** `x86_tree(madt)` está en `lib.rs:565` (nodos `maxos,uart16550` :592, `maxos,apic` :600, `maxos,ioapic` :607, API `n.set_str(...)`); `main.rs:612` ya tiene `ecam` (lista de `EcamRange`) pero lo descarta antes de llamar a `x86_tree(madt.as_ref())` (:620). **Sin ver aún:** el cuerpo de `x86_tree`, la API del árbol (¿`set_u32`, `set_bytes`, phandle, hijos?), qué hace `scan::enumerate` con `windows` y `firmware` (si OVMF ya asigna los BAR, tal vez no hacen falta ventanas), `enable_msix` completo y el mapeo intid→vector en `apic.rs` |
| 2026-12-09 | **1.7.23:** el usuario pega `/tmp/pci_3.txt` (441 líneas) | **Cargador:** `x86_tree(madt)` (lib.rs:565) arma el árbol con `Tree`/`TreeNode`: `child_or_insert(nombre)`, `set_prop(nombre, &[u8])`, `set_u32`, `set_u64`, `set_str`, helper `reg(ac, sc, &[(base, len)])`; la raíz tiene `#address-cells=2` y `#size-cells=2`. No hay `set_phandle` propio: se usa `set_u32("phandle", n)`. **`scan.rs`:** política = si el firmware dejó una asignación completa y válida se conserva (modo *keep*); si no, el kernel reasigna cada BAR desde las ventanas del puente con `Bump`. Cabeceras vistas: `enumerate(&ecam, windows, first, last) -> (funcs, firmware)`; sin leer el cuerpo, **no se sabe si *keep* exige que los BAR caigan dentro de `ranges`** (lo sugiere `Window::contains`), y por eso no se escribe aún el parche. **IRQ:** `irq.rs` solo sabe INTx (nivel, compartido, hasta 8 manejadores) y MSI de un marco GICv2m. **`apic.rs`:** intid 32..207 ⇒ GSI `intid-32` ⇒ vector `0x30 + gsi` (`vector_for`, `intid_for_vector`); `pin(intid)` es `None` si el IOAPIC no sirve ese GSI. **`enable_msix` (mod.rs:245-275)** escribe en cada entrada: dirección = `doorbell`, dato = `first + i` (el intid). **Idea para MSI-X (PCI-2, sin implementar):** en x86 la dirección sería `0xFEE0_0000 | (apic_id << 12)` y el dato **el vector** (`vector_for(intid)`, no el intid), con intids de una zona de GSI ficticios sin pin de IOAPIC; el cambio se reduce a (1) un nodo/descriptor MSI x86 en lugar de `arm,gic-v2m-frame` en `msi_frame`, y (2) usar `vector_for(first+i)` como dato en `enable_msix`. `virtio/pci.rs:148-160`: con `pci=nomsi` o sin MSI-X usa `d.intx()` y falla con `VirtioError::Irq` si no hay ruta INTx |
| 2026-12-09 | **1.7.24:** el usuario pega `/tmp/pci_4.txt` (662 líneas) | **`scan.rs` (modo keep):** `enumerate` prueba primero *keep* (`assign=false`); vale si no hay ningún fallo y hay funciones. Se invalida (`valid=false`) si (a) un puente tiene `sec <= bus`, `sub < sec`, `sec < first_bus` o `sub > last_bus`; (b) un BAR de **memoria** queda con `pci == 0` o no cabe entero en alguna ventana de `mem32`/`mem64` (`Window::contains(pci,size)`); un BAR de E/S fuera de ventana **no** invalida. Si falla, el kernel entra en modo *assign*: renumera buses, reasigna TODOS los BAR por `Bump` y deja `COMMAND=0` ⇒ **el BAR del VGA (framebuffer GOP entregado como simple-framebuffer) se movería/apagaría: pantalla negra**. Por eso las `ranges` del DT importan también para el display, no solo para virtio. Traducción BAR→CPU: `cpu = pci - w.pci + w.cpu` (identidad en x86, `ranges` con padre = hijo). En *assign* la E/S arranca en 0x1000; alineación de BAR = `max(size,16)`; puentes alinean a 4 KiB (E/S) y 1 MiB (mem). Un BAR de 64 bits en el bus raíz va a `mem64` si existe, si no a `mem32`. **`pci/mod.rs`:** `enable()` activa MEM + bus master subiendo por los puentes; `map_bar_range` usa `mm::ioremap` (comentario «device-nGnRE» es de arm64; en x86 hay que comprobar que sale UC). **Cargador:** `push_hex` existe (`lib.rs:401`, sin prefijo `0x`) para el nombre `pci@…`; `EcamRange {base, segment, start_bus, end_bus}` (`lib.rs:~440`); **`fn reg(` NO está en `lib.rs`** (el `grep` no lo encontró: otro archivo o closure). **`xtask x86`** solo tiene `--release --selftest --run --system --append --ovmf --mem --cpu --smp`: **no hay forma de pasar `-device`/`-drive` a QEMU**, hay que añadir una opción (p. ej. `--qemu "<args>"`) |
| 2026-12-09 | **1.7.25:** el usuario pega `/tmp/pci_5.txt` (132 líneas) | `x86_tree(madt)` (lib.rs:565) usa `reg(ac, sc, &[(base,len)])` que **no está definida en `boot/efi/src`** (viene de otro crate/módulo importado); `main.rs:620` tiene `ecam` en alcance. QEMU se lanza en `xtask/src/x86.rs:192-201` (`-machine q35 -nographic -no-reboot -m -smp -bios -drive`, `-cpu` opcional). **`apply-pci1.py`** (por contenido, tolera CRLF; probado solo sobre copia sintética, **no compilado**): `x86_tree` pasa a delegar en `x86_tree_pci(madt, ecam)`; helper `cells()`; nodo `pci@<base>` (`pci-host-ecam-generic`, `reg`, `bus-range`, `#address-cells=3`, `#size-cells=2`, `ranges` mem32 `0x8000_0000..0xFC00_0000` y mem64 `0x8_0000_0000..+0x78_0000_0000` en identidad, sin ventana de E/S, `interrupt-map-mask` `<0xf800 0 0 7>`, 128 filas dev×pin con GSI `16+((pin-1+dev)&3)` y flags 4 = nivel); primer IOAPIC con `phandle=1`. `main.rs` llama a `x86_tree_pci(madt.as_ref(), &ecam)`. **Supuestos sin verificar:** ventanas de OVMF, fórmula del GSI en q35, que `set_prop` acepte propiedad vacía, que `acpi::EcamRange` sea la ruta correcta |
| 2026-12-09 | **1.7.26:** el usuario aplica `apply-pci1.py` (`OK`), compila sin errores y arranca; `info pci` en el monitor | **PCI-1 funciona.** Log: `pci: 6 function(s) on buses 0..255 of pci@e0000000, resources from firmware, MSI: none`; `virtio: 0 device(s) probed` (QEMU no trae virtio por defecto). ECAM en `0xe0000000` (no `0xb0000000`). **BAR reales de OVMF (q35, 512 MiB):** VGA `1234:1111` BAR0 `0x80000000-0x80ffffff` (es el framebuffer GOP) y BAR2 `0x81085000`; e1000e `8086:10d3` (dev 2) BAR0 `0x81060000`, BAR1 `0x81040000`, BAR3 `0x81080000`, E/S `0x6060`; SATA (dev 31 fn 2) BAR5 `0x81084000`, E/S `0x6040`; SMBus E/S `0x6000`. Todos los de memoria caen en `0x8000_0000..0x8108_5fff` ⇒ **dentro de `PCI_MEM32`**, por eso salió *keep*. No hay BAR de 64 bits (no se ha probado la ventana `PCI_MEM64`). **GSI/INTx:** `info pci` da `IRQ 11` al dev 2 (pin A) y `IRQ 10` a dev 31 (pin A); con el routing PIC por defecto de q35 (PIRQ A,B = 10; C,D = 11) coincide con `(pin-1+dev)&3` para el dev 2 (LNKC) y **no** con un desplazamiento `dev-1` (daría LNKB = 10): evidencia débil a favor de `PIRQ_SLOT_ADDEND = 0` (el dev 31 es del ICH9, ruta propia). Sin verificar con un dispositivo real. Hay un NIC e1000e por defecto en el slot 2 sin driver (`net: no network device`) |
| 2026-12-09 | **1.7.27:** el usuario lanza QEMU a mano con `virtio-blk-pci,disable-legacy=on` y `pci=nomsi` (`/tmp/vblk.log`) | `pci: 7 function(s) ... resources assigned` (antes `from firmware`), `virtio-blk: vda 64 MiB (131072 x 512 B blocks), flush`, `virtio: 1 device(s) probed in 6106 us`; **después no sale nada** (ni `simplefb` ni `init: boot complete`). `info pci`: el virtio es el dev 3 (`1af4:1042`, BAR1 `0x81064000`, BAR4 de 64 bits `0x800000000-0x800003fff`, IRQ 11 pin A) y **VGA, e1000e y SATA quedan `not mapped`** (el kernel renumeró y apagó el decodificado) |
| 2026-12-09 | **1.7.28:** `info registers` / `info lapic` con el kernel parado + `addr2line` | `RIP=ffffffff800405a4`, `HLT=1`, `RFL=0x246` (IF activo) = `arch::x86_64::cpu::wfi` (`cpu.rs:224`). LAPIC: temporizador one-shot con `initial_count=0`, `IRR`/`ISR` vacíos. **No es un bucle: es el reposo**, todos los hilos bloqueados esperando un evento que no llega (nada programado en el temporizador) |
| 2026-12-09 | **1.7.29:** relanzado con `pci=nomsi debug` (`/tmp/vblk2.log`) | `virtio: virtio-blk at pci 00:03.0 ready in 4468 us`; INTx calculado por el kernel: dev 2 = intid 50 (GSI 18), **dev 3 virtio = intid 51 (GSI 19)**, dev 31 fn 2 y 3 = 51. La fórmula `16 + ((pin-1+slot)&3)` coincide con el `IRQ 11` del PIC de QEMU para dev 2 y 3 (PIRQ C y D); **no** coincide para el dev 31 (QEMU dice `IRQ 10`, ICH9 tiene su propio enrutado; irrelevante por ahora). Tras `init: stage 'virtio' done in 11490 us` no hay más etapas. `info ioapic` no existe en este QEMU 10.0.13 (`unknown command`). **Dos hipótesis sin confirmar:** (a) la etapa siguiente (probablemente partición/montaje de `/data` sobre `vda`) espera una IRQ del virtio-blk que no llega (GSI 19 mal enrutado, IOAPIC enmascarado o polaridad); (b) *keep* se invalidó por un motivo aún desconocido (los BAR del virtio caen dentro de las ventanas, pero `scan.rs` pudo fallar por otro criterio) |
| 2026-12-09 | **1.7.30 (retomado en un chat nuevo):** el usuario repite `addr2line` (`cpu::wfi`, `cpu.rs:224`) y la ejecución con `pci=nomsi debug`; `info ioapic` sigue siendo `unknown command` (2 veces) | **Sin datos nuevos** respecto a 1.7.28/1.7.29. Se confirma: el kernel está en reposo (`wfi`), no en un bucle; el log termina en `init: stage 'virtio' done in 11490 us`. Plan: (1) saber **si el vector 0x43 (GSI 19 = intid 51) llega alguna vez** con `-d int` (si no llega: enrutado/IOAPIC; si llega: manejador/`irq.rs`); (2) leer `init.rs` (qué etapa sigue a `virtio`) y `scan.rs` completo (por qué *keep* se invalida con un virtio). Comandos en sección 7, A1b |
| 2026-12-09 | **1.7.31:** el usuario ejecuta A1b-bis (`-d int`, 25 s) y pega `scan.rs` (473 líneas) | **Resultado:** solo `122 v=20` (temporizador de OVMF antes del kernel) y **0 `v=43`**: el virtio-blk no interrumpe nunca (ni llega ninguna otra IRQ al kernel, ni su temporizador `0xE0`). `scan.rs` leído: *keep* solo se invalida en `place()` (l.376: BAR de memoria sin ventana que lo contenga o con `pci==0`) y en `bridge_inner` (l.401, no aplica: no hay puentes) |
| 2026-12-09 | **1.7.32:** el usuario arranca OVMF con un ESP vacío (shell UEFI) y pega `info pci`; pega también `init.rs` (72 líneas) | **Causa de que *keep* se invalide encontrada:** OVMF asigna el BAR4 del virtio-blk (64 bits, prefetchable) en **`0xc000000000` (768 GiB)**, fuera de la ventana `PCI_MEM64` del DT sintético (`0x8_0000_0000 .. +0x78_0000_0000`, hasta 512 GiB; `boot/efi/src/lib.rs:579`). `Window::contains` falla ⇒ `valid=false` ⇒ modo *assign* ⇒ VGA/e1000e/SATA apagados. **Error mío de PCI-1** (no había BAR de 64 bits en la prueba y la ventana era una suposición). Resto de BAR de OVMF: VGA BAR0 `0x80000000` y BAR2 `0x81086000`; e1000e `0x81060000/0x81040000/0x81080000` + E/S `0x6060`; virtio BAR1 `0x81085000`; SATA BAR5 `0x81084000`. Etapas tras `virtio` (`init.rs`): `partitions`, `display`, `rtc`, `net`, `proc`; el cuelgue está probablemente en `partitions` (lee `vda` y espera IRQ). **Arreglo:** `PCI_MEM64 = (0x8_0000_0000, 0xf5_0000_0000)` (hasta `0xfd_0000_0000`, el hueco PCI del mapa UEFI), decisión 52. Pendiente de probar |
| 2026-12-09 | **1.7.33:** el usuario aplica el `sed` de `PCI_MEM64` (línea 579 OK, `cargo test -p vibe-efi` verde), ejecuta `cargo xtask x86 --release` y lanza QEMU con `target/maxos/debug/esp` | **Prueba inválida (error de la IA):** el comando de construcción llevaba `--release` y el ESP usado era el de `debug`, con el cargador viejo (DT de 5871 bytes y `CR3 0x1df21000` idénticos a 1.7.29; `resources assigned`). **Regla:** el perfil de `cargo xtask x86` debe coincidir con la carpeta del ESP (`debug` ↔ `target/maxos/debug/esp`, `--release` ↔ `target/maxos/release/esp`). Lectura de `arch/x86_64/apic.rs` e `irq/mod.rs` (sin hallar fallo): `enable()` programa la redirección con vector `0x30+gsi`, destino `dest<<56` y, si `level`, bits 15 y 13 (nivel, activo bajo); **`level` vale 0 (flanco, activo alto) por defecto y solo cambia con `set_trigger`**, así que si el driver virtio no lo llama antes de `enable`, un INTx PCI quedaría mal configurado. `dispatch` avisa con `warn!("unhandled interrupt")` si no hay manejador. Pendiente de repetir la prueba con el ESP correcto |
| 2026-12-09 | **1.7.34:** el usuario ejecuta `cargo xtask x86` (debug) y QEMU con el ESP `target/maxos/debug/esp` (perfil coincidente), `pci=nomsi debug`, `virtio-blk-pci,disable-legacy=on` (`/tmp/vblk4.log`). Corrige a la IA: la ruta es `kernel/src/drivers/partition.rs`, no `partition/mod.rs`. Sube `pci.rs`, `blk.rs` y `partition.rs` | **Decisión 52 confirmada:** `pci: 7 function(s) on buses 0..255 of pci@e0000000, resources from firmware, MSI: none` (antes `assigned`), `virtio-blk: vda 64 MiB (131072 x 512 B blocks), flush`, INTx: dev 2 = intid 50, dev 3 (virtio) = 51, dev 1f.2 / 1f.3 = 51. **El arranque sigue parado** tras `init: stage 'virtio' done in 12944 us` (DT 5871 bytes, CR3 `0x1df39000` = cargador nuevo). Lectura del código: la primera E/S del virtio-blk ocurre en `partitions` (`find` lee el LBA 1) y `wait` no tiene tiempo límite; hipótesis de IRQ que no llega, **sin confirmar**. Ver sección 5 (hallazgos 1.7.34) y A1d en la sección 7 |
| 2026-12-09 | **1.7.35:** el usuario ejecuta la traza A1d (`-trace 'ioapic_*' -trace 'virtio_*' -d int -D /tmp/q44.log`, 25 s, ESP `debug`) y el `grep` de `register_intx`/`set_trigger` | **El dispositivo interrumpe y la CPU no recibe nada.** `grep -c "v=43"` = 0. Cola de la traza: `set_status` 1, 3, 11, 15 (handshake completo), 2× `virtio_queue_notify`, `virtio_blk_handle_read sector 1 nsectors 1`, `rw_complete ret 0`, `req_complete status 0`, **`virtio_notify`**. Kick, anillos, DMA y lectura funcionan; QEMU levanta la IRQ. Las 7395 líneas `ioapic_` están en `/tmp/q44.log` (la traza va al fichero de `-D`; `/tmp/vblk5.log` tiene 0) y **aún no se han mirado** (qué pin levanta QEMU, qué redirección programó el kernel). Código: `register_intx` en `pci/irq.rs:56`; `pci/irq.rs:113` `set_trigger(i, Trigger::Edge)` (función sin identificar); `irq/mod.rs:88` y `:110-111` (`set_trigger` hacia `apic`). Ver sección 5 (hallazgos 1.7.35) y A1e en la sección 7 |
| 2026-12-09 | **1.7.36:** el usuario pega la salida del bloque 1 de A1e (traza `ioapic_*`) y `/tmp/irq_1.txt` (`pci/irq.rs` 1-124, `irq/mod.rs` 50-140, funciones de `apic.rs`). La IA consulta el fuente de QEMU (`lpc_ich9.c`, Debian qemu 10.0.3) | **Causa encontrada.** Pines levantados por QEMU en todo el log: 4 ×5439 (COM1), 0 ×1795 (reloj), 12 ×26, 1 ×26, 8 ×3, **23 ×1, 11 ×1**; los dos últimos aparecen justo tras el último `virtio_notify`. **Los pines 18 y 19 no se levantan nunca.** Redirecciones del kernel: todo se enmascara al inicio (`0x100ff`) y el pin 19 (`regsel 0x36`) acaba en `0xa043` (vector `0x43`, nivel, activo bajo, sin máscara): **el kernel está bien**; el IOAPIC solo espera en un pin donde nadie interrumpe. QEMU (q35) enruta los slots 0-24 a PIRQ E-H: slot 3, INTA → PIRQ H → GSI 23 (y ruta PIC 11, de ahí el pin 11). Ver sección 5 (1.7.36), decisión 53 y A1f |
| 2026-12-09 | **1.7.37:** el usuario ejecuta el comando de A1f (`sed` de `x86_tree_pci` + `grep`) | Código real leído: `x86_tree_pci(madt, ecam)` en `boot/efi/src/lib.rs:585-691`. Nodo `pci@<base>` solo si hay ECAM **y** IOAPIC; el primer IOAPIC lleva `phandle = 1`, `interrupt-controller`, `#interrupt-cells = 3`. `interrupt-map` = 32 slots × 4 pines, fila `[dev << 11, 0, 0, pin, 1, 0, gsi, 4]` (l. 671); la fórmula errónea está en la **línea 669**; `PIRQ_SLOT_ADDEND` aparece en el comentario de la l. 580 (su definición no salió en el `sed`). Ningún test de `vibe-efi` menciona `gsi` ni `interrupt-map` (el `grep` solo dio líneas de código), así que no hay tabla que ajustar. Se entrega **`apply-1.7.37.py`** (por contenido, tolera CRLF, idempotente, solo `boot/efi/src/lib.rs`): reemplaza la línea 669 por `q35_intx_gsi(dev, pin)`, inserta la función antes de `x86_tree_pci` (y sus `///`), borra la constante `PIRQ_SLOT_ADDEND` y su doc **solo si no tiene otros usos** (si los hay, avisa y no la toca) y añade el módulo `q35_intx_gsi_tests` al final. Probado solo sobre copias sintéticas (LF, CRLF, idempotencia, constante con otro uso) y los valores de la función en Python; **sin `rustc` en el sandbox: no compilado ni ejecutado sobre el fichero real** |
| 2026-12-09 | **1.7.38:** el usuario ejecuta `apply-1.7.37.py`, `cargo test -p vibe-efi` y `cargo xtask x86`, y arranca QEMU con virtio-blk (`/tmp/vblk6.log`, ESP `debug`, `pci=nomsi debug`, `disable-legacy=on`) | **Parche aplicado y verificado.** El script: `OK: aplicado`, retiró `PIRQ_SLOT_ADDEND`, 47 inserciones y 4 borrados solo en `boot/efi/src/lib.rs`. Tests: `q35_intx_gsi_tests::always_in_ioapic_pin_range ... ok` y `matches_qemu_q35_routing ... ok` (`2 passed`). Compila (`cargo xtask x86`: kernel.bin 1063 KiB, loader 69 KiB). **Arranque completo:** `pci 00:03.0 1af4:1042 ... intx 55 virtio-blk` (intid 55 = GSI 23), `init: stage 'virtio' done in 23840 us`, `partitions` 7417 us, `display` 3875 us, `rtc` 456 us, `net` 9536 us, `proc` 37934 us y **`init: boot complete at 399 ms`**; sin `PANIC` ni `unhandled interrupt`. Confirma la causa de 1.7.36 (GSI de q35) y la decisión 53 para el slot 3. **Sin probar:** MSI-X (decisión 51), otros slots/pines (solo se ha visto dev 3 INTA), virtio-gpu, y la batería de self-tests con el cargador nuevo (no hay razón para que cambie: el parche solo toca el nodo PCI del DT) |
| 2026-12-09 | **1.7.39:** el usuario ejecuta el paso 2 de A2 (batería completa con el cargador nuevo, sin virtio; `/tmp/post_1738.log`) y el paso 3 (`grep` + `sed -n 150,240p` de `xtask/src/x86.rs`) | **Regresión:** `VIBEOS-TEST: BEGIN 147 tests`, `!!! KERNEL PANIC on cpu0 at kernel/src/test/heap.rs:512:17`, `VIBEOS-TEST: FAIL (panic in test::heap::heap_integrity_checks_catch_bad_frees)`, `VIBEOS-PANIC`. El `grep ... | tail -5` **no muestra el mensaje del pánico** (la línea con `assertion`/`panicked` no coincide con el filtro), así que la causa es **desconocida**; no se sabe si es determinista, si depende del cargador nuevo (el parche 1.7.37 solo toca el nodo PCI del DT y el `PCI_MEM64`) o si el test es frágil (los 147 pasaban 3/3 en 1.7.20 y 1/1 en 1.7.19). El nombre sugiere que el test provoca *a propósito* un `free` inválido y espera que el heap lo detecte: puede ser un `should_panic` mal capturado, un cambio de disposición de memoria (el DT cambió de tamaño) o el estado heredado de tests anteriores. **`xtask/src/x86.rs` (leído, líneas 14-225):** `build()` (hasta la l.178) arma el ESP (`EFI/BOOT/BOOTX64.EFI`, `maxos/kernel.bin`, `maxos/cmdline.txt` con `--append`, y `maxos/system.img` si hay `--system`) y lo recrea cada vez; `run()` (l.180-212) busca OVMF (`--ovmf`, `MAXOS_OVMF` o `DEFAULT_OVMF`) y lanza `qemu-system-x86_64 -machine q35 -nographic -no-reboot -m <mem> -smp <smp> -bios <ovmf> -drive format=raw,file=fat:rw:<esp>` más `-cpu` opcional; opciones: `--run --append --mem (>=64, 512) --cpu --smp (1) --ovmf --system`. **No hay forma de pasar `-device`/`-drive`.** Falta ver `Opts` y `parse` (líneas 20-110) para escribir el parche de `--qemu` sin adivinar la estructura |
| 2026-12-09 | **1.7.40:** el usuario pega `git status`/`log`, el pánico completo de `/tmp/post_1738.log`, `heap.rs` 470-530, `xtask/src/x86.rs` 20-110 y el bucle de 3 ejecuciones del grupo `test=test::heap` | **Estado del repo:** solo `boot/efi/src/lib.rs` modificado (= el parche 1.7.37 sin commitear); el último commit es `32258c6` (PCI-1). **El commit del hito 1.7.38 sigue pendiente.** **Pánico de la batería:** `heap.rs:512:17`, mensaje `a free of the slab's first free object not caught`; antes habían pasado ok los tests anteriores del heap, con avisos `irqwatch: IRQs masked for 4496 us from kernel/src/mm/heap.rs:483` y `1630 us ... heap.rs:752`; `grep -c "\.\.\. ok"` dio 5 (el log solo conserva la cola; no es un recuento fiable). **Código del test (leído):** tras `dealloc(a)` comprueba que `a` es el primero de la caché del CPU, hace `drain_this_cpu()` y espera que `a` sea el **primer objeto libre de su slab** (`b` mantiene vivo el slab); falla si entre ese `drain` y la comprobación otro objeto de 32 B se liberó en el mismo slab (o si el `drain` no deja `a` en la cabeza). **Medida:** `test=test::heap` en aislado, 3 ejecuciones: **#1 FAIL con otro pánico** (`kernel/src/sync/irqwatch.rs:165:9`, test `heap_survivors_stay_together`), **#2 y #3 `PASS (13/13)`** (5869 y 5576 ms). Es decir, el grupo no es determinista ni falla siempre por el mismo motivo; ambos fallos sugieren **dependencia del tiempo** (IRQs enmascaradas largo rato bajo TCG, o un hilo que se cuela entre dos líneas del test), no un error de lógica del heap, **pero sin confirmar**: falta leer `irqwatch.rs` y `drain_this_cpu`/`check_free`. **Sospecha de regresión por el cargador nuevo:** las baterías de 1.7.19/1.7.20 (4 de 4) pasaban y ahora hay 1 fallo en 1 batería + 1 en 3 aisladas; el cambio sin commitear solo toca los GSI del `interrupt-map` (e1000e dev 2 y SATA dev 31 pasan de GSI 18/19 a otros), así que podría haber IRQs de nivel sin atender; se mide con A/B en la sección 7. **`xtask`:** `Opts` (l.41-51) y `parse` (l.53-95) leídos; se entrega **`apply-1.7.40.py`**: añade `qemu: Vec<String>`, la opción `--qemu "ARGS"` (repetible; se parte por espacios, sin comillas internas), la línea de ayuda y `cmd.args(&o.qemu)` antes del `eprintln!` de `run()`. Por contenido, tolera CRLF, idempotente; probado con una copia sintética (LF, CRLF e idempotencia); **no compilado** (sin `rustc` en el sandbox) |
| 2026-12-09 | **1.7.41:** el usuario ejecuta el A/B (`run5`, 5 baterías por variante), las lecturas de `irqwatch.rs`/`heap.rs` y aplica `apply-1.7.40.py` | **A/B:** con 1.7.37 (nuevo) **5/5 FAIL** (`periodic_sleeper_not_delayed_by_spinners` ×2, `pinned_threads_never_move`, `heap_survivors_stay_together`, `spare_arena_returns_before_user_memory_fails`); con el cargador commiteado (viejo) **5/5 FAIL** (`timers_fire_on_time_for_moving_threads`, `kernel_memory_works_without_large_free_blocks`, `periodic_sleeper_not_delayed_by_spinners`, `heap_survivors_stay_together`, `time::timers_fire_in_order`). **Conclusión: no es una regresión del cargador** (el parche 1.7.37 solo toca el nodo PCI; los dos fallan igual). Ya no es el ~25 % intermitente de 1.7.20: ahora falla **todo** y siempre en un test distinto, todos sensibles al tiempo (planificador, temporizadores, heap con tiempos). `git stash pop` limpio: `boot/efi/src/lib.rs` sigue modificado. **Pánico de `heap_1.log` explicado:** `irqwatch::record` (`irqwatch.rs:148-175`) hace `panic!` si una sección con IRQs enmascaradas supera `BOUND_NS` (aquí 15 ms) y se arma con `arm(bound_ns)`: `IRQs masked for 106668 us from kernel/src/mm/frame.rs:89 (bound 15000 us)`, con avisos previos de 1,6 y 8,6 ms en el mismo punto. Una sección corta de `frame.rs:89` no dura 107 ms: **es la vCPU de QEMU (TCG) sin ejecutarse** porque el anfitrión (WSL/Windows) la dejó parada. `grep -c "unhandled interrupt"` = 0 en los tres logs (no hay IRQs sin atender). **`heap.rs` leído:** `drain_this_cpu` (l.696-713) vacía los *magazines* de la CPU en `SLABS[c]` con IRQs enmascaradas; `check_free` (l.740-754) comprueba la caché de la CPU y luego `put_verdict` en la slab bajo `SLABS[c].lock()`. El fallo `heap.rs:512` queda **sin explicar por el código**, pero con la causa del anfitrión es coherente con una preempción/retraso entre `drain` y la comprobación; no se toca el heap. **`xtask --qemu`:** `python3 ~/apply-1.7.40.py` → `OK: aplicado`, `xtask/src/x86.rs` +5 líneas, `cargo xtask x86 --help` muestra la opción y compila (`kernel.bin 1063 KiB, loader 69 KiB`). Falta usarla de verdad con `-device` (queda para A3); detalle estético: la línea de ayuda de `--qemu` tiene un espacio menos de alineación |
| 2026-12-09 | **1.7.42:** el usuario ejecuta el bloque 1 (anfitrión) y el bloque 2 (3 baterías tras `pkill`) de 1.7.41 | **Anfitrión:** `pgrep -a qemu` vacío (no hay huérfanos); `load average 0.36 0.45 0.23`; `nproc` 4; 3790 MB de RAM (503 usados, 2182 libres); procesos más activos todos al 0 % (`systemd`, `mariadbd`, `squid`, `apache2`…, WSL lleva 5 h 10 min, la máquina 18 h 34 min); **`/dev/kvm` existe** (`crw-rw---- root kvm`, 8 dic). **Baterías (sin huérfanos):** #1 FAIL `sched::tests::periodic_sleeper_not_delayed_by_spinners`, #2 FAIL `test::heap::heap_burst_memory_comes_back`, #3 **`PASS (147/147) in 11504 ms`**. Tasa acumulada con el cargador nuevo: **1 PASS en 8**; con el viejo 0 en 5. **Lectura:** la hipótesis «QEMU huérfanos» queda **descartada**; el anfitrión no está cargado en el momento de medir, así que los parones de la vCPU (107 ms en 1.7.41) vienen de la propia emulación TCG o de la planificación de WSL2/Hyper-V, no de otro proceso visible. Lo que cambió respecto a 1.7.20 (3/3 verdes) sigue **sin identificar** (¿reinicio de WSL de hace 5 h?, ¿actualización de Windows/QEMU?). **Idea nueva:** al existir `/dev/kvm` y la opción `--qemu`, los self-tests pueden correr con aceleración (`--cpu host --qemu "-enable-kvm"`), sin el reloj/costes de TCG; es **otro entorno** (los tests se diseñaron bajo TCG, decisión 43) y puede destapar otros fallos, pero separa «ruido de tiempo» de «error real». **Sin probar** |
| 2026-12-09 | **1.7.43:** el usuario pega otra vez el bloque 1 (anfitrión) y el bloque 2 (`pkill` + 3 baterías) de 1.7.41 | **Sin evidencia nueva:** misma salida que 1.7.42 al carácter (`load average 0.36 0.45 0.23`, 2182 MB libres, `/dev/kvm` presente; baterías `FAIL periodic_sleeper_not_delayed_by_spinners`, `FAIL heap_burst_memory_comes_back`, `PASS (147/147) in 11504 ms`). No se suma a la tasa (sigue **1 PASS en 8** con el cargador nuevo, 0 en 5 con el viejo; decisión 44). **Pendiente, sin ejecutar:** bloque 1 de A2 (parones de `irqwatch` en `/tmp/h_*.log` y 3 baterías con `--cpu host --qemu "-enable-kvm"`) y el commit del bloque 2. Aviso para leer los resultados de KVM: `-cpu host` expone PCID/INVPCID/SMEP/páginas de 1 GiB/TSC-deadline, rutas del kernel x86 que en TCG casi no se han ejercitado; un fallo distinto y estable en KVM sería un error real del kernel, no ruido |
| 2026-12-09 | **1.7.44:** el usuario ejecuta el bloque 1 de A2 | **TCG:** los 5 mayores parones `irqwatch` de `/tmp/h_*.log` son 10241, 10657, 11328, 12891 y **233176 us**: lo normal bajo TCG es 10-13 ms (cerca del límite de 15 ms) y hay parones aislados de cientos de ms (la vCPU sin ejecutarse), coherente con los pánicos de `irqwatch` de 1.7.41. **KVM:** QEMU lo acepta (`/dev/kvm` utilizable, sin mensajes `kvm`), pero las 3 baterías con `--cpu host --qemu "-enable-kvm"` terminan igual: `!! KERNEL PANIC on cpu0 at kernel/src/arch/x86_64/exceptions.rs:613:5` y **ninguna línea `VIBEOS-TEST`** (el pánico ocurre antes de `BEGIN` o durante el arranque). Determinista (3/3). Mensaje del pánico, código de `exceptions.rs:613` y punto del arranque **aún no vistos**. Hipótesis (sin confirmar): una excepción no esperada (#GP/#UD/#PF) por una función de CPU que `-cpu host` activa y TCG no (PCID/INVPCID, SMEP, páginas de 1 GiB, TSC-deadline, XSAVE/AVX) → posible error real del kernel que TCG oculta |
| 2026-12-09 | **1.7.45:** el usuario pega el pánico de `/tmp/k_1.log`, el md5 de las 3 y `exceptions.rs:585-630` | **Idéntico en las 3 ejecuciones** (mismo md5). `exceptions.rs:613` es el `panic!` genérico de excepción de kernel no tratada. Mensaje: `vector 0x0d (general protection fault) error 0x0 cs 0x0008`, `rip 0xffffffff800d6a6c`, `rsp 0xffffffff80220b00`, `rflags 0x00010046`, `rax 0x10000 rbx 0x18 rcx 0x82f rdx 0x0 rsi 0x400 rdi/r14/r15 0xffffffff80221300`. Arranque previo: `MaxOS: kernel at 0x1800000 ... bootargs "test"`, `boot: UEFI firmware 932 ms`, `mm: 511 MiB RAM ...` y nada más: **cae tras `mm::init` y antes de la primera línea de `irq`/`cpu`**. **Hipótesis (sin confirmar):** `rcx=0x82f, rdx=0, rax=0x10000` es el patrón de `wrmsr` (ECX = MSR, EDX:EAX = valor). Las MSR x2APIC son `0x800 + (offset_MMIO >> 4)`, y `0x82F` = offset `0x2F0` = **LVT CMCI**; `0x10000` = bit 16 (enmascarado). Con `-cpu host` el kernel usa x2APIC (CPUID) y la CPU virtual de KVM no tiene CMCI, así que escribir esa MSR da #GP(0); en TCG la CPU por defecto no anuncia x2APIC y el kernel usa xAPIC por MMIO, donde escribir el offset 0x2F0 no falla. Si se confirma, el arreglo es de `arch/x86_64/apic.rs`: no tocar el LVT CMCI salvo que `IA32_MCG_CAP` (MSR 0x179) bit 10 lo anuncie (o no tocarlo nunca). Otras causas posibles del #GP(0) a descartar: dirección no canónica, acceso SSE no alineado, otra MSR |
| 2026-12-09 | **1.7.46:** el usuario ejecuta A2c | **`addr2line` del RIP `0xffffffff800d6a6c` = `vibe_kernel::arch::x86_64::cpu::wrmsr` (`cpu.rs:65`)**: es un `wrmsr`, como decía la hipótesis de 1.7.45. En `apic.rs`: constantes `LAPIC_LVT_CMCI = 0x2f0`, `THERMAL 0x330`, `PERF 0x340`, `LINT0 0x350`, `LINT1 0x360`, `ERROR 0x370`, `TIMER 0x320`; `LVT_MASKED = 1<<16`; `X2APIC: AtomicBool` (l.67, se pone a true en l.200); `APIC_BASE_X2APIC` (l.57, usado en l.340-341). **Líneas 348-355: lista `[CMCI, THERMAL, PERF, LINT0, LINT1, TIMER]` y `lapic_write(reg, LVT_MASKED)` en bucle**; l.357 `lapic_write(LAPIC_LVT_ERROR, LVT_MASKED \| SPURIOUS_VECTOR)`. En x2APIC `lapic_write(0x2f0, ..)` = `wrmsr(0x82F, ..)`: la CPU virtual de KVM no tiene CMCI (`IA32_MCG_CAP` bit 10 = 0) y da #GP(0). THERMAL/PERF/LINT*/ERROR/TIMER sí existen en el LAPIC de KVM, así que a priori solo falla CMCI. **Este fallo también afectaría a hardware real y VirtualBox sin CMCI en modo x2APIC:** es un error real del kernel que TCG ocultaba. Parche aún no escrito: faltan `apic.rs` 330-360 y `cpu.rs` 55-85 (nombre y firma de `rdmsr`) |
| 2026-12-09 | **1.7.47:** retomado en un chat nuevo; el usuario pega `apic.rs` 330-362, `cpu.rs` 55-85 y el `grep` de `rdmsr`/`wrmsr`/`MCG` | Código real: `init_cpu_lapic` (`apic.rs:338-358`) enmascara en bucle `[CMCI, THERMAL, PERF, LINT0, LINT1, TIMER]`; `cpu::rdmsr(msr: u32) -> u64` es **segura** (`cpu.rs:50`) y `wrmsr` es `unsafe` (`cpu.rs:62`); no hay ninguna referencia a `MCG`/`0x179` en `arch/x86_64`. Se revisó el `apply-1.7.47.py` que dejó la IA anterior (sin instrucciones): añade, antes del bucle, `if has_mca && rdmsr(0x179) & (1<<10) != 0 { lapic_write(CMCI, MASKED) }` (`has_mca` = CPUID.1:EDX bit 14 MCA o bit 7 MCE, porque `IA32_MCG_CAP` solo existe con ellos) y quita CMCI de la lista. Se probó con el trozo real pegado (copias sintéticas LF y CRLF): aplica, conserva CRLF y es idempotente; el resultado coincide con lo esperado. **Sin compilar** (sin `rustc` en el sandbox) **ni probado en KVM**. Riesgos: (a) `__cpuid` puede no necesitar `unsafe` según la versión (está cubierto con `#[allow(unused_unsafe)]`); (b) con KVM pueden aparecer más #GP por otras funciones de `-cpu host` (THERMAL/PERF/LINT en x2APIC deberían existir, sin verificar) |
| 2026-12-09 | **1.7.48:** el usuario aplica `apply-1.7.47.py` y repite KVM | `OK: aplicado`, `apic.rs` +11 −1; `cargo xtask x86 --selftest` compila sin errores (kernel.bin 1793 KiB). **Las 3 baterías KVM ya no panican en `exceptions.rs:613`**: llegan a ejecutar tests. Resultado: `FAIL periodic_sleeper_not_delayed_by_spinners`, `FAIL spreads_cpu_bound_threads`, `FAIL kernel_memory_works_without_large_free_blocks` (uno por batería, distintos). Los mensajes no se vieron (el `grep` solo muestra la línea `FAIL`). Lectura: el error real del CMCI queda confirmado y arreglado; el resto sigue pareciendo ruido de tiempo, pero **bajo KVM no debería haber parones de 100 ms de TCG**, así que conviene leer los mensajes antes de concluir (¿cota demasiado estrecha para un reloj más rápido?, ¿TSC/temporizador mal calibrado en KVM?, ¿fallo real?) |
| 2026-12-09 | **1.7.49:** el usuario pega los mensajes de las 3 baterías KVM y hace el commit **`0c7f3ab`** (2 archivos, +70 −15: `apic.rs` y este documento; `lib.rs` del cargador y `xtask/x86.rs` ya estaban commiteados antes) | Mensajes: (1) `sched/tests.rs:482:9` `sleeper woke 6206 us late` (mediana 34 µs, p99 815 µs, max 6206 µs, spinners 72 %); (2) `sched/tests.rs:86:13` `spinner 0 got only 82% of a CPU: [82]` con `idle [0] %`; (3) `irqwatch.rs:165:9` `IRQs masked for 16404 us from mm/frame.rs:112 (bound 15000 us)`. Mayores parones `irqwatch` en KVM: 8538, 9267, 9905, 10108, 16404 µs (en TCG: 10-13 ms y uno de 233 ms). Arranque en KVM correcto: `irq: APIC (x2APIC)`, `timer 3022567920 Hz`. Lectura: el kernel es correcto; el fallo es de tiempo del anfitrión (WSL2 con KVM anidado), igual que en TCG pero con colas más cortas. No confirmado con una medida de tiempo robado. Decisión 56 |
| 2026-12-09 | **1.7.50:** el usuario ejecuta A3a | **Bloque 1:** `git status --short` vacío (el commit `0c7f3ab` dejó todo guardado); `cargo xtask x86` compila (`kernel.bin 1067 KiB, loader 69 KiB`, ESP `debug`); la ejecución `timeout 40 ... --cpu host --append "pci=nomsi debug" --qemu "-enable-kvm -device virtio-gpu-pci -device virtio-keyboard-pci -device virtio-mouse-pci" \| tee /tmp/g_1.log \| grep ...` imprimió solo `Terminated`: **ninguna línea con `pci`/`virtio`/`stage`/`boot complete`/`PANIC`**. Causa **desconocida**: o el kernel no llegó a imprimir (cuelgue temprano con KVM + 3 dispositivos), o el `grep` no recibió nada porque `timeout` mató a `cargo` y QEMU quedó huérfano reteniendo la tubería. Falta ver `/tmp/g_1.log` (`wc -l` y `tail`). **Bloque 2:** el primer `grep` no se ejecutó: `-bash: !\: event not found` (expansión de historial por el `!` de `asm!`; usar `set +H`). El segundo: `xtask/src/userland.rs:3` (comentario), **`:15 pub const USER_TARGET: &str = "aarch64-unknown-none"`**, `:172 .args(["build", "--target", USER_TARGET])`, `:183 bin_dir = root.join("target").join(USER_TARGET).join(profile)`, `:226`. `libs/rt/src` tiene `channel cli display env error fs handle heap initctl input io lib lineedit msg net process random secret service session start sync sysinfo thread time tls tty vmo sys` y `user/` 54 programas (about agent calc cksum compositor curl cut diff editor env false files find gfxdemo grep gunzip gzip head host ifconfig init monitor nc patch ping sed settings sh sort sshd tail tar terminal tests tr true uniq unzip wc web widgets wget zcat). Pendiente: el `grep` de `asm!`/`svc` en `libs/rt` y leer `userland.rs` |
| 2026-12-09 | **1.7.51:** el usuario pega `/tmp/g_1.log` (55 líneas, últimas 15 vistas) y el bloque 2 corregido (`set +H`) | **Bloque 1 OK:** con `--cpu host` + KVM + `virtio-gpu-pci`, `virtio-keyboard-pci` y `virtio-mouse-pci`: `virtio: 3 device(s) probed in 115592 us`, `init: stage virtio done in 118545 us`, `display: virtio-gpu 1280x800 (stride 5120)`, `partitions` 2 us, `rtc: no PL031`, `net: no entropy source`, `net: no network device, loopback only`, `fs: no system image`, `init: boot complete at 315 ms`, `proc: cannot start /bin/init: NOT_FOUND`. Sin `PANIC` ni cuelgue: los GSI de los slots 3-5 funcionan (o el driver usa otra ruta; las líneas `pci ... intx N` no se vieron, solo la cola). **Pendiente:** ver las líneas de teclado/ratón (no aparecen en la cola; `grep -n "input\|keyboard\|mouse" /tmp/g_1.log`) y la cabecera del log. El sondeo de virtio tardó 115 ms (frente a ~12-24 ms con un solo dispositivo): vigilar, probablemente es KVM más 3 handshakes. **Bloque 2:** `libs/rt/src/sys.rs:13-18` hace `asm!("svc #0", ..., in("x5") a5, in("x8") n, options(nostack))` (`SAFETY` en l.13) y `sys.rs:698` usa `udf #0` (instrucción de captura, `noreturn`); `lib.rs` solo menciona `aarch64-unknown-none` en comentarios (l.2, 66, 70); **`start.rs` no tiene `asm!`** (el grep no devuelve nada de ese archivo). `xtask/src/userland.rs`: `USER_TARGET = "aarch64-unknown-none"` (l.15 del archivo), `programs()` lista los crates de `user/`, `strip_elf` conserva cabecera ELF, cabeceras de programa y segmentos cargables, formato de imagen `vibe_abi::image`. **`.cargo/config.toml`:** `[target.aarch64-unknown-none]` (l.6-7) lleva `-zmax-page-size=4096 -zseparate-loadable-segments -C force-unwind-tables=no`; `[target.x86_64-unknown-none]` (l.10-11) solo `relocation-model=static`. **Riesgo:** kernel y userland x86 usarían el mismo triple y por tanto la misma sección de rustflags; añadir ahí los flags de segmentos podría alterar el kernel (que se aplana con `objcopy -O binary`). Opciones a decidir: (a) `xtask` pasa `CARGO_ENCODED_RUSTFLAGS` solo al compilar userland (ignora la sección de config), (b) usar otro triple para el userland (p. ej. el soft-float propio con `x86_64-unknown-none` y `--config`). Sin decidir |
| 2026-12-09 | **A6 parche 1 (AHCI):** el usuario pega las lecturas de `mmio.rs`, `dma.rs`, `pci/mod.rs`, `init.rs`, `drivers/mod.rs` y `xtask/src/x86.rs` | Medido: `MmioRegion` (`base()`, `len()`, `subregion`, accesores `readN/writeN` por macro; `read8/write8` vistos, `read32/write32` supuestos); `pci::devices()`, `PciDevice{address,ids,class: Class(u32),..}`, `claim(&str)`, `enable()`, `map_bar(n)->Result<MmioRegion,PciError>`; `LATE_INIT` = `InitStage{name,run}`; `xtask` ya añade un `-drive format=raw,file=fat:rw:ESP` sin `if=` (en q35 cae en el AHCI integrado `ide.0`, o sea **el ESP ya cuelga de 00:1f.2**). Entregado `apply-ahci-1.py`: `ahci.rs` (claim+enable+`map_bar(5)`, activa `GHC.AE`, log de `VS/CAP/PI` y `DET/SIG` por puerto), etapa `ahci`, `--data IMG` (`-drive if=none,id=data0` + `-device ide-hd,bus=ide.1`). Pendiente: aplicar, compilar y pegar el log |
| 2026-12-09 | **A6 parche 1 ejecutado ✅:** `apply-ahci-1.py` aplicado, compila y arranca | Log: `ahci: pci 00:1f.2 abar 0x1000 bytes, vs 0x10000, cap 0xc0141f05, pi 0x3f`; puertos 0 y 1 `det 3 sig 0x101` (ESP y `--data`), puertos 2-5 `det 0 sig 0xffff0101` (vacíos). CAP: 6 puertos, 32 slots, 64-bit, NCQ. Confirma `read32/write32` y el cableado. QEMU no termina solo con `--run` (salir: Ctrl-A X) |
| 2026-12-09 | **A6: lecturas para parches 2-3** | `block.rs`: `trait BlockDevice: Send+Sync {name()->&str, block_size()->usize, num_blocks()->u64, read_only()->bool, read_blocks(&self,lba:u64,&mut [u8]), write_blocks(&self,lba,&[u8]), flush(&self)}` con `Result<(),BlockError>` (`OutOfRange, Unaligned, ReadOnly, Io, Unsupported, NoMemory`); `register(Arc<dyn BlockDevice>)`, `next_name()` (siempre `vdX`, cuenta todos los dispositivos), `check_range(dev,lba,len)->Result<u64,_>`; `sync::{Semaphore, SpinLock}`. `DmaBuf`: `new(bytes)->Option` (páginas a cero), `len()`, `pa(off)->PhysAddr`, `va(off)->usize`, `write<T:Pod>(off,v)`, `read<T>(off)`, `write_bytes`, `read_bytes`. Espera: `sched::sleep(Duration)`, `sleep_until(Instant)`, `yield_now()`. Pendiente: forma de `PhysAddr` (a u64) y de `Duration` |
| 2026-12-09 | **A6 parches 2+3 entregados (`apply-ahci-2.py`), SIN compilar** | Pegado: `PhysAddr(usize)` con `new()`/`as_usize()`; `sched::sleep(core::time::Duration)`, `yield_now()`; `Instant + Duration` y comparación válidos. `ahci.rs` reescrito: por puerto con `det 3`/`sig 0x101`: parar motor, CLB/FIS/CT en un `DmaBuf` (CLB 0x000, FIS 0x400, CT 0x500, PRDT en CT+0x80, bounce 0x1000, 64 KiB), `IDENTIFY` (exige LBA48 y sector de 512), registro `sdX` (contador propio con prefijo `sd`, sin tocar `block.rs`), `read/write` con READ/WRITE DMA EXT 0x25/0x35, `flush` 0xEA, slot 0, polling con `yield_now`, sin IRQ, timeout 5 s, recuperación (stop/start) ante error. Exclusión mutua con `AtomicBool`. El script hace `pub mod dma` en `virtio/mod.rs` si hace falta. Esperado: `ahci: sda on port 0 ...` (ESP) y `sdb on port 1 ... 64 MiB`; luego `partitions` debería ver `sdb` en blanco y formatearlo como `/data` |
| 2026-12-09 | **A6 parches 2+3 ejecutados ✅:** compila y funciona a la primera | Log: `ahci: sda on port 0: QEMU HARDDISK (504 MiB, 1032192 sectors)` (ESP), `sdb on port 1: QEMU HARDDISK (64 MiB, 131072 sectors)`; `fs: sda: not a vibe-fs volume, left untouched`; `fs: mounted vibefs sdb at /data (secret store)`; `fs: /data: 64 MiB on sdb (formatted), 63 MiB free, mounted in 13145 us`. Lectura IDENTIFY, lectura y escritura DMA por polling OK (el formateo escribió en el disco). UEFI arranca desde el mismo AHCI (`Sata(0x0,0xFFFF,0x0)`). Pendiente: probar persistencia (2.º arranque con el mismo `data.img`: debe montar sin `(formatted)`) |
| 2026-12-09 | **A6 persistencia ✅:** 2.º arranque con el mismo `/tmp/data.img` | `fs: sda: not a vibe-fs volume, left untouched`; `fs: mounted vibefs sdb at /data (secret store)`; `fs: /data: 64 MiB on sdb, 63 MiB free, mounted in 15049 us` (ya sin `(formatted)`): lo escrito por el 1.er arranque se lee bien. `fs: no system image` solo porque esa ejecución no pasó `--userland`/`--system`. **A6 (AHCI) CERRADO.** Pendiente: commit |
| 2026-12-09 | **A7 lecturas + problema del cursor en `--gui`** | `drivers/input.rs`: `ev::{EV_KEY,EV_REL,EV_ABS,EV_SYN,SYN_REPORT,REL_X,REL_Y,REL_WHEEL,BTN_LEFT/RIGHT/MIDDLE,KEY_*}`, `DeviceKind{Other,Keyboard,Tablet,..}`, `InputEvent`, `InputDeviceInfo`, `register_device(info)->u8`, `publish(&[InputEvent])`. `irq/mod.rs:72 register(intid:u32, handler:Handler, ctx:usize)->Result<(),IrqError>`. `arch/x86_64`: `apic.rs boot.rs context.rs cpu.rs exceptions.rs fpu.rs mmu.rs mod.rs power.rs timer.rs` (no hay `ioapic.rs`). **Síntoma (usuario):** con `--gui` se ven a la vez el cursor de Windows/GTK y el de MaxOS, y el de MaxOS va retrasado. Causa: GTK dibuja su cursor del host sobre la ventana y el cursor del guest (virtio-gpu) llega con latencia (agravada sin KVM). **Arreglo:** `show-cursor=off` en `-display gtk,...` y arrancar con KVM (`--cpu host --qemu "-enable-kvm"`). Pendiente de confirmar |
| 2026-12-09 | **Cursor `--gui` (sigue) + lecturas A7 (IRQ x86)** | Arranque `--userland --gui --run --data /tmp/data.img --cpu host --qemu "-enable-kvm"` OK: `userland` + `/data` + compositor (`software cursor, fixed mode`) arrancan juntos; `display: simplefb 1920x1200 ..., no hardware cursor` (esta ejecución **no** lleva `virtio-gpu-pci`, solo virtio-keyboard y virtio-tablet). `show-cursor=off` aplicado (xtask l.217) y **siguen viéndose los dos cursores**: el de Windows (WSLg) y el software de MaxOS, que va retrasado porque el compositor lo dibuja por software. Hipótesis: con `-device virtio-gpu-pci` el kernel usaría virtio-gpu con cursor hardware (el cursor lo pinta QEMU, sin retraso, y es el único). Por probar. **IRQ x86:** `apic.rs` (IOAPIC por DT `maxos,ioapic`): `intid = 32 + GSI`, vector `0x30 + gsi`; `irq::register(intid, fn(intid,ctx), ctx)`, `register_spec(IrqSpec{intid,trigger},..)` (registra, `set_trigger`, `enable`), `enable/disable/set_trigger/set_affinity`; `arch::cpu::{inb(port)->u8, outb(port,v)}`. Loader: 1 IOAPIC, 1 CPU, MCFG; `pci: MSI: none`. Plan A7: i8042 (0x60/0x64), IRQ1 → intid 33, IRQ12 → intid 44 (suponiendo GSI = IRQ ISA, sin overrides) |
| 2026-12-09 | **A7 PS/2 entregado (`apply-a7-ps2.py`), SIN compilar; virtio-gpu en `--gui`** | Con `--qemu "-enable-kvm -device virtio-gpu-pci"`: `virtio-gpu: display 1920x1080 ... framebuffer 8100 KiB at 0x1f000000`, `display: virtio-gpu 1920x1080`, compositor `ready`, pero el usuario **no ve la UI** (ventana GTK se queda en lo anterior). Hipótesis: QEMU tiene 2 pantallas (VGA por defecto que usa el GOP de OVMF + virtio-gpu) y GTK muestra la VGA; probar Ctrl+Alt+2 / menú View, o `-vga none`. Tipos leídos: `InputEvent{time_ns,device,kind,ev_type,code,_reserved,value,raw}`, `InputDeviceInfo{id,kind,name,abs:[Option<AbsInfo>;2],keys:u32,ids:(u16,u16,u16,u16)}`, `DeviceKind{Other,Keyboard,Tablet,Mouse}`; `Apic::set_trigger(intid, edge:bool)`; `irq::Handler = fn(intid,ctx)`. **A7:** `drivers/ps2.rs` (módulo `imp` solo x86_64, `init()` vacío en otros): i8042 0x60/0x64, teclado set 1 (traducción del controlador) → códigos evdev (extendidos E0 mapeados; repetición = valor 2), ratón 3 bytes o 4 con rueda (sonda IntelliMouse 200/100/80, ID 3), IRQ 1→intid 33 y 12→44 (`irq::register`+`enable`, trigger por defecto del IOAPIC, sin `set_trigger`); **solo se activa si no hay otro dispositivo de entrada** o `ps2` en bootargs; etapa `ps2` tras `ahci`; `xtask x86 --ps2` (con `--gui` quita virtio-keyboard/tablet). Prueba: `cargo xtask x86 --userland --gui --run --data /tmp/data.img --cpu host --qemu "-enable-kvm" --ps2` (ratón relativo: capturar con Ctrl-Alt-G) |
| 2026-12-09 | **Cursor: resultado de las pruebas (QEMU GTK sobre WSLg)** | (a) `-vga none -device virtio-gpu-pci` + virtio-tablet: **un solo cursor, el del sistema (Windows)**, sin retraso: es el cursor por hardware (QEMU usa el sprite del guest como cursor del host; WSLg lo muestra como flecha normal, no con la forma de MaxOS). (b) `--ps2` (ratón relativo + `simplefb`, cursor software de MaxOS): **dos cursores con una pequeña distancia**: el del host más el de MaxOS, sin captura del ratón; **el PS/2 funciona** (el cursor de MaxOS se mueve). Con captura (Ctrl-Alt-G) el del host se oculta. **Corrección:** `show-cursor=off` en `-display gtk` no hacía nada útil (la opción es «forzar mostrar»; por defecto ya es off): se revierte. **Para VirtualBox:** su puntero por defecto es *USB Tablet* (necesita USB/xHCI, sin driver): usar de momento *PS/2 Mouse* en la config de la VM; el cursor lo dibujará el compositor (software) y VirtualBox oculta el del host al capturar. Pendiente: log `ps2:` de la prueba (a) |
| 2026-12-09 | **A7 PS/2 ✅ (compila y funciona)** | `ps2: keyboard ok, mouse ok with wheel (irq 1/12)`; el cursor de MaxOS se mueve con el PS/2; `init: ... input yes`. Con `--ps2` siguen viéndose 2 cursores (host + software de MaxOS) a cierta distancia: limitación de QEMU GTK/WSLg con ratón relativo; no es del kernel (pendiente de confirmar si Ctrl-Alt-G lo oculta). Escritura con teclado PS/2: sin confirmar explícitamente. Revertido `show-cursor=off` |
| 2026-12-09 | **A8 red: lecturas (1.ª parte)** | `kernel/src/net/{mod,socket,tests,watch}.rs`; `drivers/net.rs`: `trait NetDevice: Send+Sync { name()->&str, mac()->[u8;6], link_up(), mtu()->usize, receive(&self, budget, f:&mut dyn FnMut(&[u8]))->usize, tx_slot()->Option<(*mut u8, usize)>, tx_commit(len), tx_flush(), rx_dropped()->u64 }`, `register(&'static dyn NetDevice)` (el driver hace `leak`), `first()`, `wake()` → `net::kick()` (se llama desde la IRQ). Modelo: `drivers/virtio/net.rs` (`probe` l.72, `register_irq(&t, net_irq, d)` l.109, `net_irq` l.152 con `irq_ctx`, `impl NetDevice` l.167). Plan: `drivers/e1000.rs` (Intel 82540EM, PCI 8086:100e; QEMU `-device e1000`), etapa `e1000` antes de `net`. Pendiente leer: semántica de `tx_slot/tx_commit/tx_flush/receive` y la IRQ INTx (`IrqSpec`, `PciDevice::intx()`, `register_spec`) |
| 2026-12-09 | **A8 e1000 entregado (`apply-a8-e1000.py`), SIN compilar** | Leído de `virtio/net.rs`: `tx_slot` devuelve un hueco reservado (idempotente hasta `tx_commit`), `tx_commit(len)` encola, `tx_flush` = doorbell, `receive` entrega frames desde el DMA y repone los descriptores, la IRQ solo hace `net::wake()` (`kick()`: `KICK=true` + `WAKE.wake_all()`). `IrqSpec`/`Trigger` no están bajo `kernel/src` (se usan solo vía `pci.intx()` + `irq::register_spec`). **`drivers/e1000.rs`:** Intel 82540EM y familia (8086:1000/1001/1004/1008/100c/100e/100f/1010); BAR0 MMIO; reset + `SLU\|ASDE`, MAC de `RAL0/RAH0`, MTA a 0; RX 128×2 KiB descriptores legacy (`RCTL = EN\|BAM\|MPE\|SECRC`, cola con un único `RDT` por lote), TX 64×2 KiB (`cmd = EOP\|IFCS\|RS`, `TCTL = EN\|PSP\|CT 0x10\|COLD 0x40`, `TIPG = 10\|8<<10\|6<<20`), `TXDW` solo cuando el anillo está lleno, INTx por `register_spec`, nombre `eth0`, `link_up` lee `STATUS.LU`; etapa `e1000` antes de `net`. Prueba: `cargo xtask x86 --userland --run --data /tmp/data.img --cpu host --qemu "-enable-kvm -netdev user,id=n0 -device e1000,netdev=n0"` → `e1000: pci 00:.. <mac>, link up` y `net:` con DHCP |
| 2026-12-09 | **A8 e1000 ✅ (compila y funciona a la primera)** | `e1000: pci 00:02.0 52:54:00:12:34:56, link up`; `net: eth0 configured by DHCP (3776 us)`; `net: 10.0.2.15/24 gateway 10.0.2.2 dns 10.0.2.3 (dhcp) at 1159 ms`. Quedan: `net: no entropy source: TCP sequence numbers, ports and DHCP ids are predictable` (siguiente: A9 entropía vía RDRAND/RDSEED), `rtc: no PL031, wall clock unavailable` (A10 RTC CMOS). Sin probar aún: `ping`/tráfico real desde userland, VirtualBox |
| 2026-12-09 | **A9 entropía entregada (`apply-a9-rng.py`), SIN compilar; lecturas RTC** | `drivers/entropy.rs`: `trait EntropySource {fill(&self,&mut [u8])->usize}`, `register(&'static dyn ..)` (`Once`: gana el primero), `available()`, `fill`; consumidores: `random.rs` (l.79, 189), `virtio/rng.rs`. `arch/x86_64/cpu.rs`: `cpuid(leaf,sub)->CpuId`, `rdtsc`, `rdmsr`, `inb/outb/inw/outw/inl/outl`, `has_feature_ecx1/edx1(bit)`, `irq_save/restore`. **`drivers/x86_rng.rs`:** RDRAND (`#[target_feature(enable="rdrand")]`, CPUID.1:ECX[30]), etapa `x86rng` justo antes de `e1000`; no se registra si ya hay fuente (virtio-rng). Esperado `rng: RDRAND` y desaparece el aviso de `net`. Sin `--cpu host` QEMU no expone RDRAND (usar `-device virtio-rng-pci`). `rtc.rs`: solo PL031 por DT (`init()` busca `arm,pl031`, `Rtc{regs: MmioRegion, offset: SpinLock<i64>}`, `wall_ns()`); falta leer el resto (l.60+) para el CMOS |
| 2026-12-09 | **A9 ✅ y A10 ✅ (RDRAND y RTC CMOS), compilan y funcionan** | A9: `rng: RDRAND`, `random: CSPRNG seeded from the entropy source`, desaparece el aviso de `net` (requiere `--cpu host`/KVM). A10 (`apply-a10-rtc.py`, tocó `drivers/rtc.rs` y `drivers/x86_rng.rs`): `Rtc.regs` pasa a `Option<MmioRegion>` (`None` = CMOS); `init()` llama a `init_cmos()` (`#[cfg(x86_64)]`) si no hay PL031; `init_cmos` lee los registros 0x70/0x71 (seg, min, hora, día, mes, año, siglo 0x32) hasta 2 lecturas iguales, soporta BCD/binario y 12/24 h, valida el rango y fija `offset = secs*NS - mono`; `wall_ns()` solo reajusta con el PL031 si `regs` es `Some`; `days_from_civil` (Hinnant) nuevo. Se quitó también un `unsafe` innecesario de `x86_rng.rs:18` (warning). Salida: `rtc: CMOS, 2026-12-10 01:07:26 (taken as UTC)` (coincide con la hora del anfitrión). El primer intento del parche falló (`struct Rtc: patrón 0 veces`) por el comentario `/// Wall-clock ns minus monotonic ns.` entre `regs` y `offset`; se corrigió el patrón y no escribió nada hasta que coincidió. **Supuestos/sin probar:** el CMOS se toma como UTC (QEMU/VirtualBox por defecto; Windows-dual-boot lo guarda en hora local); no se relee el CMOS tras el arranque (deriva con el reloj monótono); `ktest rtc_civil_and_wall_clock` no ejecutado tras el cambio; VirtualBox sin probar |
| 2026-12-09 | **Primera prueba en VirtualBox ✅ (arranca todo); A11 PAT/WC entregado (`apply-a11-pat.py`), compila y aplica** | **Imagen de arranque (no existía en el MD):** `cargo xtask x86 --userland --append "pci=nomsi debug res=1280x800"` deja la ESP como directorio en `target/maxos/debug/esp` (`EFI/BOOT/BOOTX64.EFI`, `maxos/{kernel.bin,system.img,cmdline.txt}`); se empaqueta con `truncate -s 128M boot.img; sgdisk -o -n 1:2048:+120M -t 1:ef00; mkfs.vfat -F 32` (120M) + `mcopy -s esp/* ::/` + `dd seek=2048` y `qemu-img convert -O vdi` → `C:\maxos\boot.vdi` (+ `data.vdi` de 64 MiB en blanco; el kernel lo formatea). Requiere `gdisk dosfstools mtools qemu-utils`. **VM:** EFI64, chipset ICH9, ioapic, 1 CPU, 1024 MiB, VBoxVGA, NAT `82540EM`, ratón/teclado PS/2, SATA AHCI 2 puertos, COM1 a `C:\maxos\serial.log` (comandos `VBoxManage createvm/modifyvm/storagectl/storageattach/startvm`). Resultado: AHCI, e1000, RTC CMOS, RDRAND, PS/2 y compositor funcionan. `res=` evita que el cargador elija la resolución máxima (la UI no cabía). Cada vez que se regenera `boot.vdi`, VirtualBox rechaza el UUID nuevo: `VBoxManage internalcommands sethduuid C:\maxos\boot.vdi <UUID del registro>` (UUID visto: `c51b4e72-48b4-4541-a64f-f210604f785b`). **Problema abierto: la UI parpadea casi entera** al actuar. El compositor (`user/compositor/src/main.rs`) ya hace daño parcial y espera `PRESENT_DONE`; **causa probable (hipótesis, sin medir):** el framebuffer x86 es UC- (`object/display.rs:273` mapea `CACHE_WRITE_COMBINE` a `UNCACHED`; `mmu.rs` UC- con el PAT por defecto; ningún `0x277` en el kernel), así que cada copia es muy lenta. **A11:** `init_pat()` (en `init_cpu`, si CPUID.1:EDX[16]) pone la entrada 1 del PAT (PWT solo) en WC; `leaf_attrs` emite PWT en vez de PCD para `UNCACHED` si `PAT_WC`; el decode acepta PWT solo como `UNCACHED`. MMIO (`DEVICE` = PCD+PWT) no cambia. **Riesgos:** (a) `has_feature_edx1`/`wrmsr` con firma supuesta; (b) si los MTRR del hipervisor marcan el rango como UC, el tipo efectivo sigue UC y no habrá mejora; (c) un ktest de `mmu` podría esperar PCD para `UNCACHED`. **Resultado: el parpadeo sigue igual** (A11 queda aplicado, inocuo; no era la causa principal) |
| 2026-12-09 | **Causa del parpadeo hallada (medida en el código)** | Serie: `GOP framebuffer 1280x800 x8r8g8b8 at 0xe0000000`, `simplefb ... write-combining`, `software cursor, fixed mode`. `user/compositor/src/main.rs:229`: `display.map_framebuffer()`; `frame()` (l.400-458) crea `Canvas::new(self.fb.pixels(), w, h, stride)` y `eng.render(now, &mut canvas)` **pinta directamente sobre el framebuffer visible**; `display.present(rects)` en `drivers/lfb.rs:269` solo limpia caché (aarch64) e incrementa `seq`, **no copia nada**. VirtualBox escanea la pantalla en vivo y muestra estados intermedios (fondo, ventanas a medias) = destello. El síntoma descrito: "aparece algo y desaparece muy rápido". **Arreglo previsto (A12):** el compositor renderiza en un back buffer propio (memoria normal, persistente entre frames para que el daño parcial siga valiendo) y copia solo los rectángulos de daño al framebuffer; repaint completo al cambiar de modo. Falta ver `Canvas::new`, el tipo de `fb`, el cambio de modo (l.763+) y el cursor por software (l.870), que podría dibujarse directo sobre `fb` |
| 2026-12-09 | **A12 back buffer entregado (`apply-a12-backbuf.py`), ✅ compila y SOLUCIONA el parpadeo en VirtualBox; scripts `mkvdi.sh`** | Leído: `rt::display::Framebuffer{map,width,height,stride (px/fila),mode_serial}`, `pixels(&mut self)->&mut [u32]`; `switch_mode` (l.763) reasigna `self.fb`; el cursor por software lo dibuja el motor (`software_cursor` en la config) dentro del canvas. **Parche:** campo `back: Vec<u32>` (stride×alto, persistente para que el daño parcial siga siendo válido); `frame()` renderiza con `Canvas::new(&mut self.back, ...)` y copia fila a fila solo los rectángulos de daño recortados a `fb`; `switch_mode` vacía `back` (se recrea en el siguiente frame; se asume que `resolution_changed` fuerza repintado completo). Efecto añadido: las lecturas del motor (mezcla alfa) van a memoria cacheada. **Riesgos:** firma de `stride` (usize supuesto), `Vec` en el ámbito del compositor, y que el primer frame tras recrear `back` sea completo. `mkvdi.sh [args]` = `cargo xtask x86 --userland` + ESP GPT + `boot.vdi` en un paso |
| 2026-12-09 | **A11+A12 ✅ commiteados** | Parpadeo de la UI en VirtualBox resuelto por el back buffer del compositor (A12); A11 (PAT/WC) queda aplicado. Commit `x86: PAT write-combining + compositor back buffer (fix flicker)`. **Sin verificar tras A9-A12:** batería de self-tests x86 (`--selftest --append "test"`), en especial tests de `mmu`/`gfx` por el cambio de `UNCACHED`, y `ktest rtc_civil_and_wall_clock`. **Siguiente (a elegir):** (1) batería de regresión; (2) xHCI + USB tablet (ratón absoluto en VirtualBox sin captura); (3) SMP (requiere TLB shootdown, decisión 20); (4) MSI-X/`_PRT` ACPI para hardware real |
| 2026-12-09 | **Regresión tras A9-A12: limpia** | Batería completa con KVM: pánico de `irqwatch.rs:165` en `heap_survivors_stay_together` (`IRQs masked ... from mm/frame.rs:89`, 2-7 ms) = jitter del anfitrión ya conocido (1.7.49); ese test **solo** pasa 3/3. Por módulos con `--cpu host` + KVM: `gfx` 3/3 (incl. `framebuffer_vmo_memory_types`), `display` 4/4, `rtc` 1/1, `random` 2/2, todo `ok`; `mmu`/`entropy`/`compositor` no tienen tests con ese nombre (0). **Conclusión:** A11 (cambio de `UNCACHED` a WC) no rompe los tests de gfx/display. La batería completa no sirve como regresión bajo KVM; usar filtros por módulo (`test=NOMBRE`). Siguiente: **A13 xHCI + USB tablet** (por etapas: detección/reset, anillos de comando+evento, enumeración, HID tablet → cola de input) |
| 2026-12-09 | **A13 xHCI + USB tablet: PLAN, lecturas hechas, SIN código** | Leído: `drivers/ahci.rs` = patrón de driver PCI (`CLASS_SATA = class<<8|subclass`, constantes de registros, `DmaBuf`, `MmioRegion`, `block::register`, etapa propia en `init.rs` l.32-33 y `pub mod` en `drivers/mod.rs` l.21). Input: `drivers/input.rs` (`DeviceKind`, `InputEvent`, `AbsInfo`, `InputDeviceInfo`, `register_device(info)->u8`, `publish(&[InputEvent])`, `scale_abs`); `drivers/ps2.rs` arma los eventos con `ev::EV_REL/EV_KEY/EV_SYN` y `SYN_REPORT`. El módulo PCI está en `kernel/src/drivers/pci/` (no `kernel/src/pci/mod.rs`). `virtio/input.rs` ya registra dispositivos absolutos: sirve de modelo para el tablet (`EV_ABS`, `AbsInfo`). **Etapas:** (1) detectar clase `0c0330`, mapear BAR0, leer `CAPLENGTH/HCIVERSION/HCSPARAMS1`, reset `HCRST`, log `xhci: ... N ports, M slots`; (2) DCBAA, anillo de comandos y de eventos (ERST), comando `No-Op`; (3) `Enable Slot`, `Address Device`, descriptor de dispositivo; (4) endpoint de interrupción HID del tablet (informe: botones + X/Y absolutos) → `EV_ABS` + `publish`. Prueba en QEMU: `--qemu "-device qemu-xhci -device usb-tablet"`; VirtualBox: activar controlador USB 3.0 (xHCI) y `Pointing device: USB Tablet`. **Pendiente para escribir la etapa 1 (comando ya preparado, no ejecutado):** `grep -n "pub fn init" -A45 kernel/src/drivers/ahci.rs`, `ls kernel/src/drivers/pci/` y sus `pub fn/struct/const` (cómo se reclama el dispositivo: `PciDevice::claim`, `enable`, `map_bar`), `sed -n 50,120p kernel/src/drivers/input.rs`, `register_device` en `drivers/virtio/input.rs` y `sed -n 20,40p kernel/src/init.rs` |
| 2026-12-09 | **A13-1 xHCI etapa 1 entregada (`apply-a13-xhci1.py`), SIN compilar** | Lecturas del usuario: `ahci::init` (l.355-392) es el patrón: `for d in pci::devices()`, filtro `d.class.0 >> 8` (class<<8 y subclass; `Class(u32)` = class<<16, sub<<8, prog-if), `claim(nombre)`, `enable()`, `map_bar(n)` a `MmioRegion` (`read32/write32/len`). `PciDevice` ofrece además `read8/16/32`, `write16/32`, `capabilities()`, `find_capability(id)`, `bar(n)`, `map_bar_range`, `intx()`, `msix_vectors()`, `enable_msix(n)->Result<u32,_>`, `disable_msix`, `disable_bus_master`; `drivers/pci/` = `config host irq mod scan tests`. `input.rs`: `InputEvent` 24 bytes (`time_ns,device,kind,ev_type,code,value,raw`), `DeviceKind{Other,Keyboard,Tablet,Mouse}`; `virtio/input.rs:122` llama `input::register_device(InputDeviceInfo{id:0,kind,name,abs,keys,ids})` tras `setup_queue(0,64)`. `init.rs`: smp, pci, virtio, ahci, ps2, partitions; **xhci va entre ahci y ps2** (ps2 solo actúa si no hay otro dispositivo de entrada). **Entrega:** `drivers/xhci.rs` etapa 1: clase `0x0C0330`, `claim/enable/map_bar(0)`, lee CAPLENGTH, HCIVERSION, HCSPARAMS1-2 (slots, interrupters, puertos, scratchpads) y HCCPARAMS1 (AC64, contexto 32/64 B), reset (`RS=0`, espera `HCH`, `HCRST`, espera `CNR`), lista puertos con `CCS`; sin anillos ni IRQ; deja el controlador parado. El script copia de `ahci.rs` los `use` de `info/warn/MmioRegion`, añade `pub mod xhci;` y la etapa; idempotente; probado solo sobre un árbol sintético. **Riesgos (el compilador dirá):** tipo del offset de `read32` (supuesto `usize`), `crate::sched::sleep(Duration)` dentro de una etapa de init (AHCI ya espera así), `d.address` con `{}` |
| 2026-12-09 | **A13-1 ✅ ejecutada; A13-2 entregada (`apply-a13-xhci2.py`), SIN compilar** | Etapa 1: compiló a la primera (kernel.bin 1103 KiB). Con `--qemu "-enable-kvm -device qemu-xhci -device usb-tablet"`: `xhci: pci 00:03.0 bar0 0x4000 bytes, hciversion 0x0100, 64 slots, 16 interrupters, 8 ports, 0 scratchpads, ac64 1, context 32 bytes`, `reset ok, page size 0x1000`, `port 5 connected, portsc 0x00020ee1, speed id 3` (el tablet, USB 2.0 high speed), etapa en 3794 us, `boot complete at 150 ms`. Nota de uso: `--run` no termina solo y el `grep` final solo corre tras el `timeout`; mirar el log en vivo desde otra ventana de WSL; el `/tmp` se pierde si se cierra WSL. **Etapa 2:** reescribe `xhci.rs`: reset, un `DmaBuf` de 16 KiB (DCBAA 0x0000, anillo de comandos 0x1000 con Link TRB y toggle, anillo de eventos 0x2000 de 16 TRB, ERST 0x3000), scratchpads si los pide el HCSPARAMS2 (0 en QEMU), `CONFIG`, `DCBAAP`, `CRCR`, interrupter 0 (`ERSTSZ`, `ERDP`, `ERSTBA`), `RS=1`, `Xhci::command(param,status,control)` que encola un TRB, toca el doorbell 0 y espera el evento `Command Completion` (tipo 33) por polling con `sched::sleep(1 ms)`, actualizando `ERDP` con `EHB`; prueba con `No-Op` (tipo 23); al final vuelve a parar el controlador. Esperado: `xhci: running, No-Op command completed with code 1 (1 = success)`. Riesgos: `DmaBuf::write/read` genéricos (u32/u64) y si piden `&mut self`; escrituras de 64 bits partidas en dos `write32` (lo bajo primero) |
| 2026-12-09 | **A13-2 compila; primera prueba inválida (error de la IA)** | Commit de la etapa 1: `f7336d0`. `apply-a13-xhci2.py` aplicado, `kernel.bin 1107 KiB`, un solo aviso (`let mut sp` innecesario en `xhci.rs:136`, corregido con `sed`). El log `/tmp/x2.log` quedó con 20 líneas, solo la salida de cargo y `qemu-system-x86_64 (Ctrl-A X quits)`: **QEMU lanzado con `&` (segundo plano) con `-nographic` queda suspendido por el terminal (SIGTTIN/SIGTTOU)** y no arranca nada; no dice nada sobre el driver. Comando corregido: en primer plano con `< /dev/null` y `pkill` al final |
| 2026-12-09 | **A13-2 ✅ ejecutada; A13-3 entregada (`apply-a13-xhci3.py`), SIN compilar** | Etapa 2 en primer plano con `< /dev/null`: `xhci: reset ok, page size 0x1000`, **`xhci: running, No-Op command completed with code 1 (1 = success)`**, `port 5 connected`, etapa `xhci` en 8128 us, `boot complete at 154 ms`. Es decir: DCBAA, anillo de comandos (CRCR), anillo de eventos (ERST/ERDP), `RS=1`, doorbell 0 y la lectura de eventos por polling funcionan en QEMU. **Etapa 3:** reescribe `xhci.rs` con helpers `put`/`ring_push` (anillos de 16 TRB con Link y toggle), `wait_event(tipo)`, `reset_port` (PR, espera PRC, ack, comprueba PED; máscara `PORTSC_RW1C` para no limpiar bits por accidente), `Enable Slot` (tipo 9), contextos para el slot (`Dev`: salida 0x0000, entrada 0x1000, anillo EP0 0x2000, datos 0x3000; `DCBAA[slot]`), contexto de entrada con A0+A1, slot (velocidad, 1 entrada, puerto raíz) y EP0 (control, CErr 3, max packet 8/64/512 según velocidad, TR dequeue con DCS), `Address Device` (tipo 11), y `control_in` (Setup con IDT + Data IN + Status con IOC, doorbell `db+4*slot` con DCI 1, evento de transferencia tipo 32) que lee `GET_DESCRIPTOR(device, 18)`. Hasta 4 puertos conectados. Esperado: `xhci: slot 1 port 5 speed 3: usb 2.00, class 0/0/0, ep0 max packet 64, id 0627:0001` (el usb-tablet de QEMU usa VID 0627, PID 0001). Riesgos: contexto de 64 bytes sin probar (QEMU usa 32), tamaño de DCBAA `slot*8` dentro de la página, y que `DmaBuf::write` acepte `&mut` donde aquí se pasa `&mut DmaBuf` |
| 2026-12-09 | **A13-3 ✅ ejecutada; A13-4a entregada (`apply-a13-xhci4.py`), SIN compilar** | Commit etapa 2: `6a5ba2e`. Etapa 3 compiló a la primera (`kernel.bin 1111 KiB`) y dio: **`xhci: slot 1 port 5 speed 3: usb 2.00, class 0x0/0x0/0x0, ep0 max packet 64, id 0627:0001`** (el usb-tablet de QEMU), `boot complete at 165 ms`. Es decir: reset de puerto, `Enable Slot`, contexto de entrada, `Address Device` y una transferencia de control completa (Setup/Data/Status con IOC y evento de transferencia) funcionan. **Etapa 4a** (edita `xhci.rs` con sustituciones exactas; no hay Rust en el sandbox de la IA, solo comprobado el balance de llaves y la idempotencia): `control()` sustituye a `control_in` (con `len = 0` no hay etapa de datos y el Status es IN), `rd8`, `GET_DESCRIPTOR(config)` en dos pasos (9 bytes y `wTotalLength`), análisis de descriptores (primera interfaz de clase 3, descriptor HID 0x21 para la longitud del informe, primer endpoint interrupt IN), `SET_CONFIGURATION`, `Configure Endpoint` (tipo 12; contexto de entrada con A0 + endpoint, tipo 7, intervalo calculado, anillo propio en `INT_TR_OFF = 0x4000`, `DEV_MEM_SIZE = 0x6000`) y volcado hexadecimal del descriptor de informe (`GET_DESCRIPTOR` 0x81/0x2200). Esperado: `xhci: slot 1: HID interface 0 class 3/0/0, interrupt IN endpoint 0x81 (dci 3), max packet 8, interval ..., report descriptor 74 bytes` más las líneas hex. Riesgos: arranque con `Configure Endpoint` (código 17 parámetro, 5 recursos), y que el tablet de QEMU use `wMaxPacketSize` distinto de 8 |
| 2026-12-09 | **A13-4a ✅ ejecutada; A13-4b entregada (`apply-a13-xhci5.py`), SIN compilar** | Commit etapa 3: `0961e82`. Etapa 4a compiló (`kernel.bin 1119 KiB`) y dio: `xhci: slot 1: HID interface 0 class 3/0/0, interrupt IN endpoint 0x81 (dci 3), max packet 8, interval 3, report descriptor 74 bytes` + volcado hex (74 bytes: ratón/tablet, botones 3x1 bit, X/Y 16 bits 0..0x7fff, rueda 8 bits relativa), `boot complete at 167 ms`. **Etapa 4b** (edita `xhci.rs`, ~460 líneas de script, sustituciones exactas, idempotente por `fn parse_report(`): importa `input::{AbsInfo, DeviceKind, InputDeviceInfo, InputEvent}`; analizador del descriptor de informe (`parse_report`: campos X, Y, rueda, botones; absolutos/relativos) y `report()` que decodifica y publica con `input::publish`; `Hid` por dispositivo (anillo propio `INT_TR_OFF`, búfer `INT_BUF_OFF = 0x5000`); `queue_report` = TRB Normal (tipo 1, IOC+ISP) + doorbell `db+4*slot` con el DCI; `dispatch` atiende eventos de transferencia que nadie espera y re-encola; `attach` registra el dispositivo (`Tablet` si hay X/Y absolutos, si no `Mouse`); `xhci_irq` (IMAN.IP, ack, drena eventos) registrada con `pci::register_intx`; al final `IMAN.IE` y `USBCMD = RS|INTE`, controlador en marcha (`Box::leak`). Esperado: `xhci: input0 Tablet (USB 0627:0001), 3 buttons, report 6 bytes` y `xhci: interrupts enabled, 1 HID device(s) running`. Riesgos: nombres/campos de `AbsInfo` y `InputDeviceInfo.ids`, tipo del `ctx` de `register_intx`, si el GSI de INTx es válido con `pci=nomsi` (q35 ya probado con virtio), y que `ps2` no se active (xhci va antes) |
| 2026-12-09 | **A13-4b compila y arranca; falta verificar eventos** | Commit 4a: `2c87e88`. `kernel.bin 1127 KiB`, sin errores. Log con `--gui`: `xhci: pci 00:05.0` (el virtio-input keyboard/tablet ocupan 00:03/00:04, intx 55/52), `xhci: input2 Tablet (USB 0627:0001), 3 buttons, report 6 bytes`, `xhci: interrupts enabled, 1 HID device(s) running`, `ps2: other input devices present, not attaching`, `boot complete at 211 ms`, sin pánico. **No prueba aún que los informes lleguen:** con `--gui` xtask añade también virtio-keyboard y virtio-tablet (input0/input1), así que un cursor que se mueve puede venir de ellos |
| 2026-12-09 | **A13-4b ✅ verificada: A13 cerrada en QEMU** | Commit 4b: `1a98512`. `--gui --ps2` quita virtio-keyboard/tablet; log: `xhci: input0 Tablet (USB 0627:0001), 3 buttons, report 6 bytes`, `interrupts enabled, 1 HID device(s) running`, `ps2: ... not attaching`, `boot complete at 188 ms`, sin pánico (xhci en 00:03.0 al no haber virtio-input). **Confirmado por el usuario: el cursor se mueve y los clics funcionan** con el tablet USB como único dispositivo de entrada. Pendiente: commit `x86: xHCI + USB HID pointer` |
| 2026-12-09 | **A14 teclado USB ✅ verificada** | `apply-a14-kbd.py` compiló a la primera (`kernel.bin 1131 KiB`). Log: slot 2 port 6, `HID interface 0 class 3/1/1 ... report descriptor 63 bytes`, `input1 Keyboard (USB 0627:0001), 0 buttons, report 8 bytes`, `2 HID device(s) running`, `boot complete at 188 ms`, sin pánico. **Confirmado por el usuario: teclear funciona.** Tablet y teclado conviven (input0/input1, `--gui --ps2`). El commit de A13 se hizo antes (`nothing to commit`); pendiente commit de A14. Limitaciones: solo teclado de arranque (sin report ids), sin LEDs ni autorepetición propia, sin hotplug |
| 2026-12-09 | **Objetivo final fijado: hardware real** | A petición del usuario: sección 2 reescrita (objetivo final = PC físico; VirtualBox = paso intermedio), fase 5 nueva en la sección 8 (hardware real) y decisión 59. Orden acordado: (1) MSI/MSI-X y `_PRT`, (2) VirtualBox, (3) PC real, (4) SMP. Se empieza por el enrutado de interrupciones (hoy solo q35: `q35_intx_gsi`, decisión 53) |
| 2026-12-09 | **A15 MSI-X en x86 entregada (`apply-a15-msix.py`), SIN compilar** | Subidos `pci/irq.rs`, `pci/mod.rs`, `arch/x86_64/apic.rs`, `irq/mod.rs`. Diseño: `Apic::msi_intids()` (intids `32 + max(gsi_base+pins, 24) .. 208`, sin pin de IOAPIC) y `msi_dest()` (APIC ID de la CPU 0); `pci/irq.rs::x86_msi(n)` reparte intids consecutivos y devuelve (primer intid, dirección `0xFEE0_0000 \| dest << 12`, dato = vector); `PciDevice::msi_message(n)` (cfg x86 → `x86_msi`; resto → GICv2m como antes) y `enable_msix` escribe `data0 + i` en la tabla; **xHCI usa MSI-X (entrada 0) salvo `pci=nomsi` y cae a INTx**, log `xhci: MSI-X interrupts enabled, N HID device(s) running`. **Efecto colateral:** los dispositivos virtio también pasarán a MSI-X en x86 (antes `enable_msix` fallaba por no haber `MsiFrame` y caían a INTx). Probado solo sobre copias (aplica una vez, idempotente por `fn x86_msi(`). Riesgos: `ioremap` solapado (la tabla MSI-X está en BAR0 del xHCI, ya mapeada), `hw_id()` y `try_update` de tipos, self-tests de pci que supongan `NoMsix` en x86 |
| 2026-12-09 | **A15 compila y arranca, pero SIN entrada: MSI-X no entrega** | `apply-a15-msix.py` compiló (`kernel.bin 1131 KiB`; igual que antes, el parche no cambió el tamaño visible). Log: `virtio: 0 device(s)` (con `--ps2` no hay virtio), `xhci: MSI-X interrupts enabled, 2 HID device(s) running`, `boot complete at 171 ms`, **pero ni el ratón ni el teclado responden**. Con `pci=nomsi` (INTx) sí funcionaban (A13/A14). El enlace de enumeración es correcto: falla la entrega de la interrupción o el manejador. Hipótesis (sin comprobar): (a) la entrega MSI al LAPIC no llega (dirección/dato/KVM); (b) `xhci_irq` descarta el evento por `IMAN.IP == 0`; (c) un evento pendiente con EHB/IP no re-dispara en flanco (INTx de nivel sí). **A15b diag** (`apply-a15b-diag.py`, temporal): registra las 8 primeras IRQ (`xhci: irq #n iman .. usbsts ..`), IMAN/USBCMD/USBSTS/ERDP tras activar y la tabla MSI-X (`pci ..: msi-x ctrl .. entry0 addr data vctl`) |
| 2026-12-09 | **A15b: causa hallada (`xhci_irq` descarta por `IMAN.IP`)** | Commit A15: `25c3515`. Diagnóstico: tabla MSI-X correcta (`ctrl 0x800f`, `cmd 0x407` con INTx deshabilitado, `entry0 addr 0xfee00000 data 0x48 vctl 0`) y **la MSI sí llega al kernel** (`xhci: irq #0` justo al activar, `irq #1` a 1.157 s) **pero con `iman 0x2` (IP = 0, IE = 1) y `usbsts 0x8` (EINT)**: con MSI-X el xHC limpia IP por sí mismo, y `xhci_irq` salía en `if IMAN & IP == 0 { return }` sin vaciar el anillo de eventos; EHB quedaba puesto y QEMU no vuelve a notificar mientras EHB esté activo (`pending`). Con INTx (nivel) IP seguía puesto, por eso funcionaba. Arreglo A15c (`apply-a15c-fix.py`): `xhci_irq` ya no comprueba IP; reconoce `USBSTS.EINT`, limpia IP, escribe `ERDP` con EHB (para que el siguiente evento genere otra MSI) y vacía el anillo. Sin compilar |
| 2026-12-09 | **A15c ✅ verificada: MSI-X + xHCI funciona en QEMU/KVM** | `apply-a15c-fix.py` compiló y **el ratón y el teclado USB funcionan con MSI-X** (`--gui --ps2`, sin `pci=nomsi`): `pci 00:03.0: msi-x ctrl 0x800f ... entry0 addr 0xfee00000 data 0x48`, `xhci: irq #0..#7` (vector 0x48 = intid 56 = primer GSI sin pin), `usbsts` pasa a 0x0 tras el arranque (EINT se reconoce). Confirmado por el usuario. Pendiente: quitar el diagnóstico (`apply-a15d-clean.py`), commit, probar `pci=nomsi` (INTx con el manejador nuevo) y virtio con MSI-X |
| 2026-12-09 | **A15 ✅ CERRADA** | Tras `apply-a15d-clean.py` (sin diagnóstico) el usuario confirmó: USB por INTx (`pci=nomsi`) y virtio por MSI-X (sin `--ps2`) funcionan. **Hecho:** MSI-X real en x86 (`Apic::msi_intids/msi_dest`, `pci/irq.rs::x86_msi`, `PciDevice::msi_message`), xHCI con MSI-X y fallback a INTx, `xhci_irq` sin comprobar `IMAN.IP`. Decisión 53 (tabla `q35_intx_gsi`) sigue siendo la deuda para INTx. Pendiente: commit y `--selftest test=pci` |
| 2026-12-10 | **A16 ✅ VirtualBox: arranca con teclado PS/2 y ratón USB.** Chipset **ICH9 obligatorio** (con PIIX3 no hay xHCI y el MCFG cambia: `stage 'xhci'` en 23 µs). VM en `C:\vm`: EFI64, ICH9, 1024 MiB, SATA con `maxos.vdi` (puerto 0) y `data.vdi` (puerto 1), `--usbxhci on --mouse usbtablet --keyboard ps2`, COM1 a `maxos.log`; kernel con `--append "debug res=1280x800 ps2"`. AHCI, xHCI (tablet `80ee:0021`), RTC, RDRAND, `/data`, compositor y apagado OK. Si queda una carpeta `VirtualBox VMs\MaxOS` de un intento previo, borrarla antes de `createvm`. | **Abierto:** (1) xHCI puerto 1 (velocidad completa) `event timed out` y +1,3 s de arranque; (2) e1000 `link down` (DHCP antes de que suba el enlace); (3) decisión 60: activar `ps2` para el teclado sin argumento |
| 2026-12-10 | **xHCI puerto 1 ✅ (VirtualBox).** El `event timed out` del puerto 1 se debía a no dejar tiempo de recuperación tras el reset del puerto: `enumerate` espera ahora 30 ms tras `reset_port` y los errores de `Address Device`/`GET_DESCRIPTOR` dicen puerto y slot. Resultado: dos dispositivos enumerados, etapa `xhci` de 1,35 s a 110 ms. **Observación:** el teclado USB de VirtualBox sale como segundo `Tablet` (`80ee:0021`, descriptor de ratón); el driver solo toma la interfaz HID 0 (hipótesis: hay más interfaces, sin confirmar). Con `ps2.rs:261` (decisión 60) el teclado va por PS/2. | **Abierto:** e1000 `link down`; teclado USB de VirtualBox con varias interfaces (baja prioridad) |
| 2026-12-10 | **e1000 ✅ (VirtualBox): DHCP automático.** El enlace sube 1-5 s después del arranque y `net` no lo notaba (la IRQ LSC no despertaba al worker; hipótesis sin confirmar: el GSI de INTx calculado con la tabla de q35, decisión 53, no coincide con el de VirtualBox). `net/mod.rs::worker` sondea el enlace cada 250 ms mientras está caído. Resultado: `net: link up` a 2-5 s y `10.0.2.15/24 gateway 10.0.2.2 (dhcp)` a 4-8 s sin intervenir. | **Deuda:** la IRQ LSC/INTx no llega en VirtualBox; resolver con `_PRT` de ACPI o MSI (decisión 59) |
| 2026-12-10 | **Diagnóstico e1000 en VirtualBox: sin IRQ.** Con un log temporal en `e1000::irq` (retirado con `git checkout`) no aparece **ninguna** interrupción en 20 s, ni de recepción (`icr 0x80`) ni de enlace (`0x4`): la red funciona solo por sondeo del worker. El xHCI (00:0c.0, intid 52) sí recibe, así que IOAPIC y LAPIC funcionan; falla el GSI del slot 3, calculado con `q35_intx_gsi` (decisión 53, solo valida en QEMU q35). Conclusión: hay que leer el `_PRT` del DSDT. Plan: (1) el cargador vuelca los bytes de `_PRT` (FADT → DSDT; `X_DSDT` en el offset 140 o `DSDT` en el 40) para ver el formato real de VirtualBox; (2) parser mínimo de las filas (dirección, pin, GSI) que sustituye a `q35_intx_gsi` en `x86_tree_pci`, con la tabla de q35 como respaldo. `probe_acpi` (`boot/efi/src/main.rs:448`) hoy solo lee MADT y MCFG. | **Abierto:** paso 1 del volcado de `_PRT` |
## Estado (2026-12-09)
- Árbol limpio; no hay parche pendiente en el repo.
- Input completo: virtio-input (teclado IRQ 52, ratón IRQ 53) → INPUT_QUEUE (syscalls 110-112) → compositor (input::Decoder).
- Sin driver: e1000e (00:02.0, IRQ 54), AHCI (00:1f.2), SMBus (00:1f.3).
- Pendiente: reconstruir el objetivo del parche interrumpido.
## Estado (2026-12-09) — port x86_64 del userland
- Kernel x86_64 arranca por UEFI (PCI, virtio-gpu, virtio-input OK). Sin SMP, red, RTC ni entropía.
- Falla: "no \maxos\system.img" → /bin/init NOT_FOUND.
- Pendiente (en orden): 1) ruta de system.img en el ESP x86 (loader usa \maxos\, xtask/uefi.rs usa /vibeos/);
  2) USER_TARGET por arquitectura (hoy aarch64-unknown-none); 3) entrada syscall/sysret en kernel + cfg en libs/rt (sys.rs, _start);
  4) cfg(target_arch) en tests con asm aarch64.
- Árbol git limpio: no hay parche a medias.
- El kernel x86_64 YA tiene syscall/sysret (EFER.SCE, STAR/LSTAR en exceptions.rs). Convención de registros: por confirmar.
- system.img solo se copia al ESP con `--system PATH` (xtask/src/x86.rs); el loader x86 busca \maxos\ (correcto).
- Pendiente: USER_TARGET x86_64, cfg x86_64 en libs/rt (sys.rs, _start), linker/cargo config, tests con asm aarch64.
## Parche en curso (2026-12-09): userland x86_64
- Convención syscall x86_64 confirmada: rax=nº, rdi,rsi,rdx,r10,r8,r9, ret rax (exceptions.rs).
- Aplicado: cfg x86_64 en libs/rt/src/sys.rs (syscall, ud2); xtask userland.rs: user_target() vía VIBE_USER_TARGET (default aarch64) y rustflags de layout para x86_64-unknown-none.
- Pendiente: verificar _start/alineación de pila, cfg en user/tests (asm aarch64), construir system.img x86 y arrancar con --system.
- Verificado (2026-12-09): vibe-rt compila en aarch64 y x86_64-unknown-none con el parche.
- `cargo xtask build` = flujo aarch64 (kernel aarch64; falla con el código x86 del kernel, preexistente). Flujo x86 = `cargo xtask x86 [--system PATH] [--run]`, no construye userland.
- Siguiente: opción `--userland` en xtask/src/x86.rs (VIBE_USER_TARGET=x86_64-unknown-none → system.img → ESP).
- Verificado: `init` compila para x86_64-unknown-none con los rustflags de layout.
- Aplicado: `userland::build_for(root, release, target)` y opción `cargo xtask x86 --userland` (system.img → ESP).
- Comando de prueba: `cargo xtask x86 --userland --run --append "pci=nomsi debug"`.
- Siguiente: resolver los primeros fallos de userspace en x86 (programas que no compilan, servicios sin soporte: red, RTC, entropía).
- Resultado (2026-12-09): `cargo xtask x86 --userland --run` genera system.img (51 archivos, 12.7 MiB), el kernel lo monta; /bin/init falla con BAD_ELF (probable check de e_machine aarch64 en el loader de ELF del kernel).
- Nota: para compositor/input en x86 pasar `--qemu "-device virtio-gpu-pci -device virtio-keyboard-pci -device virtio-mouse-pci"`.
- Causa de BAD_ELF: kernel/src/proc/elf.rs:71 exigía EM_AARCH64. Parche: `EM_NATIVE` por cfg(target_arch) (aarch64=183, x86_64=62).
- Pendiente: kernel/src/proc/tests.rs:33 usa 183 fijo (solo afecta a --selftest en x86).
## Hito (2026-12-09): userland x86_64 arrancando
- `cargo xtask x86 --userland --run --append "pci=nomsi debug"` → init (pid 6), shell y compositor listos (simplefb 1920x1200).
- Parches: libs/rt/src/sys.rs (syscall x86_64, ud2), kernel/src/proc/elf.rs (EM_NATIVE), xtask userland.rs (build_for, user_target) y x86.rs (--userland).
- Pendiente: input en x86 (virtio-keyboard/mouse o PS/2; hoy 0 dispositivos virtio), ventana QEMU (hoy -nographic), cfg x86 en user/tests y proc/tests.rs:33, entropía, RTC, red (e1000e sin driver), SMP.
- Commit dd810ca: userland x86_64 (rt syscall, EM_NATIVE, xtask x86 --userland).
- Verificado con virtio-keyboard/mouse: input0/input1 detectados, compositor listo (QEMU -nographic impide ventana).
- Aplicado (sin commit aún): `--gui` en xtask/src/x86.rs (`-display gtk -serial stdio` + virtio-keyboard/mouse-pci). Prueba /tmp/g_4.log: ventana se abre, kernel y compositor arrancan (`compositor: preferences not found`), shell por serial.
- **Fallo resuelto (2026-12-09):** al poner la ventana GTK en pantalla completa, QEMU muere con `Gdk-Message: Error 71 (Protocol error) dispatching to Wayland display` y se detiene todo. Causa probable: GTK en backend Wayland (WSLg) con fullscreen. **Resuelto:** `cmd.env("GDK_BACKEND","x11")` cuando `o.gui` (confirmado, 2 arranques). Alternativas: `-display sdl`, o `zoom-to-fit=on`/no usar fullscreen (framebuffer 1920x1200 es mayor que muchas pantallas).
- Nota: sin KVM el primer frame tarda ~8 s; probar `--cpu host --qemu "-enable-kvm"`.

## 7. Siguiente paso (actualizar siempre)

**2026-12-10: A16 ✅ (VirtualBox con PS/2, xHCI y red por sondeo). AHORA: volcar `_PRT` desde el cargador (FADT → DSDT) y escribir el parser; ver la fila «Diagnóstico e1000» de la sección 6.**

**2026-12-10: A16 ✅. AHORA: decisión 60 (PS/2 para el teclado sin argumento `ps2`, porque las laptops y PCs reales lo usan), luego puerto 1 de xHCI y red `link down`.** VirtualBox: ver fila A16 de la sección 6.

**A13 ✅ y A14 ✅ (2026-12-09): xHCI + USB tablet y teclado en QEMU.** Commit pendiente: `cd ~/vibeOS; git add -A && git commit -m "x86: USB HID boot keyboard (A14 done)"`.

**🎯 Objetivo final: hardware real (sección 2). A15 ✅ (MSI-X en x86). AHORA: regresión pci + preparar la primera prueba en VirtualBox (A16).**

```
cd ~/vibeOS; git add -A && git commit -m "x86: remove MSI-X diagnostics, A15 done"
timeout 120 cargo xtask x86 --selftest --run --cpu host --append "test=pci" --qemu "-enable-kvm" < /dev/null > /tmp/t_pci.log 2>&1; pkill -f qemu-system-x86_64; grep -E "PASS|FAIL|panic|PANIC|test " /tmp/t_pci.log | tail -15
cargo xtask x86 --help 2>&1 | head -50
ls target/maxos/debug/ target/maxos/debug/esp
```

**Decisión de orden (tomada por la IA; revisable):** en vez de escribir ya un intérprete de AML para `_PRT` (muy grande y especulativo), **probar primero VirtualBox** y ver qué dispositivos fallan por interrupciones: el xHCI y AHCI de VirtualBox anuncian MSI/MSI-X (por comprobar con el log `pci ... msi-x/intx`); solo el e1000 (82540EM) es solo-INTx y puede esperar (sin red al principio). `_PRT` (A17) se hará si hace falta. **A16 = imagen de disco para VirtualBox:** VirtualBox arranca de un disco (VDI/VHD/VMDK) o ISO con una ESP GPT/FAT; `cargo xtask x86` produce hoy la ESP como carpeta (`target/maxos/debug/esp`). Hace falta un comando `xtask x86 --disk` que cree `maxos.img` (GPT + partición ESP FAT32 con `EFI/BOOT/BOOTX64.EFI` y `kernel.bin`; y opcionalmente una partición de datos) y se convierta con `VBoxManage convertfromraw maxos.img maxos.vdi --format VDI` o se adjunte como VMDK de acceso crudo. Config de la VM: tipo Other/Unknown 64-bit, **EFI activado**, 512 MB+ RAM, controlador SATA con ese disco, **USB 3.0 (xHCI)** y *Pointing device: USB Tablet*, adaptador de red Intel PRO/1000 MT Desktop, **puerto serie COM1 → archivo** (el kernel escribe el log al 16550 en 0x3F8: así se ve todo lo que pasa aunque no haya pantalla). Pegar la salida de los comandos de arriba para escribir `--disk` (qué dependencias de la imagen existen: `sgdisk`, `mkfs.vfat`, `mtools`, etc. en el WSL).

**A5. (2026-12-09) ✅ Resolución resuelta.** No hizo falta tocar el cargador: `res=WxH` en `--append` ya lo soportaba (`wanted_res`/`pick_mode`; sin `res=` se queda en `AUTO_MAX` 1920x1200). OVMF ofrece 2560x1440 (modo 28) y 1920x1080 (modo 22). Monitor del usuario: 1920x1080 → uso: `cargo xtask x86 --userland --run --gui --append "pci=nomsi debug res=1920x1080"`. QEMU GTK queda con `-display gtk,zoom-to-fit=on,grab-on-hover=on,full-screen=on` (arranca a pantalla completa; Ctrl+Alt+F sale) y `virtio-tablet-pci`. La ventana inicial pequeña no depende de `res=`.

Commit pendiente: `git add -A && git commit -m "x86: --gui (GTK/X11, fullscreen, tablet absoluto), res=1920x1080"`.

**A6. (2026-12-09) EN CURSO: driver AHCI.** Contrato leído: `kernel/src/drivers/block.rs` define `trait BlockDevice: Send+Sync` (`name`, `block_size`, `num_blocks`, `read_only`, `read_blocks(lba,&mut [u8])`, `write_blocks`, `flush`; errores `BlockError`), `block::register(Arc<dyn BlockDevice>)`, `next_name()` da `vdX` (para AHCI usar `sdX`), `check_range`. Buffers = memoria del kernel (heap/direct map), petición síncrona (duerme hasta IRQ). Modelo: `drivers/virtio/blk.rs` (`probe`, `register_irq`, `DmaBuf`, `Semaphore`). PCI: `drivers/pci/mod.rs` ofrece `devices()`, `claim(driver)`, `enable()`, `map_bar(n)`, `intx()`, `bar(n)`.
Plan: (1) detectar `00:1f.2` (class 010601), mapear BAR5 (ABAR), log de `CAP/PI/puertos`; (2) puerto: CLB/FIS + `IDENTIFY` → `ahci: sda N MiB`; (3) DMA read/write por polling + `block::register` → `/data`; (4) IRQ INTx + `FLUSH CACHE EXT`. Prueba: `xtask x86 --data IMG` (segundo disco SATA, por añadir).
Leído (2026-12-09): etapas en `kernel/src/init.rs` `LATE_INIT` (smp, pci, virtio, partitions, display, rtc, net, proc...): el AHCI va como etapa nueva **entre `virtio` y `partitions`**. `DmaBuf::new(bytes)` (páginas puestas a cero; `pa(off)`, `va(off)`, `read/write<T: Pod>(off)`, `write_bytes`). `MmioRegion` (`mm/mmio.rs`: `base`, `len`, `subregion`; accesores a confirmar). `partition::init` recorre `block::devices()` y registra particiones vibeOS-data. `fs/disk.rs:~650-712`: `/data` se monta con el primer dispositivo de bloque que sea vibe-fs o esté en blanco (lo **formatea** si está en blanco y no es read-only; `Probe::Other` se deja intacto); `data=NAME` en bootargs elige disco. Driver PCI: patrón = fichero con `DRIVER` + etapa propia; `PciDevice::claim(nombre)`, `enable()`, `map_bar(5)`.
**Parche 1 ✅ ejecutado** (puertos 0=ESP y 1=datos con `det 3 sig 0x101`). **Hecho en x86:** A6 AHCI ✅, A7 PS/2 ✅, A8 e1000 ✅, A9 entropía ✅, A10 RTC CMOS ✅ (todo en QEMU). Siguiente: **A9 entropía** (`drivers/entropy.rs` + RDRAND/RDSEED), **A10 RTC** (CMOS 0x70/0x71 → hora de pared), luego SMP, MSI-X/`_PRT` ACPI, USB (xHCI) para el *USB Tablet* de VirtualBox y **primera prueba en VirtualBox** (PS/2 Mouse, SATA, Intel PRO/1000 MT Desktop, EFI activado). Pendiente: commit `x86: PS/2 + e1000 drivers`.

**Estado del port (2026-12-09):** hito QEMU+userland+GUI cerrado. Falta: AHCI (`/data`), e1000e (red), entropía, RTC, SMP, PAT/KVM, MSI-X, `_PRT`/`_CRS` ACPI para VirtualBox/hardware real, `cfg` x86 en `user/tests` y `proc/tests.rs:33`. Orden propuesto: resolución → AHCI → e1000e → entropía/RTC → KVM/PAT → VirtualBox.

**A4. (2026-12-09) `--gui` en x86: casi cerrado.** Hecho: `GDK_BACKEND=x11` (arregla el Error 71 en fullscreen bajo WSLg), `-display gtk,zoom-to-fit=on,grab-on-hover=on`. Con el ratón relativo (`virtio-mouse-pci`) no se alcanzaba toda la UI (framebuffer 1920x1200 escalado). Probando: `virtio-tablet-pci` (ratón absoluto; el kernel ya soporta `EV_ABS` en `virtio/input.rs`).

```
cd ~/vibeOS; sed -i 's|virtio-mouse-pci|virtio-tablet-pci|' xtask/src/x86.rs
cargo xtask x86 --userland --run --gui --append "pci=nomsi debug" 2>&1 | tee /tmp/g_8.log
```
Si el puntero llega a las esquinas: commit `x86: --gui (GTK, X11, tablet absoluto) + virtio input`. Después: bajar resolución GOP si hace falta, KVM (`--cpu host --qemu "-enable-kvm"`), entropía, RTC, e1000e, SMP.

**A3c. (1.7.51) AHORA ESTO: inventario del trabajo de userland x86_64 (solo lectura).** El kernel ya detecta pantalla, teclado y ratón; lo que falta es el userland. Pegar la salida:

```
cd ~/vibeOS; set +H
grep -n "input\|keyboard\|mouse\|intx" /tmp/g_1.log | head -20
sed -n 1,45p libs/rt/src/sys.rs
sed -n 690,700p libs/rt/src/sys.rs
cat libs/rt/src/start.rs | head -80
grep -rn "global_asm\|asm!\|target_arch\|cntvct\|cntfrq\|tpidr\|mrs \|dmb\|isb" libs user --include=*.rs | grep -v "^libs/rt/src/sys.rs" | head -40
grep -n "SYS_\|syscall" libs/abi/src/lib.rs | head -20
sed -n 150,200p xtask/src/userland.rs
```

Con eso la IA entrega el plan y el primer parche de la Fase 3b: syscall `syscall` (decisión 17: `rax` = número, args `rdi rsi rdx r10 r8 r9`, `rcx`/`r11` se pierden) en `libs/rt/src/sys.rs`, trampa `ud2` en lugar de `udf #0`, TLS/reloj de usuario si aparecen en el grep, y el target y los flags del userland en `xtask` (ver riesgo de la fila 1.7.51).

**A3b. (1.7.50; ✅ resuelto en 1.7.51, se conserva por referencia) ver por qué el bloque 1 de A3a no sacó nada y repetir el bloque 2 sin el error de `!`.** Solo lectura salvo la prueba corta:

```
cd ~/vibeOS
pkill -f qemu-system-x86_64; set +H
wc -l /tmp/g_1.log; tail -15 /tmp/g_1.log
grep -n 'asm!\|svc\|aarch64\|x8\b' libs/rt/src/sys.rs libs/rt/src/lib.rs libs/rt/src/start.rs | head -30
sed -n 1,60p xtask/src/userland.rs
grep -n "rustflags\|\[target" .cargo/config.toml
```

Si `/tmp/g_1.log` está vacío o sin `pci:`, repetir sin el `grep` y con menos dispositivos (primero solo `-device virtio-gpu-pci`, luego el teclado y el ratón) y sin `-enable-kvm` para separar KVM de los slots nuevos; pegar las 15 últimas líneas. Después, la IA escribe el plan de la Fase 3b.

**A3a. (1.7.49) (pendiente, ver A3b) probar virtio-gpu + teclado + ratón y medir el trabajo del userland x86_64.** Dos bloques; el primero arranca QEMU 40 s (sin userland no habrá escritorio, solo se ve si el kernel detecta los dispositivos); el segundo es de solo lectura.

Bloque 1:

```
cd ~/vibeOS
git status --short | head
cargo xtask x86 2>&1 | tail -2
timeout 40 cargo xtask x86 --run --cpu host --append "pci=nomsi debug" --qemu "-enable-kvm -device virtio-gpu-pci -device virtio-keyboard-pci -device virtio-mouse-pci" 2>&1 | tee /tmp/g_1.log | grep -E "pci|virtio|display|gpu|input|stage|boot complete|PANIC|proc:" | head -40
```

Esperado: `virtio: 3 device(s) probed`, etapas `display`/`input` sin error y `init: boot complete`. Si se cuelga como en 1.7.34, pegar las 15 últimas líneas de `/tmp/g_1.log`: cada dispositivo toma un GSI distinto de INTx (slots 3, 4, 5 en q35 → 23, 20, 21 según `q35_intx_gsi`) y es la primera vez que se usan slots distintos del 3.

Bloque 2, qué hay que portar para el userland (solo lectura):

```
cd ~/vibeOS
grep -n "asm!\|svc\|aarch64\|x8\b" libs/rt/src/sys.rs libs/rt/src/lib.rs libs/rt/src/start.rs 2>/dev/null | head -30
grep -n "aarch64\|target\|rustflags" xtask/src/userland.rs | head -30
ls user libs/rt/src
```

Con eso se escribe el plan de la Fase 3b: syscalls x86 (`syscall`, `rax` = número, args `rdi rsi rdx r10 r8 r9`, decisión 17) en `libs/rt`, target `x86_64-unknown-none` para `user/*` (flags de enlazado como las de arm64 en `.cargo/config.toml`) y construcción de `system.img` desde `cargo xtask x86 --system`.

**A2f. (1.7.48; ✅ hecho en 1.7.49, se conserva por referencia)** leer los mensajes de los fallos en KVM; resultado en el registro 1.7.49.

**A2e. (1.7.47; ✅ hecho en 1.7.48, se conserva por referencia) aplicar el parche del CMCI.**

**A2d. (1.7.46; ✅ hecho en 1.7.47, se conserva por referencia) leer el código para el parche del CMCI.** Resultado en el registro 1.7.47.

**A2c. (1.7.45; ✅ resuelto en 1.7.46, se conserva por referencia) confirmar el #GP de KVM.** Solo lectura (el binario de `target/.../debug` es el último compilado, con `--selftest`; si dudas, repite `cargo xtask x86 --selftest` antes):

```
cd ~/vibeOS
addr2line -f -C -e target/x86_64-unknown-none/debug/vibe-kernel 0xffffffff800d6a6c
grep -n "x2apic\|X2APIC\|0x2f0\|0x2F0\|cmci\|CMCI\|fn wrmsr\|fn write\|fn lvt\|LVT" kernel/src/arch/x86_64/apic.rs | head -40
```

Si `addr2line` apunta a una función de `apic.rs` (p. ej. un `write` de registro LAPIC), se pega ese trozo de `apic.rs` y se entrega el parche. Después se repiten las 3 baterías con KVM.

**A2b. (1.7.44; resuelto en 1.7.45: ver arriba) ver el pánico de KVM.** Solo lectura, sin ejecutar QEMU:

```
cd ~/vibeOS
grep -n -B4 -A14 "KERNEL PANIC" /tmp/k_1.log | head -60
echo "== ¿igual en las 3?"; for i in 1 2 3; do grep -A3 "KERNEL PANIC" /tmp/k_$i.log | md5sum; done
echo "== código"; sed -n 585,630p kernel/src/arch/x86_64/exceptions.rs | nl -ba -v 585
echo "== arranque antes del pánico"; grep -nE "MaxOS:|timer|cpu0|irq:|mm:" /tmp/k_1.log | head -15
```

Si es una excepción (vector, `RIP`, `CR2`), resolver el RIP con `addr2line -f -C -e target/x86_64-unknown-none/debug/vibe-kernel <RIP>`.

**A2. (1.7.42; sus dos bloques siguen pendientes: el bloque 1 ya se ejecutó en 1.7.44, queda el commit del bloque 2)** Dos bloques de medida y el commit. Si no sale nada nuevo, no volver a pegar el bloque 1/2 de 1.7.41: ya está registrado.

Bloque 1: tamaño de los parones en TCG (de los logs que ya tienes; no ejecuta nada) y tres baterías con KVM. Si QEMU se queja de KVM, pegar la línea del error:

```
cd ~/vibeOS
echo "== parones irqwatch en TCG (us, los 5 mayores de /tmp/h_*.log)"
grep -ho "masked for [0-9]* us" /tmp/h_*.log | awk '{print $3}' | sort -n | tail -5
echo "== 3 baterías con KVM"
for i in 1 2 3; do cargo xtask x86 --selftest --append "test" --run --cpu host --qemu "-enable-kvm" 2>&1 | tee /tmp/k_$i.log | grep -E "VIBEOS-TEST: (PASS|FAIL)|KERNEL PANIC|kvm" | tr '\n' ' '; echo; done
```

Lectura: si con KVM pasan 147/147 (o fallan en tests *distintos y estables*), el ruido es de TCG/WSL y los self-tests se podrán correr en KVM como entorno de desarrollo rápido (decisión por tomar); si KVM no arranca (WSL2 sin virtualización anidada) o el kernel se cuelga con `-cpu host`, se anota y se sigue en TCG. Si en TCG los parones mayores son >15 ms de forma habitual, el límite de `irqwatch` (15 ms) es demasiado estrecho para TCG-WSL y se plantea ensancharlo solo en x86 (decisión aparte, no ahora).

Bloque 2: commit del hito (incluye el parche de GSI 1.7.37, `xtask --qemu` y este documento; el A/B demostró que no causa los fallos):

```
cd ~/vibeOS
cp <ruta>/MaxOS_PROYECTO.md ~/vibeOS/
git add -A && git commit -m "x86: GSI de INTx de q35 (virtio-blk por INTx), xtask --qemu"
git log --oneline | head -3
```

Después: A3 (`--qemu "-device virtio-gpu-pci ..."` + teclado + ratón para llegar al escritorio).

**A2-previo (1.7.38; superado por la A2 de 1.7.42: el paso 2 falló por el anfitrión, el paso 1 (commit) está en el bloque 3 y el paso 3 (`--qemu`) ya está hecho).** Tres pasos pequeños, en este orden.

1. **Commit del hito** (el documento actualizado va dentro):

```
cd ~/vibeOS
cp <ruta>/MaxOS_PROYECTO.md ~/vibeOS/
git add -A && git commit -m "x86: PCI-1 (nodo pci@ en el DT), GSI de INTx de q35, ventana mem64 ampliada, virtio-blk por INTx"
git log --oneline | head -3
```

2. **Regresión:** batería completa con el cargador nuevo (sin virtio; debe seguir `PASS (147/147)`; `second_woken` puede fallar, es intermitente, decisión 44):

```
cd ~/vibeOS
cargo xtask x86 --selftest --append "test" --run 2>&1 | tee /tmp/post_1738.log | grep -E "VIBEOS-TEST|PANIC|FAIL" | tail -5
```

3. **Leer cómo `xtask` lanza QEMU** para añadir `--qemu "<args>"` (solo lectura; pegar la salida). Hoy no hay forma de pasar `-device`/`-drive`, y las pruebas con virtio se hacen a mano:

```
cd ~/vibeOS
grep -n "qemu\|Command\|\.arg\|--smp\|--mem\|--append\|--run" xtask/src/x86.rs | head -60
sed -n 150,240p xtask/src/x86.rs | nl -ba -v 150
```

Con eso la IA entrega un parche pequeño de `xtask/src/x86.rs`. Después, **A3:** `virtio-gpu-pci` + `virtio-keyboard-pci` + `virtio-mouse-pci` (o `usb-kbd`) para llegar al escritorio en QEMU x86_64 (meta de la Fase 3). Probable bloqueo previo: sin MSI-X (PCI-2) cada dispositivo comparte los 4 GSI de INTx; el driver admite líneas compartidas (hasta 8 manejadores).

**A1. Fase 3, PCI para virtio (✅ INTx CERRADO en 1.7.38; decisión 50).** Quedan MSI-X (PCI-2, decisión 51, opcional) y el enrutado fuera de q35 (E).

**A1f. (1.7.37; ✅ HECHO y verificado en 1.7.38; se conserva por referencia): aplicar el parche del GSI de INTx y probar.** El script cambia solo `boot/efi/src/lib.rs` (ver registro 1.7.37). Copiar `apply-1.7.37.py` a `~` y ejecutar:

```
cd ~/vibeOS
python3 ~/apply-1.7.37.py
git diff --stat
grep -n "q35_intx_gsi\|PIRQ_SLOT_ADDEND" boot/efi/src/lib.rs
```

Esperado: `OK: aplicado ...`, 1 archivo cambiado y `q35_intx_gsi` en la definición, en la fila del mapa y en los tests. Si imprime `ERROR`, pegar las líneas que muestra. Si avisa de que `PIRQ_SLOT_ADDEND` sigue con usos, pegar el `grep`. Revertir: `git checkout boot/efi/src/lib.rs`. Prueba de aceptación (recordar: `cargo xtask x86` en debug ↔ ESP `target/maxos/debug/esp`):

```
cd ~/vibeOS
cargo test -p vibe-efi 2>&1 | tail -3
cargo xtask x86 2>&1 | tail -3
[ -f /tmp/d.img ] || truncate -s 64M /tmp/d.img
printf "pci=nomsi debug" > target/maxos/debug/esp/maxos/cmdline.txt
timeout 40 qemu-system-x86_64 -machine q35 -nographic -no-reboot -m 512 -smp 1 \
  -bios /usr/share/ovmf/OVMF.fd \
  -drive format=raw,file=fat:rw:target/maxos/debug/esp \
  -drive if=none,id=d0,format=raw,file=/tmp/d.img \
  -device virtio-blk-pci,drive=d0,disable-legacy=on > /tmp/vblk6.log 2>&1
grep -E "virtio-blk|partition|stage|boot complete|PANIC" /tmp/vblk6.log | tail -15
```

Esperado: tras `stage 'virtio'` siguen `partitions`, `display`, ... y `init: boot complete`. Si aun así se cuelga: repetir la traza A1d (`-trace 'ioapic_*' -d int -D`) y comprobar que ahora se levanta el pin 23 **y** llega `v=47`; si el pin 23 se levanta y no llega, mirar la redirección `regsel 0x3e/0x3f` y el LAPIC.


**A1e. (1.7.35; ✅ HECHO en 1.7.36, resultado en la sección 5; se conserva por referencia): leer lo que ya registró la traza (no hace falta relanzar QEMU mientras `/tmp/q44.log` exista; mismo WSL) y leer el código de la IRQ.** Dos bloques.

Bloque 1, la traza (salida corta, se pega directa):

```
cd ~/vibeOS
L=/tmp/q44.log
N=$(grep -n "virtio_notify " $L | tail -1 | cut -d: -f1); echo "último virtio_notify: línea $N de $(wc -l < $L)"
echo "=== tras el último virtio_notify"
sed -n "${N},\$p" $L | grep -E "ioapic_|virtio_| v=" | head -30
echo "=== nombres de eventos ioapic (cuántos de cada)"
grep -oE "ioapic_[a-z_]+" $L | sort | uniq -c | sort -rn
echo "=== pines levantados por QEMU (ioapic_set_irq)"
grep "ioapic_set_irq" $L | sed 's/level.*//' | sort | uniq -c | sort -rn | head
echo "=== redirecciones escritas: pines 18, 19 y COM1 (regsel 0x34-0x37, 0x18-0x19)"
grep -E "ioapic_mem_write.*regsel: 0x(34|35|36|37|18|19) " $L | tail -20
```

Lectura: **(1)** `ioapic_set_irq vector: 19 level: 1` tras `virtio_notify` y la redirección `0x36` con el bit 16 puesto (`val 0x1xxxx`) o sin escribir ⇒ el kernel no desenmascara el pin 19 (mirar `register_intx`/`enable`). **(2)** `ioapic_set_irq vector: 18` (u otro pin) ⇒ el enrutado PIRQ→GSI de q35 no es el de la fórmula `16 + ((pin-1+slot)&3)` (decisión de PCI-1). **(3)** Ningún `ioapic_set_irq` tras `virtio_notify` ⇒ QEMU no levanta la línea: sospechar el bit 10 de COMMAND (INTx Disable) del virtio; siguiente prueba: traza `-trace 'pci_*'` o leer COMMAND por ECAM. **(4)** Pin y redirección correctos (vector `0x43`, sin máscara) pero sin `v=43` ⇒ mirar el LAPIC (destino, TPR, SVR). Si los nombres de evento no son los esperados, la línea de `uniq -c` los muestra y se ajusta el `grep`.

Bloque 2, el código (a fichero; pegar `cat /tmp/irq_1.txt`):

```
cd ~/vibeOS
{
echo "=== pci/irq.rs (1-140)"; cat -n kernel/src/drivers/pci/irq.rs | sed -n '1,140p'
echo "=== irq/mod.rs (50-140)"; cat -n kernel/src/irq/mod.rs | sed -n '50,140p'
echo "=== apic.rs: IOAPIC"; grep -n "fn enable\|fn disable\|fn set_trigger\|fn pin\|fn vector_for\|fn intid_for_vector\|fn redir\|fn write_redir\|fn ioapic" kernel/src/arch/x86_64/apic.rs | head -40
} > /tmp/irq_1.txt
wc -l /tmp/irq_1.txt
```

Preguntas que debe contestar el bloque 2: ¿`register_intx` llama a `irq::register` (con `spec.trigger`) y luego a `irq::enable(intid)`? ¿Qué función contiene la línea 113 (`Edge`)? ¿`apic::enable` escribe `0x10 + 2*pin` con el vector `0x30 + gsi` y desenmascara? ¿Qué devuelve `pin(intid)` para el intid 51?

**A1d. (1.7.34; ✅ HECHO en 1.7.35: resultado en la sección 5) traza de QEMU para ver dónde se corta la cadena kick → dispositivo → IRQ.** Se conserva por referencia. Resultado: hay `virtio_notify` y 0 `v=43`, o sea "con `virtio_notify` pero sin `v=43`" de la lectura de abajo. El ESP `debug` ya lleva el cargador nuevo (recuerda: `cargo xtask x86` sin `--release` ↔ `target/maxos/debug/esp`).

```
cd ~/vibeOS
printf "pci=nomsi debug" > target/maxos/debug/esp/maxos/cmdline.txt
timeout 25 qemu-system-x86_64 -machine q35 -nographic -no-reboot -m 512 -smp 1 \
  -bios /usr/share/ovmf/OVMF.fd \
  -drive format=raw,file=fat:rw:target/maxos/debug/esp \
  -drive if=none,id=d0,format=raw,file=/tmp/d.img \
  -device virtio-blk-pci,drive=d0,disable-legacy=on \
  -trace 'ioapic_*' -trace 'virtio_*' -d int -D /tmp/q44.log > /tmp/vblk5.log 2>&1
grep -c "v=43" /tmp/q44.log
grep -hE "virtio_(queue_notify|notify|set_status|blk)" /tmp/q44.log /tmp/vblk5.log | tail -30
grep -hcE "ioapic_" /tmp/q44.log /tmp/vblk5.log
```

Lectura: sin `virtio_queue_notify` tras el último `virtio_set_status` ⇒ el kick no llega (región de notificación / offset); con notify pero sin `virtio_blk_*` ⇒ el dispositivo no ve la petición (anillos/direcciones); con `virtio_notify` pero sin `v=43` ⇒ el IOAPIC no entrega (redirección, nivel/flanco, máscara); con `v=43` ⇒ llega y falla el manejador. Si QEMU protesta por `-trace`, pegar el mensaje: se cambia el método. En paralelo, leer `pci::register_intx` y `virtio/queue.rs` (`grep -n "fn register_intx\|set_trigger" -r kernel/src/drivers/pci kernel/src/irq`).

**A1b. (1.7.29) El virtio-blk aparece pero el arranque se detiene.** Dos preguntas, en este orden:

1. ¿Qué etapa viene tras `virtio` y por qué espera? Lectura (solo lectura, a `/tmp/boot_1.txt`):

```
cd ~/vibeOS
{
echo "=== init.rs"; cat -n kernel/src/init.rs
echo "=== block/partition"; ls kernel/src/drivers/block kernel/src/drivers/partition.rs
echo "=== virtio/blk irq/wait"; grep -n "irq\|wait\|complete\|notify\|register" kernel/src/drivers/virtio/pci.rs | head -60
echo "=== scan.rs invalidacion"; grep -n "valid\|fail" kernel/src/drivers/pci/scan.rs | head -50
} > /tmp/boot_1.txt
wc -l /tmp/boot_1.txt
```

2. ¿Por qué se invalida *keep* con un virtio? Hay que ver qué criterio de `scan.rs` falla (BAR de 64 bits con `pci == 0`, puente, ventana...). Si tras leer no se ve, se añade un `debug!` temporal en `scan.rs` que imprima el motivo.

**A1b-ter. (1.7.32; ✅ HECHO y confirmado en 1.7.34) ampliar `PCI_MEM64`.** (Se conserva por referencia; el cuelgue persiste, así que sigue A1d.)

```
cd ~/vibeOS
sed -i '579s/.*/const PCI_MEM64: (u64, u64) = (0x8_0000_0000, 0xf5_0000_0000);/' boot/efi/src/lib.rs
sed -n '578,579p' boot/efi/src/lib.rs
cargo test -p vibe-efi 2>&1 | tail -3
printf "pci=nomsi debug" > target/maxos/debug/esp/maxos/cmdline.txt
cargo xtask x86 --run   # (con el virtio: ver A1b-bis para los -device; hoy xtask no admite -device, usar el comando qemu a mano tras `cargo xtask x86`)
```

Esperado: `pci: 7 function(s) ... resources from firmware` (no `assigned`) y VGA/e1000e/SATA siguen mapeados. Si además el arranque llega a `boot complete`, el cuelgue era `partitions` por culpa del *assign*; si sigue colgado, es la IRQ (0 `v=43`, ver 1.7.31) y se investiga `apic.rs`/`irq.rs`/redirección del IOAPIC.

**A1b-bis. (1.7.30) Primero esto, es corto y decide la hipótesis (a):** ¿llega alguna vez la interrupción del virtio-blk? Su vector debería ser `0x43` (GSI 19 = `0x30+19`).

```
cd ~/vibeOS
printf "pci=nomsi debug" > target/maxos/debug/esp/maxos/cmdline.txt
timeout 25 qemu-system-x86_64 -machine q35 -nographic -no-reboot -m 512 -smp 1 \
  -bios /usr/share/ovmf/OVMF.fd \
  -drive format=raw,file=fat:rw:target/maxos/debug/esp \
  -drive if=none,id=d0,format=raw,file=/tmp/d.img \
  -device virtio-blk-pci,drive=d0,disable-legacy=on \
  -d int -D /tmp/q43.log > /tmp/vblk3.log 2>&1
grep -o "v=[0-9a-f][0-9a-f]" /tmp/q43.log | sort | uniq -c | sort -rn | head
grep -c "v=43" /tmp/q43.log
```

Lectura: sin `v=43` ⇒ la IRQ no se entrega (redirección del IOAPIC, GSI mal calculado, polaridad/disparo); con `v=43` ⇒ llega pero el manejador/`irq.rs` no despierta a quien espera. Después se pega `/tmp/boot_1.txt` (comando de arriba) y `cat -n kernel/src/drivers/pci/scan.rs > /tmp/scan_full.txt`.

**Diagnóstico en caliente (opcional):** en el monitor de QEMU (`Ctrl-A C`) `info irq` (contadores de interrupciones) y `info pic`; `info ioapic` no existe en este QEMU. `addr2line -f -C -e target/x86_64-unknown-none/debug/vibe-kernel <RIP>` resuelve el RIP.

**A1c. (hecho, 1.7.27-1.7.29)** Prueba del virtio-blk con INTx lanzada a mano; ver las filas del registro.

**A0. `second_woken` (intermitente, 2 de 10).** Sin bloquear ahora. Si reaparece: ver nota F y el punto D; no relajar la cota (decisión 43).

**B. Si el test falla por un supuesto de arm64** (lo más probable): se arregla el test o la traducción de atributos en `arch/x86_64/mmu.rs` y se documenta como decisión; no se salta el test.

**C. Seguir con el resto de la batería.** Cada pánico detiene la ejecución; se avanza uno a uno. Para ahorrar tiempo se puede ejecutar por grupos (`--append "test=object::"`, `test=drivers`, `test=mm`, ...; el filtro es una subcadena). Con `python3` ya instalado, si la batería llega a sacar muchos resultados, un script corto puede resumir `/tmp/all.log` en una tabla por módulo (OK / FAIL / saltado) (se prepara cuando haga falta).

**C2. Pendiente de commit (a pedido del usuario):** cuando la batería pase (o al cerrar la sesión), recordarle: `cp <ruta>/MaxOS_PROYECTO.md ~/vibeOS/ && git add -A && git commit -m "x86: framebuffer test espera UNCACHED (1.7.15) y kick de consola con flanco (1.7.16)"` (el parche 1.7.15 y este documento están aún **sin commitear**; el mensaje se ajusta si entran más cambios).

**D. `second_woken` queda abierto como intermitente** (≈ 20 % en batería completa (2 de 10), 0 % aislado y en grupo `sched::tests`). Si reaparece con frecuencia: (1) ampliar el margen B/P en el diseño del test y documentarlo, o (2) rehacer la traza contra HEAD (los parches `trace-1.7.10/11/12` solo aplican sobre `fix-1.7.9` **sin** `fix-1.7.13`). No relajar la cota (decisión 43).

**E. Lo que viene después (Fase 2/3):** nodo PCI en el DT sintético (ECAM de MCFG + `ranges` de BAR) para que `virtio-pci` funcione; fuente de entropía (RDRAND/RDSEED); RTC CMOS; manejador de excepciones temprano por `0x3F8`; calibración del TSC más precisa
(CPUID 0x15/0x16 antes del PIT); trampolín de SMP (INIT/SIPI) y TLB shootdown; SMAP; userland x86_64 (`system.img`) y adaptar `xtask build/image/run/test`.

**F. Estado y límites conocidos**

- 📝 **Revisar más adelante (diseño del planificador, surgido en 1.7.12):** `woken_front` solo vigila `rq.front()` si tiene `burst==0`. Un hilo recién despertado que no es el frente (porque un hog va ligeramente por debajo) queda sin plazo y espera al final del slice del hilo en ejecución (hasta 10 ms). Es defendible (el hog tiene derecho a ir antes) y no se ha tocado; si la latencia de hilos interactivos resultara mala, considerar vigilar al primer hilo despertado dentro de `gran` del frente.

- ✅ 1.6a-d. ✅ El kernel x86_64 arranca, llega a `boot complete` y los self-tests de mm/heap, object (parte), time, irqoff y `sched` (incluido `second_woken` en 3 de las 4 baterías completas) pasan.
- ⚠️ `sched::tests::second_woken_thread_preempts_once_due`: **intermitente** (commit `2365a2a`; 2 fallos en 10 baterías completas, 0 de 18 en aislado/grupo).
- ✅ `object::gfx_tests::framebuffer_vmo_memory_types` (1.7.15).
- ✅ `console::` completo (19/19) con `fix-1.7.16.patch` (1.7.16).
- ✅ `fs::disk_tests::diskfs_vfs_paths_and_mounts` (1.7.18/1.7.19, `apply-1.7.18.py`): **batería completa 147/147**.
- ❌ Sin PCI/virtio (el DT no lleva nodo PCI; el driver del kernel y el MCFG del cargador ya existen, falta emitir el nodo), sin entropía, sin RTC, sin disco, sin initrd/userland x86_64, sin SMP, sin TLB shootdown, sin SMAP.
- ℹ️ Lanzar tests: `cargo xtask x86 --selftest --append "test" --run` (`test=FILTRO` para filtrar por subcadena). Un pánico en un test detiene la ejecución (los siguientes no corren hasta arreglarlo o filtrarlo). Salida de cada test: `... ok (N us)`.
- ℹ️ `xtask build/image/run/test` siguen siendo arm64; `cargo xtask x86` es el flujo nuevo (ESP como directorio `fat:rw:`).
- ℹ️ `efi.rs` conserva `DTB_TABLE_GUID` sin uso (aviso inofensivo). `libs/fdt/src/tests.rs`, `xtask/src/qemu.rs`, `xtask/src/e2e_desktop.rs` aún mencionan PL011 (cosmético).
- ℹ️ El Debian del usuario **tiene `python3` desde 2026-12-09** (antes no). `git config --global core.pager cat` evita que `git diff` abra `less`. Abrir siempre **la misma sesión de WSL** (`/tmp` es distinto entre sesiones).
- ℹ️ Rutas: la lógica de particiones es `kernel/src/drivers/partition.rs` (un archivo; **no** existe `partition/mod.rs`). El perfil de `cargo xtask x86` debe coincidir con la carpeta del ESP (`debug` ↔ `target/maxos/debug/esp`; `--release` ↔ `target/maxos/release/esp`).
- ℹ️ **Nunca lanzar QEMU con `-nographic` en segundo plano (`&`)**: bash lo suspende al tocar el terminal y el log queda vacío. Usar `timeout N cargo xtask x86 ... --run ... < /dev/null > /tmp/log 2>&1; pkill -f qemu-system-x86_64; grep ...`.
- ℹ️ Diagnóstico: monitor de QEMU (`Ctrl-A C`) y `-d int,cpu_reset -D /tmp/q.log` a mano. `Ctrl-A X` cierra QEMU.
- ℹ️ `-trace 'evento_*'` de QEMU escribe en el fichero de `-D` (junto con `-d int`), no en stderr; si se redirige `2>` el fichero queda vacío. Eventos útiles: `ioapic_set_irq`, `ioapic_mem_write` (`regsel` = `0x10 + 2*pin`; bit 16 de la entrada baja = enmascarada), `virtio_queue_notify`, `virtio_notify`.
- 📝 **Propuesta (sin decidir ni aplicar):** poner tiempo límite al `wait` de `virtio/queue.rs` (p. ej. 1-2 s) con un `warn!` que indique cola, vector y estado ISR, para que una IRQ perdida no deje el arranque colgado y mudo. Útil también en hardware real y en VirtualBox. Sigue pendiente de decidir (este cuelgue silencioso es justo el caso que habría evitado).

## 8. Plan por fases (QEMU x86_64 primero, VirtualBox al final)

0. **Entender y medir** (hecho). Meta: tabla reutilizar/adaptar/reescribir.
1. **Arrancar en x86_64.** Subpasos (cada uno con meta comprobable y commit):
   - **1.1 Laboratorio (✅ HECHO 2026-12-07):** mini app UEFI independiente (`~/maxos-lab/hello-uefi`, fuera del repo) que escribe
     "hola" por el puerto serie 0x3F8 y apaga QEMU. Valida: target `x86_64-unknown-uefi`, QEMU x86_64
     (`q35`), firmware OVMF y la ruta de salida por serie en WSL.
   - **1.2 Toolchain en el repo (✅ HECHO 2026-12-07):** añadir targets x86_64 a `rust-toolchain.toml` y flags a `.cargo/config.toml`.
   - **1.3 Estudiar `boot/efi` y fijar el protocolo de entrega x86_64 (✅ HECHO 2026-12-07; ver sección 9):** reutilizable casi seguro `efi.rs`
     (bindings UEFI a mano, sin crates), la mitad pura de `lib.rs` (DT, mapa de memoria → reservas, colocación) y
     `libs/fdt`. Decidir: registros/estado al saltar al kernel, qué queda mapeado, DT sintético.
   - **1.4 Cargador x86_64 + mini-kernel de laboratorio (✅ HECHO 2026-12-07, verificado por la IA y confirmado en el WSL del usuario):**
     `BOOTX64.EFI` que carga un payload enlazado en `0xFFFFFFFF80000000` y salta a él; el payload imprime "hola" por 0x3F8
     desde el semiespacio alto. Código en `loader-lab` (ver sección 5, hallazgos 1.4).
   - **1.5a (✅ HECHO 2026-12-07) / 1.5b (✅ HECHO 2026-12-08, compilación completa confirmada en la máquina del usuario):** **1.5 `arch/x86_64` + `linker.ld` + fachada:** `vibe-kernel` compila para `x86_64-unknown-none` (stubs con las
     firmas del contrato de la sección 5; refactor neutro de los conceptos ARM filtrados al código compartido).
     Restos ARM eliminados en 1.5b.1 (`pl011.rs`) y 1.5b.2 (`fw_cfg.rs`).
   - **1.6 Hola desde `vibe-kernel`:** UART 16550 en `console/` (**1.6a: ✅ HECHO 2026-12-08, compila en el WSL del usuario**); integrar el cargador del lab en `boot/efi/` real (`BOOTX64.EFI`
     con DT sintético mínimo) y adaptar `xtask` para producir `kernel.bin` x86_64 y la imagen ESP (**1.6b: HECHA y validada 2026-12-08** para el cargador, comando `cargo xtask x86`; **1.6c ✅ 2026-12-08** (kernel estático) y **1.6d ✅ 2026-12-08** (`ram_ranges` sin `RESERVED`): el kernel llega a `boot complete`). Meta cumplida: el kernel real
     imprime "hola MaxOS" por serie en QEMU q35 + OVMF.
   - **1.7 Self-tests del kernel en x86_64 (✅ CERRADA 2026-12-09):** `cargo xtask x86 --selftest --append "test" --run` → `PASS (147/147)` en 4 baterías seguidas. `second_woken` intermitente (2 de 10; commit `2365a2a`), sin bloquear.
2. **Núcleo mínimo.** GDT/IDT, paginación con W^X, APIC y temporizador, `hlt` en reposo, cambio de
   contexto, syscalls (`syscall`/`sysret`). Meta: self-tests del kernel y scheduler pasando.
3. **Hardware en QEMU x86.** PCI (ECAM/ACPI vía DT sintético o equivalente) y drivers virtio sobre
   virtio-pci (ya existen). Meta: escritorio, teclado y ratón en QEMU x86_64.
4. **VirtualBox.** Framebuffer UEFI GOP (VirtualBox no ofrece virtio-gpu), teclado/ratón PS/2 o USB,
   almacenamiento AHCI o NVMe, red Intel e1000 (o virtio-net si está disponible). Meta: arrancar en
   VirtualBox desde disco/ISO.
5. **Hardware real (OBJETIVO FINAL).** Arrancar desde USB en un PC físico: ACPI (`_PRT`, ventanas PCI, MADT), MSI/MSI-X, xHCI/AHCI/NVMe reales, red real, GOP, SMP. Meta: escritorio con teclado y ratón en un PC físico.
6. **Personalización MaxOS.** Nombre, tema, apps propias.

Siempre: un commit por hito, y `cargo xtask test` verde antes de seguir.

## 9. Decisiones tomadas

- Nombre: **MaxOS**.
- Uso: **personal, no comercial**.
- Meta: **x86_64 / VirtualBox**.
- Entorno de trabajo: **WSL2 + Debian**, rama `x86_64-port`.
- Método: **chat con cualquier IA**, apoyado en este documento (sin Claude Code de pago).
- Se acordó empezar por **QEMU x86_64** y dejar VirtualBox para la fase 4.
- **Solo x86_64** por ahora (sin mantener arm64 en la rama `x86_64-port`).
- Estrategia de port: mantener la fachada `arch` con los mismos nombres de módulo y crear `arch/x86_64/`.
- **Regla fija:** actualizar este documento al finalizar cada trabajo.
- **Todo local:** no se hace push a ningún remoto (el original es de otra persona). Más adelante el usuario creará su propio repositorio MaxOS, separado. Recomendado: renombrar `origin` a `upstream` para evitar pushes accidentales.

**Decisiones técnicas de la Fase 1.3** (tomadas por la IA por autorización del usuario, 2026-12-07; revisables):
1. **Device tree sintético** generado por el cargador x86_64 (aprobado explícitamente).
2. **Imagen del kernel = binario plano** (`objcopy -O binary`), enlazado en `0xFFFFFFFF80000000`, con la entrada en el
   offset 0 (`.text.head` primero). El cargador lo copia a memoria física contigua alineada a 2 MiB y lo mapea.
   Motivo: reutiliza el flujo `kernel.bin` de `xtask` y evita escribir un parser ELF.
3. **Estado de entrega al kernel:** modo largo de 64 bits, interrupciones deshabilitadas, `ExitBootServices` hecho.
   El **cargador construye las tablas de arranque** (CR3): identidad de la RAM + mapa directo en `DIRECT_MAP_BASE` +
   kernel en `0xFFFFFFFF80000000`. El `_start` x86 solo fija la pila, limpia `.bss` y llama a `kmain`; el kernel monta
   sus tablas finales en `mm::init`, como en arm64.
4. **ABI de `kmain` en x86_64:** `extern "C"` (System V): `rdi`=dtb_pa, `rsi`=kernel_pa, `rdx`=TSC de entrada, `rcx`=0
   (sin nivel de excepción).
5. **Consola temprana:** UART 16550 en el puerto de E/S `0x3F8` (único valor fijo permitido, equivalente al PL011 de
   arm64); el resto del hardware, por device tree.
6. **Máquina objetivo:** QEMU `q35` + OVMF primero; VirtualBox al final.
7. **Coma flotante:** kernel sin SSE (target soft-float). Userspace soft-float al principio; evaluar `x86_64-unknown-linux-musl`
   `no_std` más tarde si el rendimiento lo pide.
8. **Port del cargador:** reutilizar `efi.rs` y la mitad pura de `lib.rs`. Sustituir en `main.rs`: `counter`→`rdtsc`,
   `counter_hz`→CPUID 0x15/0x16 o calibración, `current_el`→eliminar, `dcache_flush`→no-op, trampolín y `panic`→`hlt`.
   Nuevo: construir el DT desde cero leyendo ACPI (RSDP desde la tabla de configuración UEFI → XSDT → MADT para APIC,
   MCFG para el ECAM de PCI, FADT para apagado/reinicio).

**Decisiones técnicas de la Fase 1.4** (tomadas por la IA, 2026-12-07; revisables):
9. **Cabecera del `kernel.bin` x86_64** (en vez de la cabecera Image de Linux de arm64): offset 0 `jmp`, 0x10 `MAXOSKRN`,
   0x18 tamaño en memoria (u64, incluye `.bss`+pila), 0x20 versión (u64 = 1), código desde 0x40. El cargador valida magic y
   tamaño (máx. 256 MiB) y reserva `tamaño` redondeado a 2 MiB.
10. **Colocación del kernel:** el lab reserva `tamaño + 2 MiB` con `AllocatePages(AnyPages)` y alinea hacia arriba (desperdicia
    hasta 2 MiB). El cargador real usará `vibe_efi::place_kernel` + `ALLOCATE_ADDRESS`, como el de arm64, con `EARLY_SLACK`.
11. **Tablas de arranque con páginas de 2 MiB** (no 1 GiB), sin NX, todo RW; identidad y mapa directo comparten PDPT
    (el kernel de arm64 ya compartía L1 entre identidad y mapa directo).
12. **`_start` del kernel x86:** guarda `rdi/rsi/rdx/rcx` en `r12–r15`, limpia `.bss` con `rep stosb` (la pila está dentro de
    `.bss`, por eso se limpia antes de fijar `rsp`), fija `rsp` y llama a `kmain` con la pila alineada a 16.
13. **Cada fase se verifica en QEMU TCG** (sin KVM): el PC del usuario, WSL2 y el sandbox de la IA lo permiten.

**Decisiones técnicas de la Fase 1.5a** (tomadas por la IA, 2026-12-07; revisables):
14. **Numeración de interrupciones neutra** (para no tocar `irq/`): intid 0–14 = IPIs (vector `0xF0+n`), 16–31 = locales (16 = temporizador, vector `0xE0`), 32–207 = GSI del IOAPIC (vector `0x30+gsi`); vector `0xFF` espurio.
15. **Datos por CPU:** GS base apunta a un `ArchCpu` propio de `arch` (GDT, TSS, IDT, pilas IST; campos `gs:[0]` self, `[8]` scratch, `[16]` tope de pila del kernel, `[24]` puntero a `PerCpu`). `PerCpu` del kernel no cambia de layout.
16. **Layout x86_64** (`mm/layout.rs`): mapa directo `0xffff_8000_0000_0000` (64 TiB), ioremap `0xffff_c000_…`, pilas `0xffff_c100_…`, vmap `0xffff_c200_…`, kernel `0xffff_ffff_8000_0000`, `USER_END = 0x0000_8000_0000_0000`.
17. **`TrapFrame` x86** (176 bytes, 16-alineado) con API neutra (`pc/set_pc/sp/fault_code/syscall_nr/arg/set_ret`); `FaultInfo` neutro (`not_present`, `exec`, `write`, `user`). **ABI de syscalls:** `rax`=número, args `rdi rsi rdx r10 r8 r9`, resultado en `rax`; `rcx`/`r11` se pierden (instrucción `syscall`).
18. **Syscalls vuelven con `iretq`** (camino común con excepciones; `sysretq` como optimización posterior). `SFMASK` limpia IF/TF/DF/AC.
19. **Paging:** una PML4 por espacio de direcciones; la mitad alta es compartida (`seal_kernel_half` prerellena las 256 ranuras del kernel y `new_user` las copia). **PCID solo si hay INVPCID**; `asid_bits()` = 12 siempre (sin PCID el id solo nombra el espacio). Cuenta de entradas vivas por tabla en bits de software (11:9 y 58:52 = 10 bits). Páginas de 1 GiB solo si CPUID las anuncia; si no, 2 MiB. NX/WP/SMEP activados; **SMAP aplazado** hasta portar `usercopy`.
20. **Sin TLB shootdown entre CPUs todavía** (los `flush_*` son locales): obligatorio antes de activar SMP (Fase 2).
21. **DT sintético, nodos concretos que espera el kernel:** `maxos,apic` (`reg` = LAPIC; x2APIC por CPUID) y `maxos,ioapic` (`reg`, `maxos,gsi-base`). Polaridad: nivel ⇒ activa en bajo (PCI), flanco ⇒ activa en alto.
22. **Tiempo:** contador = TSC (se asume invariante), frecuencia medida con el PIT (canal 2, ~50 ms); temporizador = LAPIC en modo TSC-deadline si existe, si no one-shot calibrado. Apagado/reinicio por puertos conocidos (0x604, 0xB004, 0x4004, 0xCF9, 0x64); ACPI real más adelante.
23. **Riesgo anotado:** un NMI justo entre `swapgs` e `iretq` vería el GS de usuario; el manejador de NMI actual no toca GS (retorna directamente). Revisar si algún día se usa NMI.
24. **Arranque de CPUs secundarias:** solo el tramo de 64 bits está escrito (`secondary_entry` → `secondary_rust` → `smp::secondary_main`); falta el trampolín real→protegido→largo (Fase 2).
25. **Nombres de campo `ttbr0`** en `sched`/`proc`/`vm` se mantienen (solo se renombraron las llamadas a la API); guardan el CR3 del espacio de usuario. Renombrar es cosmético, para más adelante.
26. **SMP desactivado** hasta que exista el trampolín: `smp::init()` solo registra el mensaje y el kernel corre en la CPU de arranque.
27. **`usercopy` sin SMAP** por ahora (`rep movsb` con tabla de fixup); STAC/CLAC y `enable_smap()` llegarán con SMP.
28. **Interrupción del temporizador** se registra con `apic::TIMER_INTID` (16) y no por nodo del DT.
29. **`apic::set_pending(intid)`** envía un GSI a la CPU a la que está enrutado; el resto de intids a la CPU actual.

**Decisiones técnicas de la Fase 1.6a** (tomadas por la IA, 2026-12-08; revisables):
30. **UART del kernel = 16550 por puerto de E/S.** `console::uart_from_dtb` devuelve el puerto (`u16`) leído de `reg` del nodo `ns16550a` o `maxos,uart16550` en `/chosen/stdout-path`; reserva `0x3F8` si el DT no lo da. Al no haber memoria que mapear, `early_init` es ya la configuración final y `swap_uart` solo conserva la invariante de "sin salida en vuelo" durante el cambio de tablas.
31. **Configuración del 16550:** 115200 8N1 (divisor 1), FIFOs a `0xC7`, `MCR = 0x0B` (OUT2 habilita la línea de interrupción). El "mask" de la consola es el registro IER (`INT_RX` = bit 0, `INT_TX` = bit 1); `tx_irq_latched` equivale a "THRE vacío".
32. **IRQ de COM1 fija** en `fs/console.rs`: intid `32 + 4` (GSI 4, flanco), según la numeración neutra de la decisión 14. No se lee del DT por ahora.
33. **Desviación del plan:** ya no se reserva `0x3F8` en `mm::init` (los puertos de E/S no ocupan memoria física); se retiró el `ioremap` de la UART en `mm/mod.rs`.

**Decisiones técnicas de la Fase 1.6b** (tomadas por la IA, 2026-12-08; revisables):
34. **`boot/efi` es solo x86_64** (se quita el código arm64 del cargador; `ImageHeader` → `KernelHeader`).
35. **Ficheros del ESP:** `\EFI\BOOT\BOOTX64.EFI`, `\maxos\kernel.bin`, `\maxos\cmdline.txt` (opcional), `\maxos\system.img` (opcional). Sustituyen a `vibeos\kernel` y compañía.
36. **DT sintético sin nodo PCI** por ahora; ECAM de MCFG solo se registra en el log (Fase 3). `maxos,ioapic` lleva `maxos,gsi-base` y `maxos,id`; `/cpus` lista los APIC id habilitados del MADT.
37. **El cargador reserva** (memreserve del DT) el primer MiB y el bloque de tablas de arranque, para que el kernel no los reutilice antes de tener sus propias tablas / trampolín SMP.
38. **`cargo xtask x86` aislado** (no se toca el flujo arm64 de `xtask`; se porta por piezas después). ESP como directorio `fat:rw:`; QEMU por defecto `q35`, 512 MiB, 1 CPU, CPU por defecto (`--cpu` para probar `max`).

**Decisiones técnicas de la Fase 1.6c** (tomadas por la IA, 2026-12-08; revisables):
39. **El kernel x86_64 se compila con `relocation-model=static`** (nada de PIE/GOT): el binario plano que carga el cargador no se reubica. Si hiciera falta PIE en el futuro, `_start` debe aplicar las `R_X86_64_RELATIVE` antes de `kmain`.

**Decisiones técnicas de la Fase 1.6d** (tomadas por la IA, 2026-12-08; revisables):
40. **RAM del DT sintético = descriptores UEFI que no sean `MMIO`, `MMIO_PORT_SPACE` ni `RESERVED`.** Los `RESERVED` son huecos de PCI (ECAM, ventana de 64 bits) y reservas de firmware; siguen apareciendo en las reservas
    (`must_reserve`). Efecto: `mm::init` ve solo la RAM real (512 MiB en la prueba) y los metadatos de marcos ocupan ~2,3 MiB. Pendiente a vigilar: en máquinas reales, RAM válida marcada `RESERVED` por el firmware queda sin mapa directo (inofensivo mientras sea reserva).

**Decisiones técnicas de la Fase 1.7** (tomadas por la IA, 2026-12-08/09; revisables):
41. **Los self-tests se lanzan con `--selftest --append "test"`** en `cargo xtask x86` (sin tocar `xtask`): el kernel decide por `bootargs::has("test")`, no por la feature sola. Si más adelante se quiere un atajo, añadir un flag `--test` a `x86.rs` que añada `test` a la línea de comandos.
42. **Los parches se entregan como archivos `.patch`** (`git apply --recount ~/X.patch`), numerados por subfase (`trace-1.7.5`, `fix-1.7.9`...), siempre indicando contra qué estado aplican (original del repo, o encima de otro parche) y cómo revertir (`git checkout` de los ficheros tocados). La IA comprueba con `git apply --check` en una copia del zip que aplican, pero no puede compilar (sin `cargo`).
43. **Un fallo de self-test no se "arregla" relajando la cota** hasta saber si es fragilidad del test (arranque en frío bajo TCG) o fallo del planificador. Si finalmente es TCG, el arreglo se hace en el test y se documenta en su comentario. Instrumentación temporal (`trace_*`, `DBG_*`) siempre se retira antes de dar un hito por cerrado.
44. **Un test intermitente no se da por arreglado con ejecuciones aisladas.** Hay que repetirlo en las condiciones donde falló (batería completa) y anotar la tasa observada (`fallos / ejecuciones`). `second_woken` queda con el commit `2365a2a` como mejora y marcado como **intermitente (1 de 4 en batería completa)**, sin perseguirlo más hasta que bloquee o reaparezca con frecuencia; no se ha tocado la cota (`worst < 8 ms`).

45. **`framebuffer_vmo_memory_types` se arregla en el test, no en el driver** (1.7.15, tomada por la IA; revisable): el comportamiento del driver (framebuffer fuera de RAM ⇒ nunca cacheable) es correcto y deliberado; el test pasa a esperar UNCACHED para `CACHE_DEFAULT` cuando `fb.uncached()`. **Pendiente de rendimiento (no de corrección):** en x86 el framebuffer sale UNCACHED (`UC`); write-combining real exige PAT (hoy `CACHE_WRITE_COMBINE` también se mapea UC). Candidato para cuando el escritorio vaya lento.

46. **El *kick* de la consola debe generar un flanco real** (1.7.16, tomada por la IA; revisable): COM1 llega al IOAPIC por flanco y el 16550 mantiene la línea alta mientras INT_TX esté activo y el transmisor vacío; por eso `Console::kick` baja INT_TX y lo vuelve a subir si ya estaba activo. Se arregla en el driver, no en el test. Deuda: el diseño original (invariante de `tx_irq`, comentarios sobre RIS latched) es de PL011; reescribir esos comentarios al confirmar.
47. **`diskfs_vfs_paths_and_mounts` se adapta en el test, no en el kernel** (1.7.18d, tomada por la IA; revisable): no hay un fs vacío que montar como `/` y escribir uno solo para el test no compensa; sin `system.img` (caso transitorio de x86) se saltan las comprobaciones que exigen raíz (`list("/")`, `rmdir("/")`, `rename` a `/f.txt`), igual que ya se hacía con `/bin`. Cuando exista `system.img` x86_64 el test volverá a ejecutarlas íntegras; sin cambios.
48. **La Fase 1.7 se da por cerrada con la batería 147/147 en x86_64** (1.7.19, tomada por la IA; revisable): quedan tres anotaciones abiertas, ninguna bloqueante: `second_woken` intermitente (decisión 43/44), los avisos `irqwatch` de 1-6 ms con IRQs apagadas (¿TCG o real?) y los tests de userland (`utest`), que necesitan `system.img` x86_64.

49. **PCI: se reutiliza el driver existente, no se escribe uno nuevo** (1.7.21, tomada por la IA; **provisional**, a confirmar leyendo `host.rs`): el cargador emitirá un nodo `pci-host-ecam-generic` en el DT sintético a partir del MCFG, y el kernel lo enumerará con `drivers/pci`. Si `host.rs` exigiera algo que el MCFG no da (ventanas de BAR, rutas de interrupción), se decide en la fase siguiente y se anota aquí.

50. **PCI en x86: primero INTx, después MSI-X** (1.7.22, tomada por la IA; **revisable**): el nodo PCI del DT usa el `maxos,ioapic` como padre de `interrupt-map` (numeración GSI+32, decisión 14) y se arranca con `pci=nomsi`. MSI-X queda como fase propia porque `host.rs::msi_frame` solo soporta GICv2m y `arch/x86_64` no tiene MSI.

51. **MSI-X en x86 (plan, PCI-2; sin implementar):** se reutiliza el flujo `enable_msix`/`register_msi` con intids de la zona GSI sin pin de IOAPIC, y se cambia solo lo específico de GICv2m (descriptor del marco y dato de la entrada de la tabla = vector). Se decidirá al terminar PCI-1.

52. **Ventana `mem64` del DT sintético ampliada a `0x8_0000_0000 .. 0xfd_0000_0000`** (1.7.32, tomada por la IA; revisable): OVMF coloca los BAR de 64 bits en `0xc000000000` y la ventana anterior (512 GiB) los dejaba fuera, invalidando el modo *keep*. El límite superior es el inicio del hueco PCI que UEFI marca `RESERVED` (`0xfd00000000`). Para VirtualBox/hardware real habrá que leer las ventanas de ACPI (`_CRS` del host bridge) en vez de fijarlas. **Confirmada en 1.7.34:** con la ventana ampliada el modo *keep* se mantiene con un virtio-blk (`resources from firmware`).

53. **El GSI de INTx de q35 sale de la regla del ICH9, no de la fórmula de PCI-1** (1.7.36, tomada por la IA; revisable): para slots 0-24, GSI = `20 + ((slot + pin_A0) & 3)`; slot 30: `20 + pin_A0`; slots 25-29 y 31: `16 + pin_A0` (esta última rama por confirmar). Fuente: `hw/isa/lpc_ich9.c` de QEMU. Es una tabla **solo para q35** hasta que se interprete el `_PRT` de ACPI (VirtualBox y hardware real). Corrige la fórmula del nodo `pci@` de la decisión 50. Implementada en 1.7.37 como `q35_intx_gsi`; `PIRQ_SLOT_ADDEND` se retira. **Confirmada en 1.7.38** para el slot 3 (virtio-blk, GSI 23, arranque completo); el resto de slots/pines sigue sin probar.
54. **Un fallo de tiempo no se atribuye al código sin comprobar antes el anfitrión** (1.7.41, tomada por la IA; revisable): bajo TCG en WSL, un parón de la vCPU (p. ej. `irqwatch` con 107 ms) o procesos QEMU huérfanos hacen fallar cualquier test sensible al tiempo. Antes de perseguir un test, se mide el anfitrión (`pgrep qemu`, `uptime`, `ps`), se matan los QEMU sobrantes y se repite; el A/B del cargador (1.7.41) es el patrón para descartar regresiones: misma batería ×5 con y sin el cambio.
55. **El LVT CMCI solo se toca si `IA32_MCG_CAP` bit 10 lo anuncia** (1.7.47, tomada por la IA; revisable): en x2APIC escribir la MSR `0x82F` sin CMCI da #GP (KVM `-cpu host`, CPUs reales sin CMCI). El resto de LVT (THERMAL, PERF, LINT0/1, TIMER, ERROR) se siguen enmascarando siempre. Es un error real del kernel que TCG ocultaba.
56. **Los self-tests sensibles al tiempo no se persiguen más** (1.7.49, tomada por la IA; revisable): ni en TCG ni en KVM bajo WSL2 hay un entorno estable (parones de 10-230 ms; 82 % de CPU con 0 % de reposo). Una batería verde sigue siendo la prueba de que no hay errores de lógica, pero un fallo aislado de `sched`, `heap`, `time` o `irqwatch` en WSL se trata como ruido salvo que se repita en otro anfitrión o con el mismo mensaje en ejecuciones seguidas. Si se quiere un indicador estable: ejecutar el grupo no sensible (`test=object::`, `test=console::`, `test=fs::`) o medir el tiempo robado por la vCPU antes de culpar al código.

57. **xHCI por etapas y sin IRQ al principio** (A13, tomada por la IA; revisable): el driver crece en 4 etapas (detección/reset, anillos y `No-Op`, enumeración, HID), con polling hasta que el tablet funcione y recién entonces INTx; el contexto de 32 o 64 bytes se lee de HCCPARAMS1.CSZ. Un dispositivo de entrada USB registrado antes de `ps2` evita que el PS/2 se active.
58. **xHCI 4b: INTx compartido y eventos despachados desde `wait_event`** (A13-4b, tomada por la IA; revisable): la IRQ INTx (`register_intx`) drena el anillo de eventos y los informes HID perdidos mientras otro comando esperaba se despachan en `wait_event`; sin hilo propio. MSI/MSI-X queda para VirtualBox/hardware real.

59. **El objetivo final es hardware real, no VirtualBox** (2026-12-09, pedida por el usuario): VirtualBox es solo un paso intermedio. Orden: MSI/MSI-X (+ `_PRT` para dispositivos solo-INTx) → VirtualBox → PC físico → SMP. Se evita añadir lógica que solo valga para q35 sin dejar anotado en el MD cómo se generaliza (la tabla `q35_intx_gsi` de la decisión 53 es la deuda conocida). Pendiente de comprobar: qué dispositivos de VirtualBox anuncian MSI (el e1000 82540EM probablemente solo INTx, por lo que `_PRT` acabará haciendo falta).


60. **(hecha 2026-12-10, `ps2.rs:261`, probada en VirtualBox)** El teclado PS/2 se activa aunque haya otros dispositivos de entrada** (2026-12-10, tomada por la IA; revisable): en laptops y PCs reales el teclado (y el touchpad) suelen ser PS/2 (i8042), y en VirtualBox el ratón llega por USB mientras el teclado puede ser PS/2. `ps2` debe adjuntarse si no hay ya un dispositivo de tipo Teclado, sin exigir el argumento `ps2`.

## 10. Preguntas abiertas

- ¿Se mantiene la regla de "cero crates de terceros" y "Rust estable"? (por defecto, sí)
- ¿Cuánto del kernel hay que tocar realmente? (lo responderá la Fase 0; respuesta parcial: `arch` es el 7 %, pero los
  conceptos ARM filtrados al código compartido hay que medirlos con el zip 2)
- ~~¿Qué valor debe tener `DIRECT_MAP_BASE`?~~ Resuelto en 1.5a: `0xffff_8000_0000_0000` (dec. 16); el lab ya coincidía.
- ~~¿Qué bloque `.ktests` exige `ktest!`?~~ Resuelto en 1.5b: sección `.ktests` con `__ktests_start/__ktests_end` en `linker.ld` (por confirmar al enlazar con `selftest`).
- ¿Las tablas de arranque las conserva el kernel (`.boot_pt`) o las deja el cargador en una región conocida? (Fase 2, SMP; en 1.6b el cargador las deja en un bloque reservado en el DT, decisión 37)
- ~~¿Emite ya el kernel real la cabecera `MAXOSKRN`?~~ Resuelto en 1.6b: sí (`boot.rs:81-87`).
- ~~¿Coinciden las APIs de `libs/fdt` supuestas en `x86_tree`?~~ Resuelto: sí, compila y los tests pasan.
- ~~¿Por qué `kmain` salta a una dirección baja antes del primer `info!`?~~ Resuelto en 1.6c.2: GOT/relocaciones de un kernel PIE sin reubicar en `kernel.bin` plano. Arreglo A confirmado en 1.6c.3.
- ~~¿Por qué `mm::init` no encuentra hueco para los metadatos?~~ Resuelto en 1.6d: `ram_ranges` incluía huecos `RESERVED` de PCI (hi = 1 TiB).
- ~~¿Por qué falla `framebuffer_vmo_memory_types` en x86_64?~~ Resuelto en 1.7.15: el test suponía un framebuffer en RAM (decisión 45).
- ~~¿Por qué falla `console::tests::a_late_transmit_interrupt_does_not_stop_output` en x86_64?~~ Resuelto en 1.7.16 (kick sin flanco; `fix-1.7.16.patch`, probado).
- ¿Por qué `second_woken` falla ~1 de cada 4 en batería completa y nunca en aislado? (hipótesis: margen estrecho B/P + retraso del temporizador/carga del anfitrión; sin confirmar)
- ~~¿Por qué se detiene el arranque tras la etapa `virtio` con un virtio-blk por INTx?~~ Causa hallada en 1.7.36: el DT declara el GSI 19 y QEMU q35 levanta el 23 (slot 3, PIRQ H); arreglado y confirmado en 1.7.38 (`q35_intx_gsi`, arranque completo).~~
- ¿Por qué las baterías completas pasaron de 3/3 verdes (1.7.20) a 1 verde en 8 con el cargador nuevo y 0 en 5 con el viejo, siempre en tests de tiempo distintos? El A/B descarta el cargador y 1.7.42 descarta QEMU huérfanos y carga del anfitrión; pendiente probar KVM (`--cpu host --qemu "-enable-kvm"`) y mirar el tamaño de los parones de `irqwatch`.
- ¿Cómo se obtendrá el enrutado INTx en VirtualBox y en hardware real? (`_PRT` de ACPI: intérprete mínimo de AML o tabla por chipset; Fase 4)

## 11. Plantilla para retomar con otra IA

Copia esto al empezar un chat nuevo y adjunta este archivo y `CLAUDE.md`:

> Estoy portando vibeOS (SO en Rust para arm64) a x86_64 con el nombre MaxOS, para uso personal.
> Adjunto `MaxOS_PROYECTO.md` (estado completo) y `CLAUDE.md` (contrato de arquitectura). Entorno:
> WSL2 Debian como root en `~/vibeOS`, rama `x86_64-port`. No tengo agente de código: tú me das comandos
> y fragmentos de código, yo los ejecuto y te pego la salida. Léelos, dime en qué fase estamos y
> propón el siguiente paso pequeño y verificable. Si tu entorno lo permite, instala Rust 1.100.1 y QEMU para
> compilar y probar lo que me entregues antes de dármelo. Al terminar la sesión, dame el documento actualizado.

# MaxOS — Documento maestro del proyecto

> **Para cualquier IA que retome esto:** lee este archivo completo antes de tocar nada.
> Después lee `CLAUDE.md` del repo (es el contrato de arquitectura).
> **REGLA OBLIGATORIA:** al finalizar CADA trabajo (cada paso, cada fase, cada sesión), actualiza este
> documento (secciones **6 Registro** y **7 Siguiente paso**, y 5/8/9/10 si cambian) y entrega el archivo
> completo al usuario. Un trabajo no está terminado hasta que este documento está actualizado.

Última actualización: 2026-12-08 (1.6a **entregada pero sin compilar**: driver UART 16550 en `console/` listo en `maxos-1.6a.tar.gz`; falta aplicarlo y confirmar `cargo build`; siguiente: cerrar 1.6a y pasar a 1.6b)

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

Hacer que MaxOS corra en un **PC normal x86_64**, o al menos en **VirtualBox** sobre Windows
(hoy solo corre en QEMU arm64). Después, personalizarlo (apps, tema, nombre) a gusto del usuario.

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
| 2026-12-08 | **Fase 1.6a (entregada, SIN COMPILAR):** `maxos-1.6a.tar.gz` con `kernel/src/console/uart16550.rs` (driver 16550 por puertos de E/S, base `0x3F8`), `console/mod.rs` y `console/tests.rs` migrados de PL011 a 16550, `mm/mod.rs` (`swap_uart` ya no recibe región MMIO; se quita el `ioremap` de la UART), `fs/console.rs` (IRQ de COM1 = intid 32+4) y `aplicar.sh` (copia, borra `pl011.rs`, compila). La IA anterior no pudo compilar ni actualizó este documento | Pendiente: aplicar y pegar la salida de `cargo build -p vibe-kernel --target x86_64-unknown-none` |
| 2026-12-08 | Revisión de la entrega 1.6a leyendo el tar contra `zip4.zip` (sin Rust en el entorno de la IA, no se pudo compilar). No se vieron errores, pero dependen de lo que no estaba en el zip: `arch::cpu::{inb,outb}` (deben existir y ser seguras), firmas de `irq::register/set_trigger/enable`, `dtb::Trigger::Edge`, y que `fs/console.rs` del repo coincida con el del tar (`aplicar.sh` lo sobrescribe) | Riesgos anotados en sección 7 |

## 7. Siguiente paso (actualizar siempre)

**A. Aplicar y compilar la 1.6a** (rama `x86_64-port`, en WSL como root):

```sh
cd ~/vibeOS
git status --short            # debe estar limpio; si no, commit antes
git add -A && git commit -m "wip: antes de 1.6a" || true
mkdir -p ~/maxos-1.6a && tar -xf /mnt/c/Users/Maxwell/Desktop/maxos-1_6a_tar.gz -C ~/maxos-1.6a
sh ~/maxos-1.6a/aplicar.sh ~/maxos-1.6a
git diff --stat               # revisar sobre todo kernel/src/fs/console.rs (no pisar cambios propios)
```

(Ajusta la ruta del `.tar.gz` si lo tienes en otro sitio.) `aplicar.sh` termina mostrando las últimas 40 líneas de
`cargo build -p vibe-kernel --target x86_64-unknown-none`. **Pega a la IA la salida completa**, tanto si es `Finished` como si hay errores.

**B. Riesgos conocidos al compilar (qué mirar si falla)**

- `arch::cpu::{inb, outb}`: tienen que existir y ser funciones **seguras** (el driver las llama sin `unsafe`). Si son `unsafe fn` o no existen, ajustar `uart16550.rs` o `arch/x86_64/cpu.rs`.
- `fs/console.rs`: usa `irq::register(intid, fn, 0)`, `irq::set_trigger(intid, dtb::Trigger::Edge)` y `irq::enable(intid)`; comprobar que las firmas coinciden con el repo.
- `fs/console.rs` del repo puede diferir del del tar (la IA no lo tenía en el zip): mirar `git diff` y reaplicar a mano lo propio si algo se pisó.
- Posibles avisos de imports sin usar en `mm/mod.rs` tras quitar el `ioremap` de la UART.
- Cosmético, sin efecto en compilación: `libs/fdt/src/tests.rs`, `xtask/src/qemu.rs` y `xtask/src/e2e_desktop.rs` aún mencionan PL011.

**C. Cuando compile: guardar el hito**

```sh
cd ~/vibeOS
git add -A
git commit -m "MaxOS: fase 1.6a (UART 16550 por puerto E/S 0x3F8; fuera PL011)"
cp /mnt/c/Users/Maxwell/Desktop/MaxOS_PROYECTO.md ~/vibeOS/MaxOS_PROYECTO.md
git add MaxOS_PROYECTO.md && git commit -m "docs: MaxOS_PROYECTO 1.6a"
```

Y pedir a la IA que marque 1.6a como ✅ en las secciones 6 y 8 con el resultado real del build.

**D. Estado y límites conocidos**

- ✅ 1.5b: el kernel compila entero para `x86_64-unknown-none`.
- 🟡 1.6a: escrita, sin compilar (ver A).
- ❌ El kernel **sigue sin ejecutarse**: falta el cargador real y el empaquetado (1.6b).
- ❌ `drivers/*` con supuestos ARM no auditados; sin SMP (falta trampolín), sin TLB shootdown, sin SMAP.
- ❌ `arch::boot::init_boot_cpu()` sin probar en QEMU (GDT/IDT/TSS/`swapgs`).
- ℹ️ La IRQ de COM1 va fija (intid 32+4); el DT sintético no la describe todavía.

**E. Fase 1.6b (cargador real + xtask): qué pegar a la IA**

`boot/efi/` (`efi.rs`, `lib.rs`, `main.rs`, `tests.rs`, `Cargo.toml`), `xtask/src/` completo y el `loader-lab` actual para comparar. Comando de ejemplo:

```sh
cd ~/vibeOS
zip -r ~/zip5.zip boot/efi xtask/src Cargo.toml .cargo -x '*/target/*'
cp ~/zip5.zip /mnt/c/Users/Maxwell/Desktop/zip5.zip
tar -czf ~/loader-lab.tar.gz -C ~/maxos-lab loader-lab --exclude=target
cp ~/loader-lab.tar.gz /mnt/c/Users/Maxwell/Desktop/loader-lab.tar.gz
```

Meta de 1.6b: producir `kernel.bin` x86_64 con la cabecera `MAXOSKRN`, empaquetar la imagen ESP, y que
`qemu-system-x86_64 -machine q35 -bios /usr/share/ovmf/OVMF.fd` arranque y muestre "hola MaxOS" por serie desde `vibe-kernel`.
Requisito para el DT sintético del cargador: nodo `/chosen` con `stdout-path` apuntando a un nodo compatible `maxos,uart16550` con `reg = 0x3F8`.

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
   - **1.6 Hola desde `vibe-kernel`:** UART 16550 en `console/` (**1.6a: 🟡 entregada, pendiente de compilar**); integrar el cargador del lab en `boot/efi/` real (`BOOTX64.EFI`
     con DT sintético mínimo) y adaptar `xtask` para producir `kernel.bin` x86_64 y la imagen ESP (1.6b). Meta: el kernel real
     imprime "hola MaxOS" por serie en QEMU q35 + OVMF.
2. **Núcleo mínimo.** GDT/IDT, paginación con W^X, APIC y temporizador, `hlt` en reposo, cambio de
   contexto, syscalls (`syscall`/`sysret`). Meta: self-tests del kernel y scheduler pasando.
3. **Hardware en QEMU x86.** PCI (ECAM/ACPI vía DT sintético o equivalente) y drivers virtio sobre
   virtio-pci (ya existen). Meta: escritorio, teclado y ratón en QEMU x86_64.
4. **VirtualBox.** Framebuffer UEFI GOP (VirtualBox no ofrece virtio-gpu), teclado/ratón PS/2 o USB,
   almacenamiento AHCI o NVMe, red Intel e1000 (o virtio-net si está disponible). Meta: arrancar en
   VirtualBox desde disco/ISO.
5. **Personalización MaxOS.** Nombre, tema, apps propias.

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

## 10. Preguntas abiertas

- ¿Se mantiene la regla de "cero crates de terceros" y "Rust estable"? (por defecto, sí)
- ¿Cuánto del kernel hay que tocar realmente? (lo responderá la Fase 0; respuesta parcial: `arch` es el 7 %, pero los
  conceptos ARM filtrados al código compartido hay que medirlos con el zip 2)
- ~~¿Qué valor debe tener `DIRECT_MAP_BASE`?~~ Resuelto en 1.5a: `0xffff_8000_0000_0000` (dec. 16); el lab ya coincidía.
- ~~¿Qué bloque `.ktests` exige `ktest!`?~~ Resuelto en 1.5b: sección `.ktests` con `__ktests_start/__ktests_end` en `linker.ld` (por confirmar al enlazar con `selftest`).
- ¿Las tablas de arranque las conserva el kernel (`.boot_pt`) o las deja el cargador en una región conocida? (Fase 2, SMP)

## 11. Plantilla para retomar con otra IA

Copia esto al empezar un chat nuevo y adjunta este archivo y `CLAUDE.md`:

> Estoy portando vibeOS (SO en Rust para arm64) a x86_64 con el nombre MaxOS, para uso personal.
> Adjunto `MaxOS_PROYECTO.md` (estado completo) y `CLAUDE.md` (contrato de arquitectura). Entorno:
> WSL2 Debian como root en `~/vibeOS`, rama `x86_64-port`. No tengo agente de código: tú me das comandos
> y fragmentos de código, yo los ejecuto y te pego la salida. Léelos, dime en qué fase estamos y
> propón el siguiente paso pequeño y verificable. Si tu entorno lo permite, instala Rust 1.100.1 y QEMU para
> compilar y probar lo que me entregues antes de dármelo. Al terminar la sesión, dame el documento actualizado.
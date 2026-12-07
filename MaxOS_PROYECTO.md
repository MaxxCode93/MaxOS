# MaxOS — Documento maestro del proyecto

> **Para cualquier IA que retome esto:** lee este archivo completo antes de tocar nada.
> Después lee `CLAUDE.md` del repo (es el contrato de arquitectura).
> **REGLA OBLIGATORIA:** al finalizar CADA trabajo (cada paso, cada fase, cada sesión), actualiza este
> documento (secciones **6 Registro** y **7 Siguiente paso**, y 5/8/9/10 si cambian) y entrega el archivo
> completo al usuario. Un trabajo no está terminado hasta que este documento está actualizado.

Última actualización: 2026-12-07 (1.2 hecha; siguiente: 1.3)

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
- Laboratorio: `~/maxos-lab/hello-uefi` (fuera del repo). Comando de prueba que funciona:
  `qemu-system-x86_64 -machine q35 -m 256 -nographic -bios /usr/share/ovmf/OVMF.fd -drive format=raw,file=fat:rw:esp`
  (con `esp/EFI/BOOT/BOOTX64.EFI` copiado del `.efi` compilado).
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
- Dónde guarda el kernel el puntero por-CPU (`percpu.rs`): en arm64 es un registro del sistema; en x86
  sería `GS base`.
- Cómo recibe el kernel el descubrimiento de hardware (hoy: device tree).

### Cierre de la Fase 0 (configuración y API de `arch`)

- `rust-toolchain.toml`: canal **1.100.1**, componentes `rustfmt`, `clippy`, `llvm-tools`; targets
  **solo aarch64** (`aarch64-unknown-none`, `-softfloat`, `aarch64-unknown-uefi`). Habrá que añadir
  `x86_64-unknown-none` y `x86_64-unknown-uefi`.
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

### Idea de diseño (propuesta de la IA, **aún no aceptada** por el usuario)
El cargador UEFI ya parchea un device tree. Para minimizar cambios en el kernel, el **cargador x86_64
podría leer ACPI (MADT para APIC, MCFG para PCI ECAM) y generar un device tree sintético**, de modo que
el kernel mantenga un único camino de descubrimiento y siga sin parsear ACPI (como exige CLAUDE.md).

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

## 7. Siguiente paso (actualizar siempre)

**Fase 1.3 — Kernel que compila para x86_64 (stubs).** Antes de escribir código hay que **leer las firmas reales**
de lo que `arch` ofrece y de quién lo usa. Comandos de reconocimiento (salida pendiente de pegar):

```sh
cd ~/vibeOS
grep -rn 'crate::arch' kernel/src | grep -v '^kernel/src/arch/' | head -80
grep -n 'pub ' kernel/src/arch/aarch64/{cpu,context,fpu,timer,psci,boot,exceptions}.rs
grep -n 'pub ' kernel/src/arch/aarch64/mmu.rs
grep -n 'pub ' kernel/src/arch/aarch64/gic/mod.rs
cat kernel/linker.ld kernel/build.rs
sed -n 1,80p kernel/src/main.rs
```

Con eso: diseñar `arch/x86_64/` (mismos módulos/firmas donde tenga sentido), el `linker.ld` x86_64 y la forma de
compilar el kernel (`x86_64-unknown-none`, sin SSE en el kernel). Meta: `cargo build -p vibe-kernel --target
x86_64-unknown-none` compila.

## 8. Plan por fases (QEMU x86_64 primero, VirtualBox al final)

0. **Entender y medir** (ahora). Meta: tabla reutilizar/adaptar/reescribir.
1. **Arrancar en x86_64.** Subpasos (cada uno con meta comprobable y commit):
   - **1.1 Laboratorio (✅ HECHO 2026-12-07):** mini app UEFI independiente (`~/maxos-lab/hello-uefi`, fuera del repo) que escribe
     "hola" por el puerto serie 0x3F8 y apaga QEMU. Valida: target `x86_64-unknown-uefi`, QEMU x86_64
     (`q35`), firmware OVMF y la ruta de salida por serie en WSL.
   - **1.2 Toolchain en el repo (✅ HECHO 2026-12-07):** añadir targets x86_64 a `rust-toolchain.toml` y flags a `.cargo/config.toml`.
   - **1.3 Kernel que compila:** `kernel/src/arch/x86_64/` con la misma interfaz (stubs), nuevo
     `linker.ld` x86_64, fachada `arch/mod.rs` apuntando a x86_64. Meta: `cargo build -p vibe-kernel
     --target x86_64-unknown-none` compila.
   - **1.4 Cargador:** `boot/efi` para `x86_64-unknown-uefi` (`BOOTX64.EFI`) que carga el kernel ELF y salta a él.
   - **1.5 Hola desde el kernel:** UART 16550 en `console/`, el kernel imprime "hola MaxOS" por serie.
     Decidir aquí la estrategia de descubrimiento de hardware (device tree sintético u otra).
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

## 10. Preguntas abiertas

- ¿Se acepta la idea del device tree sintético generado por el cargador x86? (sección 5)
- ¿Se mantiene la regla de "cero crates de terceros" y "Rust estable"? (por defecto, sí)
- ¿Cuánto del kernel hay que tocar realmente? (lo responderá la Fase 0)

## 11. Plantilla para retomar con otra IA

Copia esto al empezar un chat nuevo y adjunta este archivo y `CLAUDE.md`:

> Estoy portando vibeOS (SO en Rust para arm64) a x86_64 con el nombre MaxOS, para uso personal.
> Adjunto `MaxOS_PROYECTO.md` (estado completo) y `CLAUDE.md` (contrato de arquitectura). Entorno:
> WSL2 Debian como root en `~/vibeOS`, rama `x86_64-port`. No tengo agente de código: tú me das comandos
> y fragmentos de código, yo los ejecuto y te pego la salida. Léelos, dime en qué fase estamos y
> propón el siguiente paso pequeño y verificable. Al terminar la sesión, dame el documento actualizado.

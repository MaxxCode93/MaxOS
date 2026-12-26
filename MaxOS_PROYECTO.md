# MaxOS — Documento maestro

> **IA que retome esto:** lee este archivo al inicio de cada sesión. Resume el estado, respeta las reglas de trabajo y actualiza las secciones 5 y 6 cuando haya cambios.
>
> **Alcance de esta recuperación:** el estado reciente de este documento procede de `main` en el commit `1cd56ee` (consultado el 2026-12-19). La rama de recuperación integra ese commit de `main`; para cambios posteriores, comprobar la revisión actual antes de dar por vigente este estado. El documento anterior completo se conserva en [`docs/historial/MaxOS_PROYECTO_7028165.md`](docs/historial/MaxOS_PROYECTO_7028165.md). Es histórico: contiene rutas, instrucciones y estados que pueden haber sido sustituidos; contrastar antes de ejecutar.

---

## 0. TRASPASO VIGENTE (Dec. 220, 2026-12-26): empieza aquí

Sustituye a lo que contradiga en secciones anteriores o en traspasos viejos. Base: commit `51d8d48` (Dec. 219). Trabajo en pausa por falta de créditos.

### Cómo trabajar con Maxwell
- Responder en español, breve y directo. Él suele pedir «procede»: elegir el siguiente paso, decir cuál y hacerlo.
- La IA no compila: compila y prueba él en WSL (`~/vibeOS`, como root) y pega la salida. Revisar el código contra las firmas reales y decir que no está compilado.
- Entrega: un parche `apply-*.py`, todo o nada (anclas que aparecen una sola vez) e idempotente, que también añade su «Dec. N» a este md. **Adjuntar el archivo**. El md entero solo si él lo pide.
- Antes de numerar: `grep -o "Dec\. 2[0-9][0-9]" MaxOS_PROYECTO.md`. Siguiente libre: **226**.
- Antes de empezar: leer el repo MaxxCode93/MaxOS (puede haber cambios suyos).
- Terminar siempre con los comandos exactos.

### Hecho
- **AI Chat funciona** (Dec. 208-216): GGUF local (Qwen2.5-Coder 3B Q6_K), ChatML, AVX2+FMA, caché KV, matmul en varios CPUs, detener, continuar, recorte de contexto, cancelar carga.
- **Dec. 218, UI fiel al mockup, bloque 1:** barra lateral, cabecera con «● estado», inicio con tarjetas, carga, caja de entrada compuesta, Lato Bold, `TextField::plain`.
- **Dec. 219, bloque 2:** burbuja del usuario a la derecha, negritas, listas, código en línea, tarjetas de código con color y «Copiar», cursor, bloques formados en vivo, `canvas(..).passive()`.
- Maxwell probó la 218 y la 219 el 2026-12-26: **todo funciona**.

### Dec. 221 (sin confirmar en pantalla)
«Recientes» guarda hasta 6 conversaciones **en memoria** (se pierden al cerrar): `ChatState::{new_chat, open, recent_titles}`, pruebas en `user/aichat/tests/recientes.rs`. Cargar un modelo ya no borra el chat: pasa a la lista. Al volver a una conversación, el siguiente mensaje reprocesa su historial. Tema claro revisado en el código: coincide con `Claro.dc.html`. Barra de título de 40 px: irá en un parche aparte (afecta a todas las ventanas).

### Dec. 222 (sin confirmar en pantalla)
Cabecera del chat en tarjeta (insignia, título, modelo y nº de mensajes, píldora de estado); tarjeta de contexto con barra (ámbar desde 75 %, coral desde 90 %), que sustituye a la marea; «Copiar respuesta»; fuera las trazas `aichat: diag`. Sigue: entrada de varias líneas, progreso del prompt, guardar conversaciones y recordar el modelo.

### Dec. 223 (sin confirmar en pantalla)
Caja de mensaje de varias líneas (`text_area` con `on_submit`: Enter envía, Mayús+Enter salta), crece hasta 5 líneas; la cabecera muestra «Leyendo el mensaje, N %» (`Model::set_progress`).
**Pendiente de Maxwell:** mejorar los ítems de chat (por concretar). Sigue: guardar conversaciones y recordar el último modelo.

### Dec. 224 (sin confirmar en pantalla)
Selector de archivos (`libs/app/src/dialogs.rs`): «Este equipo» con las unidades montadas, Documentos y Descargas; la ubicación se muestra como «Este equipo › unidad › carpeta». Abrir empieza en Este equipo. Dec. 221-223 confirmadas por Maxwell; `/Data` funciona con `~/maxos-data.img`.
Confirmada por Maxwell el 2026-12-26.

### Dec. 225 (sin confirmar en pantalla)
Nuevo diseño del selector (`dialogs.rs` + `chooser_art.rs`): tarjetas de unidades con icono según el tipo (datos, interna, extraíble) y barra de uso, **sin etiquetas de escritura/solo lectura**, carpetas del usuario, iconos a color en las listas y panel de vista previa. Boceto aprobado: https://claude.ai/artifact/92yRuY9FrmptGq7JHjNpud

### Dónde está cada cosa
- `user/aichat/src/app.rs`: estado, hilos de carga e inferencia, widgets, `Msg`, `add_message`, `on_piece`.
- `src/paint.rs`: todo el dibujo (medidas del mockup). `src/text.rs`: ajuste de línea y color de sintaxis (se prueba en host). `src/lib.rs`: `ChatState`, `segments`, `pretty_name`. Pruebas: `tests/aichat.rs`.
- `libs/agent/src/local.rs`: `LocalEngine`, ChatML. `libs/llm/src/model.rs` y `par.rs`: inferencia.
- `libs/ui`: `theme.rs` (paleta), `build.rs`, `widgets/` (`textfield.rs`, `textarea.rs`, `canvas.rs`).

### Diseño (criterio de Maxwell)
Fidelidad 100 % al mockup y creatividad sobre el estilo del sistema. Mockups: zip «MaxOS AI Chat: Obsidiana y aurora» (`Main`, `Inicio`, `Carga`, `Claro` `.dc.html`); **pedírselo a Maxwell**. Paleta oscuro / claro: fondo `#0B1417` / `#F1F7F6`; superficie `#142429` / `#FFFFFF`; acento `#32DFC0` / `#0B766C`; laguna `#5AB8F5` / `#1D6495`; ámbar `#F2B35B` / `#8A5300`; coral `#F2788C` / `#B32C45`. Fuentes Lato y Source Code Pro, radios 8/12 px.

### PLAN VIGENTE (2026-12-26)
| Dec. | Qué | Estado |
|---|---|---|
| 224 | Selector: «Este equipo», unidades, sin rutas internas | hecho |
| 225 | Selector: diseño nuevo | por probar |
| 226 | `<HOME>/.AppsData/<app>/{ajustes,datos,cache}` con API común en `libs/app` (p. ej. `AppDir::new("aichat")`); AI Chat guarda conversaciones (`.md`) y el último modelo | sigue |
| 227 | Migrar ahí las preferencias de las demás apps sin perder las actuales | pendiente |
| 228 | Ajustes: «Almacenamiento por app» (tamaño, vaciar caché, restablecer) | pendiente |
| 229 | Copia de seguridad de `.AppsData` en `.tar.gz` a una USB | pendiente |

Otros: mejorar los ítems de chat (por concretar con Maxwell); quitar las trazas `ps2: key byte`; `cargo test -p maxos-app` no enlaza en el host (`_start` duplicado de `libs/rt`); aislar `.AppsData` por app exige permisos en el kernel (oculto no es protegido). La configuración del sistema sigue en `/Data/Config`.
Disco de datos en QEMU: `~/maxos-data.img` en `ide.2` (ver Dec. 224).

```sh
cargo xtask x86 --release --userland --gui --ps2 --cpu host --append "smptest" --data /mnt/d/models.img --qemu "-enable-kvm -smp 4 -m 4096 -drive file=/root/maxos-data.img,format=raw,if=none,id=datos -device ide-hd,drive=datos,bus=ide.2" --run
```

### Pendiente antiguo (el plan vigente manda)
1. **Mockup, bloque 3:** «Recientes» con varias conversaciones (ahora solo la actual); revisar el tema claro; barra de título de 40 px con icono (la dibuja el sistema y afecta a todas las ventanas: **preguntado, sin respuesta**).
2. **Etapa 2:** entrada de varias líneas (Enter envía, Mayús+Enter salta; `text_area` tiene `.plain()` pero hoy no tiene envío con Enter); «Copiar respuesta»; progreso mientras procesa el prompt; recordar el último modelo.
3. **Etapa 3:** guardar conversaciones; mensaje de sistema; ajustes de longitud y temperatura.
4. **Limpieza y rendimiento:** quitar trazas `aichat: diag`; medir tokens/s con 4 CPUs y cuánto tarda reprocesar tras un recorte.
5. **UI del sistema:** extender el diseño a otras apps; `libs/ui/src/color_icons.rs` aún usa el turquesa antiguo `#0D9488`.

### Comandos
```sh
cd ~/vibeOS
git pull
cp /mnt/c/Users/*/Downloads/apply-NOMBRE.py .
python3 apply-NOMBRE.py
cargo test -p aichat
cargo test -p maxos-ui
cargo test -p maxos-llm
cargo xtask x86 --release --userland --gui --ps2 --cpu host --append "smptest" --data /mnt/d/models.img --qemu "-enable-kvm -smp 4 -m 4096" --run
git add <archivos cambiados> MaxOS_PROYECTO.md
git commit -m "... (Dec. N)"
git push
```
Modelo dentro de MaxOS: `/Storage/sdb/qwen2.5-coder-3b-instruct-q6_k.gguf`. Sin `smptest` solo arranca un CPU. Nunca escribir en `sda`.

---

## 1. Qué es y objetivo final
**MaxOS** es un sistema operativo personal en **Rust desde cero** (sin crates de terceros, `core` + `alloc`), port a **x86_64** de [vibeOS](https://github.com/DimitriFourny/vibeOS) (MIT; conservar avisos de copyright; fuentes Lato y Source Code Pro bajo SIL OFL 1.1).

- **Objetivo final:** arrancar y funcionar en un **PC x86_64 físico** (USB de arranque, hardware real). QEMU `q35` es el banco de pruebas rápido y VirtualBox (`ICH9`) el paso intermedio.

---

## 2. Reglas de trabajo y entrega
- **Entrega:** el documento de `main` en `1cd56ee` registraba la preferencia de trabajar con cambios directos en Git, sin archivos `.patch` ni `.py` para descargar. La rama y el método de entrega de cada sesión dependen de las instrucciones vigentes del entorno; no asumir que se puede escribir directamente en `main`.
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
- **Portátil / USB (`~/mkvdi.sh`):** genera `/mnt/c/vm/maxos.img` (128 MiB) con `tools/maxlog.py` (`usblog=LBA,2048,ID`). Usar `"debug ps2"` (el splash es por defecto). Para leer `maxos-usb.log` desde Windows (PowerShell Admin), usar `tools/read_usblog.ps1` (lee los sectores de la USB Kingston desde `$lba0 + 1` hasta `MAXOSLOG-v1`).

---


### Recetas y advertencias recuperadas del historial

Estas notas se contrastaron con el código y documentación de `main` en `1cd56ee` cuando se indica; **no se ejecutaron en esta recuperación**. El historial completo conserva las recetas originales y resultados, pero no todas siguen vigentes.

**Seguridad:** usar únicamente imágenes y discos de prueba. Identificar los dispositivos antes de cualquier operación; nunca grabar sobre la Dahua ni sobre un disco con datos importantes. El script `~/mkvdi.sh` pertenece al entorno local del autor y **no está versionado en este repositorio**.

**QEMU y captura de la batería de self-tests (WSL con KVM):**

```sh
cd ~/vibeOS
timeout --foreground -k 5 600 cargo xtask x86 --selftest --append "test" --cpu host --qemu "-enable-kvm -smp 4" --run < /dev/null > /tmp/maxos-selftest.log 2>&1
grep -aE 'PASS|FAIL|panic|irqwatch' /tmp/maxos-selftest.log | tail -60
```

El historial registró intermitencias del watchdog `irqwatch` bajo carga o en anfitriones lentos; un fallo exige revisar el log y, si procede, comparar con la misma prueba en una base conocida, **sin asumir que es solo ruido**. `--data <imagen>` conecta un disco adicional: debe ser exclusivamente una imagen de prueba. La opción sigue existiendo en `xtask/src/x86.rs` de `1cd56ee`.

**Portátil e imagen USB:** si existe el script local del autor, `~/mkvdi.sh "debug ps2"` era la receta para generar `/mnt/c/vm/maxos.img`. Verificar fecha y tamaño antes de usar la imagen:

```sh
ls -l --time-style=full-iso /mnt/c/vm/maxos.img
date
```

Para un diagnóstico de pantalla, el historial usaba `"debug ps2 screenlog screenpause=15"`: esas pausas introducen retrasos deliberados y no deben interpretarse como rendimiento normal. El volcado USB requiere el **LBA e ID de la imagen generada en esa ejecución**, no los ejemplos antiguos; `tools/maxlog.py` permanece en el repositorio, pero las dependencias y el comportamiento concreto de `~/mkvdi.sh` deben revisarse localmente. La receta histórica para leer el log en PowerShell está en la sección A19 del documento archivado; es solo de referencia y requiere identificar de forma inequívoca la USB.

**VirtualBox:** el historial contiene una secuencia `VBoxManage` para apagar la VM, reemplazar `C:\vm\maxos.vdi` y arrancar. **No ejecutarla tal cual:** incluye eliminación y reemplazo de una imagen. Antes de adaptarla, confirmar VM, controlador, puertos, rutas y copias de seguridad; conservar intacto el disco de datos. También documenta `GUI/Scale false` para evitar escalado borroso y un UUID específico de una VM antigua, que no debe reutilizarse sin verificar.

**Pruebas end-to-end:** el 2026-12-13 se documentó que `cargo xtask e2e` apuntaba a aarch64 y no servía para validar x86. La vigencia exacta de esa limitación en `1cd56ee` **no se ha comprobado ejecutando la prueba**; no presentarla como validación del escritorio x86 sin verificar la ruta de ejecución.

**Resultados históricos, no garantías actuales:** el registro conserva baterías 149/149, pruebas de SMP con 2 CPU en el portátil, controles negativos de TLB shootdown y medidas del splash. Los detalles, fechas y condiciones están en el archivo histórico; los resultados no sustituyen una ejecución sobre la revisión actual.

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

- **Batería VirtualBox — lectura ACPI validada ✅ (2026-12-19):** tras implementar la lectura limitada del `IndexField` de 32 bits del DSDT `VBOX` (`0x4040/0x4044`), el autor confirmó que el icono aparece y el porcentaje se actualiza en tiempo real. El log registra `_STA=31`, `ec: battery read through ACPI/AML`, capacidad restante 18000 → 17500 de 50000 (36 % → 35 %, descargando). Windows había detectado la batería del portátil anfitrión. `/Data` persistente montado en `sdb`, 64 MiB, 63 MiB libres. La imagen compiló y arrancó en VirtualBox; el resultado del self-test sintético no fue comunicado. Falta validar en el portátil físico con y sin cargador. Fuentes del diseño: `src/VBox/Devices/PC/vbox.dsl` y `DevACPI.cpp` en `mirror/vbox` de GitHub; no se habilitó escritura AML genérica.

- **Batería ACPI y EC:** se eliminó el bloqueo global que impedía evaluar la batería ACPI cuando el puerto EC devolvía `0xff`; los accesos individuales al EC conservan sus comprobaciones. El log posterior confirmó `0xff`, evaluación AML y lectura exitosa en VirtualBox. Se añadió el self-test sintético `acpi_battery_without_ec`, cuyo resultado aún no fue comunicado; la lectura en hardware físico sigue pendiente de validación.

- **Recuperación documental (2026-12-19):** preservado íntegramente el maestro de `7028165` en `docs/historial/MaxOS_PROYECTO_7028165.md`; recuperadas recetas y advertencias en la sección 3, conservando el estado reciente de `main` en `1cd56ee`. La rama de recuperación integra ese commit de `main`; no se ejecutaron pruebas del sistema.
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

- **Escritorio seguro (Fase 1) — implementado (pendiente de prueba en QEMU/hardware) ✅:**
  - `copy_tree` y `paste_to_desktop` (`user/compositor/src/main.rs`): `copy_tree` propaga `Result` y nunca borra el original en `cut` si la copia no se completó íntegramente.
  - Confirmación modal (`libs/wm/src/desktop.rs`, `input.rs`, `render.rs`): diálogo `DesktopConfirm` con **Cancelar** como opción segura por defecto para `Shift+Delete` y **Vaciar papelera**.
  - Notificaciones de error visibles en todas las operaciones del escritorio (`create_desktop_folder`, `rename_desktop_entry`, `move_desktop_to_folder`, `delete_desktop_entry`, `delete_desktop_permanent`, `paste_to_desktop`, `save_desktop_positions`, `trash::empty`).
  - Rutas con espacios: `quote_arg` + `split_command_args` en `launch()` y en «Enviar al escritorio» (`user/files/src/app.rs`).
  - Portapapeles común `Archivos` ↔ Escritorio para `Cut` (`\x1ecut\n` interpretado en `libs/wm/src/clients.rs` sin ensuciar `GetClipboard`) y `libs/app/src/trash.rs` excluyendo solo `.meta`/`.`/`..` y revirtiendo el movimiento si falla `.meta/{id}.info`.

- **Escritorio cómodo (Fase 2) — implementado (pendiente de prueba en QEMU/hardware) ✅:**
  - `set_items` (`libs/wm/src/desktop.rs`) preserva selección y renombrado inline por `id` durante recargas, y `layout()` limita cualquier desbordamiento dentro del área visible (`work_area`).
  - Selección múltiple (`Ctrl+clic`, `Shift+clic`, `Ctrl+A` y rectángulo de selección `Grab::DesktopMarquee`) con operaciones por lote (`Delete`, `Shift+Delete` con confirmación de cantidad, `Ctrl+C`, `Ctrl+X`).
  - Menú contextual del fondo ampliado con **Ordenar por nombre**, **Ordenar por tipo** y **Alinear a la cuadrícula**, guardando `.positions`.

- **Identidad visual MaxOS (Fase 3) — implementado ✅:**
  - Nuevo fondo propio de MaxOS (`libs/wm/src/look.rs`): base oscura `#0B0F14` enlazada con el splash de arranque + marca geométrica `M` y nodo turquesa `#3CF2D0` con anillo sutil, y paleta clara diurna cuidada (`#ECF4F5` → `#CFE4E2`).
  - Unificados `panel_bg`, `popup_bg`, `title_bg` y bordes turquesa sutiles en temas claro y oscuro, más mejora de contraste en etiquetas seleccionadas en tema claro (`libs/wm/src/desktop.rs`).

- **Iconos a color con volumen (Paso C1) — implementado ✅:**
  - `libs/wm/src/color_icons.rs`: ilustraciones vectoriales cacheadas en `Surface` premultiplicada (con `Sheen` y sombra en el suelo) para `Computer`, `Folder`, `Trash` (vacía y llena con papeles), `File`/`FileText`, `Image`, `Terminal` y `Settings`, con fallback automático a `IconCache`.
  - Integrado en el **Escritorio** (`libs/wm/src/desktop.rs`, 48 px a escala 100 %, más detección de `.png`/`.jpg`/`.jpeg`/`.bmp`/`.webp`/`.gif` → `Icon::Image` en `user/compositor/src/main.rs`) y en el **Lanzador** (`libs/wm/src/shell.rs`, 46 px sin fondo plano cuando hay arte a color).

- **Iconos a color en `maxos_ui`, barra de tareas, `Archivos` y más apps (Paso C2) — implementado ✅:**
  - Movido `color_icons.rs` a `libs/ui/src/color_icons.rs` y exportado `maxos_ui::ColorIcons` / `has_color_icon` (limpiando los warnings de `polygon` y `press`).
  - Añadido arte a color para todas las apps de `apps.conf`: `Calculator`, `Cpu` (Monitor), `Info` (Acerca de), `Star` (Agente), `Edit` (Editor) y `Grid` (Widgets).
  - Integrado en la **barra de tareas** (`libs/wm/src/shell.rs`) y en **`Archivos`** (`Row::color_icon` en `libs/ui/src/widgets/list.rs` + `user/files/src/listing.rs`).

- **Pulido de iconos a color (Paso C3) — implementado ✅:**
  - `libs/ui/src/color_icons.rs`: omitida la sombra de suelo en tamaños pequeños (`< 28 px`, barra de tareas y filas de `Archivos`) para mantener nitidez.
  - `libs/wm/src/desktop.rs`: eliminada la sombra negra detrás de texto oscuro en iconos seleccionados en tema claro y verificado con test (`color_icon_does_not_overlap_label_at_any_scale`) que a 100 / 125 / 150 / 175 / 200 % el icono nunca pisa la etiqueta ni la caja de renombrado.

- **Identidad propia UI general (U1) — implementado ✅:**
  - `libs/ui/src/theme.rs`: nueva paleta **MaxOS Obsidian & Mint** en oscuro (`#0E1317` / `#151C22` / `#32DFC0`) y **Daylight Mist** en claro (`#F2F6F7` / `#0D9488`), con radios suavizados (`8 px` controles, `12 px` tarjetas).

- **Barra, botón Inicio y valores por defecto MaxOS (U2) — implementado ✅:**
  - `libs/wm/src/shell.rs`: botón de Inicio con la **mini marca `M` + nodo turquesa de MaxOS** (`draw_mini_maxos_mark`), borde de acento en la ventana activa de la barra de tareas y campo de búsqueda del Lanzador alineado con `colors.input`.
  - `libs/proto/src/lib.rs`: valores por defecto fijos a **idioma español (`es`)**, **teclado latinoamericano (`latam`)** y **zona horaria La Habana (`-300` / UTC-5)**.

- **Ventanas, barras de título, botones de control y diálogos modales unificados (U3) — implementado ✅:**
  - `libs/wm/src/look.rs`: `RADIUS` unificado a `12 px` (`Theme::radius_large`), `border_focus` (`colors.border_strong`) para ventanas activas y tokens de título/popups derivados directamente de `ui.colors` (`Obsidian & Mint` / `Daylight Mist`).
  - `libs/wm/src/window.rs` y `libs/wm/src/render.rs`: radios de insignia y botones de control alineados a `8 px` (`ui.radius`), `BTN_GAP` a `4 px`, borde diferenciado entre ventana enfocada y en segundo plano, y velo oscuro (`scrim`) en `DesktopConfirm` idéntico al de `maxos_ui::open_modal`.
  - `libs/wm/src/desktop.rs` y `libs/wm/src/wm.rs`: `DesktopConfirm` unificado con `maxos_app::dialogs::MessageBox` (tarjeta `radius_large` 12 px, botones `32 px` con radio `8 px`, colores `control`/`danger`/`on_danger` y anillo de foco `accent` de 2 px con separación de 1 px).

- **Pulido de aplicaciones clave (U4) — implementado ✅:**
  - `user/about/src/main.rs` (`Acerca de MaxOS`) y `user/settings/src/pages.rs` (`Ajustes → Acerca de`): sustituido el icono genérico por el **logo vectorial de MaxOS** (`M` geométrica + nodo turquesa con halo sobre insignia `radius_large`) y filas alineadas verticalmente.
  - `user/settings/src/preview.rs`: miniaturas de Apariencia actualizadas al fondo real **Obsidian & Mint / Daylight Mist** y barras de título diferenciadas (`surface`/`chrome`) con radio `12 px`.
  - `user/files/src/view.rs` y `user/files/src/app.rs` (`Archivos`): centrado vertical (`Align::Center`) en barra de herramientas y barra de estado, línea base óptica (`TextRole::Small::baseline_in`), grosor escalado (`t.line()`) y pastilla de hover en los breadcrumbs.
  - `user/monitor/src/app.rs` (`Monitor`): alineación vertical en cabeceras de tarjeta y estilo destructivo en **Finalizar proceso**.

- **Personalización por usuario (U5 / Fase 4) — implementado ✅:**
  - `libs/abi/src/paths.rs`, `libs/wm/src/prefs.rs`, `user/compositor/src/prefs.rs`: preferencias de personalización por usuario en `/Data/Users/Max/.personalization.conf` (`theme`, `wallpaper`, `accent`, `desktop_icon_size`, `panel_compact`, `reduce_motion`, `clock_24h`, `language`) separadas de los ajustes de máquina en `/Data/Config/desktop.conf`.
  - `libs/proto/src/lib.rs`, `libs/ui/src/theme.rs`, `libs/app/src/run.rs`: 4 nuevos ajustes en protocolo y `Theme::with_accent` con 5 acentos (`Mint`, `Blue`, `Violet`, `Amber`, `Coral`) aplicados en vivo al compositor y todas las apps.
  - `libs/wm/src/look.rs`, `desktop.rs`, `shell.rs`, `engine.rs`: selector de 4 fondos (`MaxOS`, `Waves`, `Aurora`, `Minimal`), 3 tamaños de iconos del escritorio (`Small`, `Medium`, `Large`) y barra de tareas compacta (`40 px` vs `48 px`).
  - `user/settings/src/pages.rs`, `main.rs`, `libs/i18n/src/es.rs`: controles en **Ajustes → Apariencia** y aviso visible si `/Data` no está disponible o es de solo lectura.

- **Visor de imágenes «Prisma» e imágenes de muestra — implementado ✅:**
  - `libs/gfx/src/image.rs`: decodificador propio sin crates externos para **PNG** (DEFLATE/zlib, filtros, Adam7, tRNS), **JPEG baseline** (SOF0, DQT, DHT, DRI, IDCT, 4:4:4/4:2:2/4:2:0/gris), **GIF** (87a/89a, LZW, transparencia, entrelazado), **BMP** (8/24/32 bits), **TGA** (2/3/10/11) y **PPM/PGM** (P3/P5/P6), más rotación `rotate_cw`/`rotate_ccw`.
  - `user/prisma/`: aplicación `/Apps/prisma` registrada en `assets/etc/apps.conf` (`Icon::Image`) con zoom (`+`/`-`/rueda/`Fit`/`1:1`), arrastre, navegación por carpeta (`←`/`→`), rotación 90° (`L`/`R`) y envío a Papelera (`Delete`), integrada como visor predeterminado en **Archivos** y **Escritorio**.
  - `assets/samples/` + `xtask/src/userland.rs` + `user/init/src/main.rs`: 4 imágenes de muestra (`maxos_aurora.png`, `prisma_palette.bmp`, `wave_grid.gif`, `sunset_horizon.jpg`) incluidas en `/MaxOS/Samples/` y copiadas a `/Data/Users/Max/Pictures/` si la carpeta está vacía.

- **Icono de red, tooltip y panel emergente estilo Windows + Ajustes → Red — implementado ✅:**
  - `libs/ui/src/icons.rs`, `libs/wm/src/lib.rs`, `shell.rs`, `engine.rs`, `render.rs`, `input.rs`, `wm.rs`: `Icon::Ethernet`, `NetworkStatus` en `Status`, `PanelHit::Network` en bandeja derecha (3 estados: Wi-Fi, Ethernet con indicador de espera IP, desconectado), `NetworkTooltip` al hacer hover y `NetworkFlyout` (cabecera `Red e Internet`, tarjeta activa con IPv4/Puerta de enlace/DNS, tarjeta Wi-Fi y botón `Configuración de red` → `/Apps/settings --page 2`).
  - `user/compositor/src/main.rs`: muestreo en vivo con `maxos_rt::net::interface()` y `grant()` por binario para conservar `NET_ADMIN` al abrir `/Apps/settings --page 2`.
  - `user/settings/src/network.rs`, `libs/i18n/src/es.rs`: `Icon::Ethernet` (`eth0 · DHCP`/`Manual`), tarjeta de estado Wi-Fi y catálogo ES verificado (`maxos-ui`, `maxos-wm`, `maxos-i18n` en verde).

- **Reloj y calendario estilo Windows + cambio manual de fecha y hora — implementado ✅:**
  - `kernel/src/drivers/rtc.rs`, `kernel/src/syscall/gfx.rs`, `libs/abi/src/lib.rs`, `libs/rt/src/sys.rs`, `time.rs`: syscall `CLOCK_SET_WALL` (`121`) + `set_wall_clock_ns` y `DateTime::to_unix_ns` para ajustar el reloj del sistema en vivo.
  - `libs/wm/src/shell.rs`, `engine.rs`, `render.rs`, `input.rs`, `wm.rs`: `PanelHit::Clock` clickeable con `CalendarFlyout` (reloj en vivo con segundos, fecha completa, cuadrícula mensual `L M X J V S D`, botones `‹` / `›` / `Hoy` y botón `Ajustes de fecha y hora` → `/Apps/settings --page 5`).
  - `user/compositor/src/main.rs`, `user/settings/src/pages.rs`, `main.rs`, `libs/i18n/src/es.rs`: sincronización de reloj cada 1 s con el calendario abierto y tarjeta **Cambiar fecha y hora manualmente** (`AAAA-MM-DD`, `HH:MM:SS`, `Actual`, `Aplicar`) en Ajustes → Fecha y hora.

- **NIC cableada Intel I219-V (`8086:15fc`) — implementado ✅ (`ce3246a`):**
  - `kernel/src/drivers/e1000.rs`: activado `I219_TGL` (`0x15fc`) y registrado como `eth0` en `net::register`.

- **Wi-Fi `iwm` W1–W3 (`8086:095a`/`095b`, Intel 7265D) — implementado ✅ (`99b5528`, `b154d34`):**
  - `libs/iwm-fw` + `kernel/src/drivers/iwm.rs`: firmware TLV `iwlwifi-7265D-29.ucode`, bring-up W2/W3 activo por defecto (desactivable con `noiwm`), calibración `INIT`, carga de firmware `SEC_RT` y escaneo Wi-Fi.

- **Wi-Fi `iwm` W3b (estado persistente + `WIFI_INFO` + integración UI) — implementado ✅:**
  - `libs/abi/src/lib.rs`, `kernel/src/drivers/iwm.rs`, `kernel/src/syscall/net.rs`, `libs/rt/src/sys.rs`, `net.rs`: syscall **`WIFI_INFO` (`155`)** con `WifiInfo`/`WifiAp` (`FLAG_PRESENT`, `FLAG_RF_KILL`, `FLAG_CONNECTED`, MAC y hasta 16 APs escaneados por `iwm`).
  - `user/compositor/src/main.rs`, `user/settings/src/network.rs`: `sample_network()` y la tarjeta Wi-Fi de Ajustes leen `maxos_rt::net::wifi_info()` en vivo (listando MAC, estado RF-kill y SSIDs en hardware real con Intel 7265, y «Sin adaptador Wi-Fi» en QEMU).

- **Wi-Fi `iwm` W4 (asociación abierta + `NetDevice` TX/RX + `WIFI_CONNECT`) — implementado ✅:**
  - `kernel/src/drivers/iwm.rs`, `kernel/src/proc/usercopy.rs`, `kernel/src/syscall/net.rs`, `libs/abi/src/lib.rs`, `libs/rt/src/`: `IWM_DEV` persistente con cola de datos `DATA_QID = 0` (`AC_BE`), secuencia `PHY_CONTEXT_CMD` / `MAC_CONTEXT_CMD` / `BINDING_CONTEXT_CMD` / `ADD_STA` / `TIME_EVENT_CMD` + Auth/Assoc 802.11 abierta, traducción RFC 1042 LLC/SNAP (`IwmNet: NetDevice`) y syscall `WIFI_CONNECT` (`156`).

- **Wi-Fi UI interactiva (`Ajustes → Red` + `NetworkFlyout`) y W5 (WPA2-PSK en `iwm` + `libs/crypto`) — implementado ✅:**
  - `user/settings/src/network.rs`: lista interactiva de APs reales de `wifi_info()` con señal (`%`), candado (`Icon::Lock`), etiqueta de seguridad (`Open`/`WPA2`/`WEP/WPA`), botón **Conectar**, botón **Refresh** y campo de contraseña WPA2 (8–63 caracteres) conectado a `net::wifi_connect_psk()`.
  - `libs/wm/src/lib.rs`, `shell.rs`, `input.rs` + `user/compositor/src/main.rs`: `WifiScanAp` en `NetworkStatus`, lista de APs escaneados en `NetworkFlyout` (pestaña Wi-Fi) con acción `HostAction::WifiConnect` para redes abiertas y redirección a `/Apps/settings --page 2` para redes protegidas.
  - `libs/crypto/src/`: `hash/sha1.rs` (`Sha1` + `HmacSha1`), `kdf/pbkdf2.rs` (`pbkdf2_hmac_sha1`, `wpa2_pmk`, `wpa2_prf512`) y `aead/aes_ccm.rs` (`Aes128Ccm` 13B nonce / 8B MIC).
  - `kernel/src/drivers/iwm.rs`, `kernel/src/syscall/net.rs`, `libs/rt/src/`: `WIFI_CONNECT` ampliado con `(pass_ptr, pass_len)` opcional en `a[2..4]`, RSN IE en *Association Request*, **4-way handshake EAPOL-Key** (M1→M2→M3→M4 con MIC HMAC-SHA1) y cifrado/descifrado **CCMP (AES-128-CCM)** por software en `IwmNet` con control de replay (`tx_pn`/`rx_pn`).

- **Wi-Fi `iwm` W5b (GTK + AES Key Wrap RFC 3394), separación `DATA_QID=1` y rediseño interactivo de Fecha y hora — implementado ✅:**
  - `libs/crypto/src/cipher/aes_kw.rs`: `aes_key_unwrap_128` (RFC 3394 con verificación en tiempo constante del IV `0xa6..a6`).
  - `kernel/src/drivers/iwm.rs`: `DATA_QID = 1` separado de `CMD_QID = 0` (corrigiendo el timeout en W2/W3), extracción de la **GTK** desde el *Key Data* cifrado de EAPOL M3 (`extract_gtk_kde`) y descifrado CCMP multicast/broadcast en `IwmNet::receive` con `gtk_rx_pn` independiente.
  - `user/settings/src/datepick.rs`, `clock.rs`, `pages.rs`, `main.rs`: tarjeta **Cambiar fecha y hora manualmente** rediseñada con reloj analógico interactivo (manecillas arrastrables, pastilla `AM/PM` clickeable en modo 12 h y segundero vivo), calendario mensual clickeable (`Hoy`, `‹`, `›`, días), steppers verticales `+`/`−` para hora/minuto/segundo, switch 12/24 h integrado, vista previa en vivo, botón **Actual** / **Aplicar** y `.min_size(720, 500)` para evitar desbordes.

- **CMOS RTC persistente + tooltips completos en bandeja derecha y ajuste de batería — implementado ✅:**
  - `kernel/src/drivers/rtc.rs`: `set_wall_ns()` persiste fecha/hora manual en los puertos CMOS `0x70/0x71` (`write_cmos`) respetando BCD/binario y formato 12/24 h.
  - `libs/wm/src/shell.rs`, `engine.rs`, `render.rs`: `battery_rect()` ampliado a `78 px` para que `100%` quepa completo; hover tooltips añadidos para **Batería**, **CPU/RAM** (en una sola línea), **Teclado**, **Reloj**, **Notificaciones** y **Energía**, con catálogo ES actualizado en `libs/i18n/src/es.rs`.

---

- **Sistema de usuarios y seguridad por capacidades (Hitos 1–5) — implementado ✅:**
  - **Hito 1:** `pbkdf2_hmac_sha256` en `libs/crypto/src/kdf/pbkdf2.rs` (vectores RFC 7914 en verde), crate `libs/users` (`Role::Admin | Standard`, sin Invitado, usuario por defecto `admin` en `/Data/Users/admin`, verificación en tiempo constante con `ct::eq_bytes`, 5/5 tests) y persistencia atómica `/Data/Config/users.conf` en `libs/app/src/users.rs`.
  - **Hito 2:** `user_id`, `username` y `caps: u64` (`maxos_abi::caps`) en `kernel/src/proc/mod.rs` con reducción estricta en `spawn` (`SPAWN_WITH_IDENTITY`, syscall `PROCESS_IDENTITY = 18`), aislamiento O(1) en `kernel/src/fs/mod.rs` + `ops.rs` (`users.conf` solo `USER_ADMIN`, `/Data/Users/<otro>` aislado, `/Data/Config/*` protegido) y comprobación de `TIME_SET` / `DISK_FORMAT` en syscalls.
  - **Hito 3:** `HOME`/`USER` dinámicos en `libs/rt/src/env.rs`, `trash.rs`, `dialogs.rs`, `files`, `prisma`, `sh`, `init` y `compositor`, más aislamiento por app (`app_caps & allowed_caps` en `launch` y `grant`).
  - **Hito 4:** `SessionState` (`Login`/`Active`/`Locked`), `LockScreen` (**Propuesta A · «Obsidian Aurora»** con reloj/fecha, marca de agua `M` + nodo turquesa, tarjeta translúcida 12 px, avatar con iniciales, badge `Admin`/`Estándar`, campo de contraseña con mostrar/ocultar, selector horizontal de usuarios y barra inferior `LATAM`/`EN` + capacidades + Reiniciar/Apagar) y `ElevationModal` (**Propuesta D**) en `libs/wm/src/lock.rs`, pie del menú Inicio con usuario activo + Bloquear/Cerrar sesión (`libs/wm/src/shell.rs`), atajo `Win+L` e intercepción total del input (`libs/wm/src/input.rs`), y flujo completo en `user/compositor` (`LoginAttempt`, `Logout`, `ElevationResponse`, `switch_active_user` con recarga de `.personalization.conf`/`Desktop/`).
  - **Hito 5:** `user/settings/src/accounts.rs` (página **Ajustes → Cuentas**: solo visible para `Admin`; crear/eliminar usuarios y cambiar roles con las reglas de `maxos-users`), app independiente **`/Apps/profile`** (`user/profile`, `a3f14e6`) y catálogo ES/EN completo en `libs/i18n/src/es.rs`.
  - **Perfil Estándar, aislamiento de ajustes y tooltips (`b5d6a7c`, `0e02df5`):**
    - `libs/proto`, `libs/wm`, `libs/app`, `user/compositor`, `user/profile`: peticiones seguras `GetProfile` / `SetOwnDisplayName` / `ChangeOwnPassword` vía compositor (verificando contraseña actual si existe; `/Apps/profile` solo recibe `FS_HOME`, sin `USER_ADMIN` ni acceso a `users.conf`).
    - `libs/wm/src/prefs.rs`, `user/compositor/src/prefs.rs`, `user/settings/src/main.rs`: `Layout` (teclado) y `Scale` (escala) movidos a `<HOME>/.personalization.conf`; `/Data/Config/desktop.conf` aplica únicamente `timezone` y `resolution` (`apply_machine_file`) y bloquea escritura de Estándar; `Logout` ejecuta `flush_now()`.
    - `libs/wm/src/engine.rs`, `libs/i18n/src/es.rs`: tooltips añadidos para el botón **Inicio** (`Launcher`) y botones de **ventanas abiertas** (`Task(id)`) con traducciones ES/EN (`maxos-i18n`, `maxos-proto`, `maxos-users`, `maxos-wm` en verde).

---

## 6. Siguiente paso (activo)
0. **Navegador Web Nativo (`/Apps/browser`):**
   - Limpiado todo el código de **Vela** (`user/browser`, `libs/browser-*`, entrada en `apps.conf`, `Icon::Globe` y traducciones asociadas) para comenzar un nuevo navegador desde base 0.
   - Base técnica reutilizable en MaxOS: `libs/http`, `maxos_rt::tls`, `maxos_flate`, `user/web`, `libs/html`, `libs/gfx/src/image.rs`, `libs/ui`, `libs/app`.

1. **Sistema de usuarios y login — validación final en QEMU con `--data`:**
   - Probar `/Apps/profile` como **Estándar** (cambio de contraseña pidiendo la actual) y como **Admin**, `Ajustes → Cuentas` (solo Admin), aislamiento de `<HOME>/.personalization.conf` vs `/Data/Config/desktop.conf`, `Win+L`, elevación Admin y tooltips en barra de tareas.
2. **Validación en hardware real (portátil Intel i3-1115G4 + USB):**
   - **Red física (LAN + Wi-Fi):** probar `e1000` (`8086:15fc` I219-V como `eth0`) con cable Ethernet y **Wi-Fi `iwm` (`8086:095a` Intel 7265D)** con W3–W5b (escaneo, conexión abierta, WPA2-PSK/CCMP + GTK), junto con `NetworkFlyout` y `Ajustes → Red`.
   - **Batería ACPI/EC:** en VirtualBox ya está confirmada en tiempo real; falta probar en el portátil físico (con y sin cargador, comparando con Windows) la corrección del parser AML en `kernel/src/drivers/acpi_bat.rs` (`PkgLength`, `Name` locales, `_BIX`, fallback EC). Si falla, extraer `maxos-usb.log` con `tools/read_usblog.ps1` y revisar `acpi:` / `ec:`. Confirmar también `test=acpi_` en QEMU/KVM.
   - **Fecha/Hora, CMOS RTC y escritorio:** comprobar persistencia manual en CMOS RTC (`0x70/0x71`), steppers/reloj analógico en Ajustes, tooltips de bandeja, personalización U1–U5 (`/Data/Users/Max/.personalization.conf`), Escritorio seguro/cómodo (Fases 1–2) e integración `Archivos` ↔ Escritorio en QEMU (`--data`) y en el portátil.

3. **Motor de IA Local Nativo (`libs/llm`) + App Nativa de Chat (Camino 2 — 100% offline en MaxOS):**
   - **Objetivo:** ejecutar modelos LLM cuantizados (`.gguf`, ej. 0.5B–3B/7B en `Q4_0`/`Q4_K_M`/`Q8_0`) directamente dentro de MaxOS sin depender de red, servidor externo ni `BerriAI/litellm` (inviable en `no_std` por Python/Tokio/crates pesados), con una **app gráfica nativa** (`libs/ui` + `libs/wm`) en lugar de navegador web.
   - **Hardware objetivo:** portátil **Intel Core i3-1115G4** (11.ª gen), **8 GB RAM** (~7.5 GB libres en MaxOS), **SSD 1 TB SATA** (ya soportado por `kernel/src/drivers/ahci.rs`).
   - **Notas técnicas clave del estado actual:**
     - `kernel/src/arch/x86_64/fpu.rs` usa `fxsave64` (512 B): soporta **SSE/SSE2** inmediato en userland; activar **AVX2 + FMA** requerirá migrar a `XSAVE`/`XRSTOR` en kernel (Etapa 4).
     - **Política de crates:** mantener **cero crates de terceros** (`core` + `alloc` + `core::arch::x86_64` + funciones matemáticas propias `expf`/`sqrtf`/`sinf`/`cosf` en `no_std`); solo flexibilizar con un crate mínimo (ej. `libm`) si es estrictamente indispensable.
     - **Gestión de memoria (RAM + SSD):** modelos de 0.5B–7B Q4 caben íntegros en los 8 GB de RAM (máxima velocidad); lectura directa/por bloques desde SSD SATA para evitar duplicar buffers al cargar y dejar base para streaming por capas en modelos > RAM.
   - **Plan de etapas (marcar `[x]` y registrar en la bitácora al completar cada paso):**
     - **Etapa 0 — Investigación y diseño base:** `[x]` Evaluado `BerriAI/litellm` vs `MaxOS` (`no_std`), verificado `ahci.rs` (SATA) y `fxsave64` (SSE2), documentado plan en `MaxOS_PROYECTO.md`.
     - **Etapa 1 — Motor `libs/llm` (`no_std` + tests en host):** `[x]`
       - `[x]` Crear crate `libs/llm` (`no_std` + `alloc`, cero crates externos) en el workspace.
       - `[x]` Parser binario `GGUF` v2/v3 (cabecera, metadatos KV, tabla de tensores).
       - `[x]` Descuantización y dot-product fusionado `Q8_0`, `Q4_0`, `Q4_K` (`Q4_K_M`) y `Q6_K` (+ `F16`/`F32`), más RoPE split-half para `qwen2`.
       - `[x]` Kernels matemáticos `no_std` (`expf`, `lnf`, `powf`, `sqrtf`, `sinf`, `cosf`, `RMSNorm`, `RoPE`, `SwiGLU`, `matmul` con SSE2).
       - `[x]` Forward pass arquitectura **Llama / Qwen2 / Mistral** con `KV-Cache`, GQA y muestreo (`greedy`, `temperature`, `top-k`, `top-p`).
       - `[x]` Tokenizador **BPE** desde los metadatos del `.gguf` (SentencePiece + GPT-2/Qwen2).
       - `[x]` Suite `cargo test -p maxos-llm` en host (4/4 tests en verde).
     - **Etapa 2 — Integración en `libs/agent` y CLI (`/bin/agent`):** `[x]` *(código y tests en verde; falta prueba en QEMU con `.gguf` real)*
       - `[x]` Nuevo módulo `libs/agent/src/local.rs` (`LocalEngine`) conectado a `maxos-llm` (`libs/agent/tests/local.rs` en verde).
       - `[x]` Modo `--gguf <FILE.gguf>` en `user/agent` (`/bin/agent -p "..."` e interactivo con `/reset`, `/mem`, `/exit`).
       - `[ ]` Carga de `.gguf` real desde `/Storage` / `/Data` en QEMU/hardware real y medición de RAM + tokens/s.
     - **Etapa 3 — App Gráfica Nativa (`user/aichat`):** `[x]` *(código y tests en verde; falta compilar/probar ventana en QEMU)*
       - `[x]` Ventana nativa en `user/aichat` (`libs/ui` + `libs/app` + `ChatState` en `no_std`): selector `.gguf` (`FileDialog`), historial scrollable, botón limpiar, entrada con Enter, indicador de RAM y `tok/s`.
       - `[x]` Alta en `assets/etc/apps.conf` (`AI Chat, star, /Apps/aichat`).
     - **Etapa 4 — Aceleración en hardware real (i3-1115G4):** `[x]` *(XSAVE + AVX2/FMA implementados; falta probar en QEMU/portátil y paralelizar SMP)*
       - `[x]` Soporte `XSAVE`/`XRSTOR` (832 B, `XCR0 = 0b111`) en `kernel/src/arch/x86_64/fpu.rs` + `cpu.rs` (`CR4_OSXSAVE`) con fallback automático a `FXSAVE64`.
       - `[x]` Ruta rápida **AVX2 + FMA** con detección en tiempo real por `CPUID`/`XGETBV` en `libs/llm/src/math.rs` (`has_avx2_fma`, `dot_f32_avx2_fma`).
       - `[ ]` Paralelismo multi-hilo (SMP) en `matmul` y validación de rendimiento en QEMU + portátil físico.
   - **Bitácora de ejecución (`libs/llm`):**
     - *(2026-12-25)* Plan maestro registrado en `MaxOS_PROYECTO.md` (`e09967c`). Decidido Camino 2 (inferencia nativa offline) + app gráfica nativa; confirmado SSD 1 TB SATA (`ahci.rs`) y política de cero crates salvo necesidad estricta.
     - *(2026-12-25)* **Etapa 1 completada (`6aecb40`):** creado `libs/llm` (`math.rs`, `quant.rs`, `gguf.rs`, `tokenizer.rs`, `model.rs`, `lib.rs`) con cero crates externos (`#![no_std]` + `alloc`). Verificado con `cargo test -p maxos-llm`: 4/4 tests en verde.
     - *(2026-12-25)* **Etapa 2 completada (`73ea3d7`):** añadido `libs/agent/src/local.rs` (`LocalEngine`) y soporte `--gguf <FILE.gguf>` en `user/agent` (32/32 tests en verde).
     - *(2026-12-25)* **Etapa 3 creada (`184483a`):** app gráfica nativa `user/aichat` + entrada en `apps.conf` (33/33 tests en verde).
     - *(2026-12-25)* **Etapa 4 (`XSAVE` + `AVX2/FMA`) + validación QEMU (`62b575b`):** el usuario confirmó compilación completa y apertura de `AI Chat` en QEMU.
     - *(2026-12-25)* **Optimización `libs/fat` + auto-montaje (`d12c9af`) + progreso UI (`9ee04d3`) + icono `Icon::Chat` (`679dbdd`):** `/Storage/sdb` auto-montado en `34 ms` y listado en `Archivos` bajó de `2845 ms → 12 ms`.
     - *(2026-12-25)* **Diagnóstico de bloqueo UI + CPU al 100% en 1 núcleo:**
       1. En MaxOS, los núcleos secundarios quedan apagados salvo que se pase `--append "smptest"` en QEMU (sin `smptest`, `-smp 4` solo usa **CPU 0**).
       2. `aichat` cargaba `token_embd.weight` (~255 MB) en el hilo de la UI mientras `libs/fat` lee sector por sector (512 B/op en `BlockDevice`).
       3. **Solución aplicada en `user/aichat/src/app.rs`:** carga de modelo e inferencia movidas a un hilo en segundo plano (`maxos_rt::thread::spawn`) con polling UI cada `100 ms`, manteniendo la ventana 100% fluida con `%` y streaming en vivo.
     - *(2026-12-25)* **Bloqueo de UI + botón `Cancelar` (`41942b4`) + solución al atasco en `2%` (`libs/fat` + `libs/llm`):**
       - **`user/aichat/src/app.rs`:** mientras se carga el modelo (o se genera una respuesta), se deshabilitan `Abrir .gguf`, `Limpiar`, el campo de texto y `Enviar`; durante la carga aparece el botón `Cancelar`, que aborta la lectura (`AtomicBool` por trabajo en bloques de 64 KiB), libera el `ModelLoader` parcial y limpia la UI.
       - **Causa del atasco en `2% (0/36)`:** `libs/fat::read_file` leía **1 sector (512 B) por comando AHCI** (~1,044,000 comandos para los ~510 MiB de `token_embd.weight` + `output.weight` de Qwen2.5-3B Q6_K), y `ModelLoader::step()` cargaba ambos tensores en un solo paso (`2% -> 8%`).
       - **Solución:** `libs/fat/src/lib.rs` ahora agrupa **clusters contiguos (hasta 64 KiB por llamada `read_block`)** directo al buffer de salida (zero-copy, ~128x menos comandos AHCI), y `ModelLoader::step()` en `libs/llm/src/model.rs` separa `token_embd.weight` (`5%`) de `output_norm` + `output.weight` (`8%`).

---

## 7. Preguntas abiertas
- **Hardware real:** ¿traerán otros PCs `_PRT` con métodos AML (`If`/`LNKx`) o múltiples puentes PCI no cubiertos por el parser actual? ¿Funcionan teclado USB y hub USB físicos en el portátil?
- **VirtualBox / QEMU:** vigilar si vuelve a aparecer el bloqueo puntual del cursor PS/2 en QEMU GTK o `compositor: needs the display and input handles` al final de `maxos.log` en VirtualBox.
- **Self-tests:** `console_output_keeps_interrupt_latency_low` y `net_works_without_large_free_blocks` pueden saltar por timing de `irqwatch` en anfitriones lentos.

## Traspaso 2026-12-26: carga e inferencia GGUF en aichat

**Dec. 207**: punto de partida vigente para la carga e inferencia GGUF.

### Cómo trabajar con Maxwell
- La IA no compila: él compila en su máquina (WSL, ~/vibeOS) y pega la salida.
- El md maestro nunca se entrega entero: parches .py, todo o nada e idempotentes, con «Dec. N».
- Repo MaxxCode93/MaxOS (público). Si no se puede leer, pedir `git archive` (ojo: solo trae HEAD, no los cambios sin commit).

### Comando de prueba
    cargo xtask x86 --userland --gui --ps2 --cpu host --append "smptest" --data /mnt/d/models.img --qemu "-enable-kvm -smp 4 -m 4096" --run
Modelo: /Storage/sdb/qwen2.5-coder-3b-instruct-q6_k.gguf (FAT32). La imagen no cabe copiada dentro de WSL.

### Hecho y VERIFICADO
- Carga: antes no pasaba del 2 % (lectura a <400 KiB/s); ahora termina en ~40-50 s (36/36, 2945 MiB RAM).
- Causa: la caché de posición de libs/fat quedaba un cluster adelantada y cada lectura desalineada recorría la cadena FAT entera (apply-fat-seek-cache.py, apply-fat-test-memdisk.py).
- apply-lectura-rapida.py: mapa de extensiones en maxos-fat, AHCI 256 KiB por orden, aichat pide 1 MiB. `cargo test -p maxos-fat` 4/4.
- apply-aichat-diag-carga.py: trazas `aichat: diag` en user/aichat/src/app.rs (temporales).

### Aplicado, SIN confirmar resultado
- apply-inferencia-paso1.py: no calcula la capa de salida durante el prompt y registra cada token. Tras «hola» se quedaba en «diag generando...».
- apply-userland-hardfloat.py (Maxwell lo está aplicando; NO compilado aún): causa probable de la lentitud, los programas usaban x86_64-unknown-none (soft-float). Crea targets/x86_64-maxos-user.json, xtask usa build-std + -Zjson-target-spec + RUSTC_BOOTSTRAP (requiere `rustup component add rust-src`; Rust 1.100.1), alinea la pila en _start e hilos, y permite la ruta AVX2 en math.rs. El kernel no cambia (ya guarda registros AVX).
  - Deshacer antes de commit: `git checkout -- xtask/src/userland.rs libs/rt libs/llm/src/math.rs && rm -r targets`

### Siguiente (en orden)
1. Compilar; comprobar que Archivos, Monitor, etc. no se cierran; probar «hola» y leer `aichat: diag token`.
2. Rutina AVX2 para Q6_K (libs/llm/src/quant.rs, vec_dot_q6_k_f32); hoy AVX2 solo cubre dot_f32 (F32).
3. Repartir matmul entre los 4 CPUs (forward es de un solo hilo).
4. Plantilla ChatML para Qwen (hoy `User:/Assistant:` en libs/agent/src/local.rs) y revisar el tokenizador (BPE por bytes, tokens especiales).
5. No reprocesar todo el historial en cada turno (generate hace reset_cache).
6. Más velocidad de carga: AHCI espera sondeando (yield) en vez de interrupciones.
7. Quitar las trazas diag y hacer commit (no consta ningún commit de estos parches).

El aviso `ec: no battery found` no tiene relación.

**Dec. 208** (2026-12-26): aichat con Qwen usa ChatML (`<|im_start|>`/`<|im_end|>` como tokens únicos, sin BOS, parada en `<|im_end|>`) y el tokenizador GPT-2 codifica y decodifica por bytes (acentos y ñ). Script: apply-chatml.py. Pendiente de probar en MaxOS. Medido antes: ~3,4 s por token. Siguiente: AVX2 para Q6_K, matmul en 4 CPUs, reutilizar la caché KV.

**Dec. 209** (2026-12-26): ruta AVX2+FMA en `vec_dot_q6_k_f32`. ChatML (Dec. 208) probado en MaxOS: respuesta coherente y con acentos, ~3,4 s por token; la parada en `<|im_end|>` sigue sin confirmar. La prueba se hacía sin `--release` (userland con opt-level 1): medir con `--release`. Script: apply-avx2-q6k.py. Siguiente: matmul en 4 CPUs, reutilizar la caché KV.

**Dec. 210** (2026-12-26): Dec. 209 medida en MaxOS con `--release`: ~0,5 s por token (antes ~3,4) y parada en `<|im_end|>` confirmada. La caché KV se reutiliza entre turnos hasta el primer token distinto. Script: apply-kv-cache.py. Pendiente de medir en el 2.º turno. Siguiente: matmul en 4 CPUs, mensaje de sistema, quitar trazas diag.

**Dec. 211** (2026-12-26): matmul repartido entre los CPUs (libs/llm/src/par.rs, hilos en aichat con futex). Script: apply-matmul-smp.py. Pendiente de medir en MaxOS (referencia: ~0,5 s por token). Dec. 210 probada: 2.º turno con primer token en 6,5 s.

**Dec. 212** (2026-12-26): propuestas de rediseño de aichat, SIN implementar y pendientes de elegir: A conversación centrada, B con historial y panel del modelo, C taller de código. Mejoras propuestas: detener respuesta, estado y tok/s, bloques de código con copiar, ajustes (mensaje de sistema, límite de tokens), medidor de contexto, reabrir el último modelo y guardar conversaciones.

**Dec. 213** (2026-12-26): UI de aichat: elegida la propuesta B (con historial), en version oscura. SIN implementar.
- Ventana 1080x700 (hoy 760x560). Barra lateral de 248 px: logo, nueva conversacion, buscar, historial por fecha y tarjeta del modelo (cuantizacion, RAM, CPUs, contexto usado, cambiar modelo).
- Area principal: titulo, estado y tok/s, ajustes, burbujas, avatar, bloques de codigo con resaltado y copiar, detener respuesta, caja de mensaje redondeada.
- Pantalla de inicio: logo, saludo y cuatro tarjetas de sugerencias.
- Colores: fondo #141829, lateral #0f1220, tarjetas #1b2035, borde #2b3252, texto #e8eaf6, secundario #9aa3c0, violeta #8b7cff, turquesa #3ddcbb.
- Fases: 1) widget propio de conversacion y tema oscuro; 2) detener y estado; 3) bloques de codigo y copiar; 4) historial en disco; 5) ajustes, sugerencias y buscar.
- Por comprobar en libs/ui: burbujas, degradado, esquinas redondeadas, fuente monoespaciada y portapapeles.

**Estado de la sesion 2026-12-26**: probadas en MaxOS Dec. 208 (ChatML y UTF-8), 209 (AVX2 con --release: de ~3,4 a ~0,5 s por token) y 210 (cache KV). Dec. 211 (matmul en varios CPUs) pendiente de probar. Pendiente ademas: mensaje de sistema, limite de 256 tokens, quitar trazas diag.

**Dec. 212** (2026-12-26): `user/aichat` con la interfaz de la propuesta B (barra lateral con marea de contexto, inicio con sugerencias, vista de carga, mensajes separados, bloques de código con «Copiar»). Nuevos `Ui::scroll_to_end` y `Model::cached_tokens`; `aichat::segments` separa los bloques de código. Sin «Detener respuesta»: `generate` no se puede cancelar aún. Script: apply-aichat-b.py. SIN compilar ni probar. Siguiente: compilar y probar, cancelar generación, matmul en 4 CPUs, mensaje de sistema, quitar trazas diag.

**Dec. 214** (2026-12-26): paleta «Obsidiana y aurora» en `libs/ui/src/theme.rs` (en el commit 345ee4c se anunció como Dec. 211, número que ya usa matmul, y `theme.rs` no llegó a cambiar). Mockups: https://claude.ai/artifact/VW9PxAb3BptjBjLH7oFGnE. Script: apply-dec214.py. Pendiente de ver en MaxOS.

**Dec. 215** (2026-12-26): plan de mejora de AI Chat, PROPUESTO. (1) No fallar ni bloquear: recortar historial al llenar el contexto (4096), «Detener», avisar al cortar en 256 tokens, autoscroll solo si se está al final, cancelar carga sin borrar el chat. (2) Comodidad: entrada de varias líneas, «Copiar respuesta», progreso del prompt, recordar el modelo. (3) Producto: guardar conversaciones, mensaje de sistema, ajustes, color de sintaxis.

**Dec. 216** (2026-12-26): etapa 1 de AI Chat (Dec. 215): botón «Detener» (`Model::set_stop`), historial recortado al llenar el contexto (`LocalEngine::history_start`, baja a la mitad), «Continuar respuesta» al cortar en 256 tokens, autoscroll solo si se está al final (`Ui::scrolled_to_end`) y cancelar carga sin borrar el chat. Dec. 212/214: compilan, pasan 2 tests de aichat y la ventana abre. Script: apply-etapa1.py. SIN compilar ni probar. Pendiente medir matmul (Dec. 211).

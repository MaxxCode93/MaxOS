# MaxOS — Documento maestro

> **IA que retome esto:** lee este archivo al inicio de cada sesión. Resume el estado, respeta las reglas de trabajo y actualiza las secciones 5 y 6 cuando haya cambios.
>
> **Alcance de esta recuperación:** el estado reciente de este documento procede de `main` en el commit `1cd56ee` (consultado el 2026-12-19). La rama de recuperación integra ese commit de `main`; para cambios posteriores, comprobar la revisión actual antes de dar por vigente este estado. El documento anterior completo se conserva en [`docs/historial/MaxOS_PROYECTO_7028165.md`](docs/historial/MaxOS_PROYECTO_7028165.md). Es histórico: contiene rutas, instrucciones y estados que pueden haber sido sustituidos; contrastar antes de ejecutar.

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
0. **Navegador Web Nativo (`/Apps/browser` — Planificación por hitos):**
   - **Base técnica reutilizable ya disponible en MaxOS:**
     - Red y protocolo: `libs/http`, `maxos_rt::tls` (HTTPS con trust store del sistema), `maxos_flate` (`gzip`), y `user/web` (fetch acotado, redirecciones, bloqueo SSRF/IPs privadas, cancelación).
     - HTML y codificación: `libs/html` (`maxos_html::tokenizer::Tokenizer`, `entities`, `encoding`, `url::Url` con resolución de enlaces relativos, `Extractor`/`Page` para modo lectura).
     - Imágenes y UI: `libs/gfx/src/image.rs` (PNG/JPEG/GIF/BMP/TGA/PPM) y `libs/ui` + `libs/app`.
   - **Hito W-B1 — Base, icono y shell del navegador «Vela» (`user/browser`) — implementado ✅:**
     - `Icon::Globe` añadido en `libs/ui/src/icons.rs` + icono a color volumétrico (esfera azul oceánico con brillo `Sheen`, meridianos y anillo orbital turquesa `#32DFC0`) en `libs/ui/src/color_icons.rs`.
     - Registrado `Vela, globe, /Apps/browser` en `assets/etc/apps.conf`, `"/Apps/browser" => caps::FS_HOME` en `user/compositor/src/main.rs` y traducciones en `libs/i18n/src/es.rs`.
     - `user/browser`: ventana con pestañas múltiples (`+`/`×`), barra de navegación (`Atrás`, `Adelante`, `Recargar`, `Inicio`, omnibox URL/búsqueda, `Modo lectura`, `Zoom`), barra de estado y página de **Nueva pestaña** (*Obsidian & Mint* / *Daylight Mist*) con accesos rápidos.
   - **Hito W-B2 — Fetch asíncrono en segundo plano y descargas — implementado ✅:**
     - `user/browser/src/net.rs`: hilo de red (`maxos_rt::thread` 128 KiB) con cancelación (`AtomicBool`) y sondeo no bloqueante (`Context::every(50 ms)`).
     - Soporte de `http://`, `https://` (`web::fetch` + `maxos_flate` gzip + redirecciones + protección SSRF), archivos locales (`/MaxOS/...`, `/Data/...`, `file://...`), imágenes directas (`maxos_gfx::image::decode`) y descarga de binarios a `<HOME>/Downloads/`.
   - **Hito W-B3 — Motor DOM + CSS ligero y layout visual (`no_std`) — implementado ✅:**
     - `user/browser/src/html_render.rs`: árbol DOM sobre `maxos_html::tokenizer`, parser CSS (`<style>` + `style=""` para `color`, `background`, `font-size`, `font-weight`, `display`, `margin`, `padding`, `text-align`), layout de cajas/flujo de texto/listas/citas/`<pre>`/enlaces `<a href>` clickeables con scroll (`MouseWheel`, flechas, `PgUp`/`PgDn`) y alternador instantáneo a **Modo lectura** (`maxos_html::Extractor`).
   - **Hito W-B4 — Imágenes (`<img>`) y caché — implementado ✅:**
     - Descarga asíncrona en segundo plano (`start_image_fetch`) de hasta 8 imágenes `<img>` por página, decodificadas con `maxos_gfx::decode_image`, cacheadas en memoria (`Arc<Surface>`, máx. 64) y renderizadas con `blit_scaled` (`Filter::Bilinear`) manteniendo la relación de aspecto.
   - **Hito W-B5 — Marcadores, historial por usuario y validación — implementado ✅ (pendiente de prueba en QEMU/hardware):**
     - `user/browser/src/storage.rs`: persistencia atómica en `<HOME>/.bookmarks.conf` y `<HOME>/.history.conf` (aislados por usuario), botón `★` en la barra y marcadores en la página de **Nueva pestaña**.
     - Validación en QEMU con red (`--userland --gui`) y pruebas en hardware real (Wi-Fi/Ethernet).
   - **Hito W-B6 — Motor web completo `no_std` (HTML5, CSS3, Flexbox/Grid/Tablas, CSS externo y colas completas) — implementado ✅ (pendiente de compilación/prueba en QEMU):**
     - Portado el motor de `lucid-softworks/browser` (MIT) a `#![no_std]` en 5 crates propios: `libs/browser-dom`, `libs/browser-css`, `libs/browser-html`, `libs/browser-style` y `libs/browser-layout` (sin límites de 12k nodos ni 32 KiB/256 reglas CSS; soporte de `@media`, variables CSS, cascada completa, Flexbox, Grid, tablas `<table>`, floats y widgets de formulario).
     - `user/browser/src/net.rs`, `html_render.rs`, `main.rs`: descarga asíncrona de hojas CSS externas (`<link rel="stylesheet">`, hasta 2 en paralelo), cola completa de todas las imágenes (`src`, `data-src`, `srcset`, `data:image/...;base64`, hasta 3 en paralelo y caché de 128), formularios interactivos GET (`<input>`, `<textarea>`, `<button>`, `Caret`), límites ampliados (8 MiB HTML / 2 MiB CSS / 4 MiB imagen), `<noscript>` visible y `GfxMeasurer` + pintado completo sobre `maxos_gfx::Canvas`.
     - Validado en host con `cargo test -p maxos-browser-dom -p maxos-browser-css -p maxos-browser-html -p maxos-browser-layout` (todos en verde) y `cargo check -p browser`.
   - **Hito W-B7 — Motor JavaScript `no_std` + DOM Bridge (`libs/browser-js`) — implementado ✅ (pendiente de prueba en QEMU):**
     - Portado `suhteevah/js-lite` (MIT/Apache-2.0) a `#![no_std]` en `libs/browser-js` (`maxos-browser-js`) con puente DOM vivo (`dom_bridge.rs`) conectado a `maxos-browser-dom` y `maxos-browser-html` (`document.getElementById`, `querySelector`/`All`, `createElement`, `appendChild`, `innerHTML`, `textContent`, `style.*`, `setAttribute`/`getAttribute`, `window`, `DOMContentLoaded`).
     - Integrado en `user/browser/src/html_render.rs` para ejecutar `<script>` inline en orden antes del cascade/layout (`cargo test -p maxos-browser-js`: 30/30 en verde; `cargo check -p browser` limpio).
   - **Hito W-B8 — Navegación real, atajos, enlaces, scrollbar, scripts externos y limpieza — implementado ✅:**
     - `user/browser`: búsquedas URL-encoded (`&`, `#`, `?`, UTF-8), escape HTML en Modo lectura, páginas internas `vela://history` y `vela://bookmarks`, enlaces `#seccion` (`anchors`), `target="_blank"` / clic central / `Ctrl+clic` en nueva pestaña, cursor `CursorShape::Pointer` en `libs/ui`, barra de desplazamiento vertical clickeable, atajos globales (`Ctrl+L/T/W/R`, `F5`, `Alt+←/→`, `Ctrl+Tab`, `Home`/`End`/`Espacio`), restauración de `scroll_y` en historial, descargas sin sobrescribir, `view-source:`, enlaces relativos locales, `<meta refresh>` y descarga de `<script src>` externos.
     - Eliminado archivo basura `user/terminal/src/format!(exited with code {c}),`.
   - **Hito W-B9 — Cookies, formularios POST, parse/JS en hilo de red, controles y `@import` CSS — implementado ✅:**
     - `user/web/src/lib.rs`: soporte opcional de `post_body` (`POST` + redirects) y `cookie_header` + recolección de `Set-Cookie` en `Fetched` (el agente/CLI siguen sin enviar cookies).
     - `user/browser/src/net.rs`: `CookieJar` por dominio en memoria, `parse_html_with_local` + ejecución JS inline movidos al hilo secundario (`256 KiB` stack) para no congelar la UI.
     - `user/browser/src/html_render.rs`, `main.rs`: formularios `POST` y `GET` con `<select>`, toggle interactivo en `checkbox`, `radio` y `<select>`, y resolución/descarga recursiva de CSS `@import`.
   - **Hito W-B10 — Estabilización de carga completa en Vela (timeouts, cancelación, `background-image` y colas) — implementado ✅:**
     - `user/browser/src/net.rs`: timeouts acotados para subrecursos (`connect: 5s`, `total: 12s`; `45s` para HTML principal), `AtomicBool` de cancelación y envío/recolección de `Cookie` en CSS, JS e imágenes, más soporte de `data:image/...;base64` percent-encoded.
     - `user/browser/src/main.rs`: colas de CSS/JS/imágenes asociadas a `tab_id` con cancelación real al navegar o detener, concurrencia ampliada (`3` JS / `3` CSS / `4` img), cachés ampliadas (`128` JS/CSS, `256` img), caché negativa (`failed_urls`) para no reintentar URLs fallidas y contador `[js:X css:Y img:Z]` en barra de estado.
     - `user/browser/src/html_render.rs`: recolección, descarga y pintado de CSS `background-image: url(...)` (`BgSize`, `BgRepeat`, `BgLen`) y ampliación del límite de `<script src>` por página (8 → 32).
   - **Hito W-B11 — Renderizado visual fiel y User-Agent de navegador en Vela — implementado ✅:**
     - `user/web/src/lib.rs`, `user/browser/src/net.rs`: campo opcional `Request::user_agent` (CLI/agente intactos) y cabecera `User-Agent` moderna en Vela para que sitios como Google sirvan su maquetación actual en lugar del fallback legado.
     - `libs/browser-style/src/selector.rs`: reglas UA `center { display: block; text-align: center }` e `input[type=hidden] { display: none }` (elimina los cuadritos vacíos de campos ocultos).
     - `user/browser/src/html_render.rs`: soporte de `border_colors` por lado con canal alfa (top/right/bottom/left) en `paint_box` y placeholders de imagen solo para `>= 16x16` px.
   - **Hito W-B12 (Fase 1) — `libs/browser-paint` (`#![no_std]`) + `box-shadow` / gradientes en Vela — implementado ✅:**
     - Portado `crates/paint` de `lucid-softworks/browser` (MIT, 0 dependencias externas) a `#![no_std]` en `libs/browser-paint` (`Framebuffer`, `canvas` 2D display-list rasterizer, `fmath.rs`, `16/16` tests en verde).
     - Integrado en `user/browser/src/html_render.rs` (`fb_to_surface`, pintado de `box_shadows` y `background_gradient` linear/radial).
   - **Plan Fase 2 (auditado) — Motor JS completo (`lucid-softworks/lumen` + `crates/js`):**
     - **Auditoría real:** `lumen` sin `jit`/`intl`/`temporal` son **351 archivos** (~1,485 refs `std::` incluyendo `mpsc`, `thread`, `fs`, `env`, `Instant`, `thread_local!`, `OnceLock`, `HashMap`) y `crates/js` son **18 archivos / ~750 KB** (~257 refs `std::`, `fontdue`, `getrandom`).
     - **Mitigación inmediata aplicada en Vela (`html_render.rs`, `main.rs`):** re-ejecución de `<script>` inline + `<script src>` en **orden real de documento** sobre un mismo contexto `js-lite` (`raw_html` + `collect_ordered_scripts`).
     - **Etapa 2A (en progreso ✅ bloques 1, 2 y regex):** `libs/browser-lumen` (`#![no_std]`) ya incluye `nostd.rs` (`HashMap` con `entry`/`Extend`/`IntoIterator`, `HashSet`, `Mutex`, `SyncBox`, `OnceLock`, `env`), `fmath64`, `fasthash`, `bigint`, `lstr`, `unicode_props`, `ast/` + `ast.rs`, `token.rs`, `jstr.rs`, `unicode_norm` + `unicode_norm_impl`, `lexer.rs`, `parser.rs` y `regex` + `regex_emoji` + `regex_fold` (`47/47` tests en verde). `value/` + `value.rs` están copiados y pre-adaptados a `core::`/`alloc::` (sin declarar aún en `lib.rs`); pendiente cerrar `value/` (`GC_STATE`/`SHAPES` TLS→`SyncBox`/`Mutex`) junto con `bytecode`/`eval`/`interpreter`/`builtins` sin JIT.
     - **Etapa 2B (pendiente):** portar `crates/js` (`dom_helpers`, `style_query`, `forced_layout`, `session`, `embedding`) sobre `libs/browser-lumen` y `libs/browser-{dom,css,style,layout,paint}`.
     - **Etapa 2C (pendiente):** reemplazar `js-lite` en `libs/browser-js` y evaluar `svg.rs` + WebP en `libs/gfx`.
     - **Handoff para continuar Etapa 2A:** en `libs/browser-lumen/src/lib.rs` hay stubs temporales mínimos para `bytecode`, `eval`, `interpreter` y `value`. Orden pendiente desde `lucid-softworks/lumen` (MIT, sin `jit*`/`cldr*`/`intl*`/`fastalloc*`/`compile_cache`/`snapshot`/`bin`): terminar `value/` + `value.rs` (`GC_STATE`/`SHAPES`/`RECENT`/`KEYS` con `SyncBox`/`Mutex` y retirar `catch_unwind` de tests en `array_builder.rs`) → `bytecode/` + `bytecode.rs` + `eval/` + `eval.rs` → `execution.rs` + `host.rs` + `coroutine*` + `modules.rs` → `interpreter/` + `interpreter.rs` → `builtins/` + `Engine` en `lib.rs` (retirando los stubs temporales). Validar con `cargo test -p maxos-browser-lumen` y `cargo check -p browser`.

1. **Sistema de usuarios y login — validación final en QEMU con `--data`:**
   - Probar `/Apps/profile` como **Estándar** (cambio de contraseña pidiendo la actual) y como **Admin**, `Ajustes → Cuentas` (solo Admin), aislamiento de `<HOME>/.personalization.conf` vs `/Data/Config/desktop.conf`, `Win+L`, elevación Admin y tooltips en barra de tareas.
2. **Validación en hardware real (portátil Intel i3-1115G4 + USB):**
   - **Red física (LAN + Wi-Fi):** probar `e1000` (`8086:15fc` I219-V como `eth0`) con cable Ethernet y **Wi-Fi `iwm` (`8086:095a` Intel 7265D)** con W3–W5b (escaneo, conexión abierta, WPA2-PSK/CCMP + GTK), junto con `NetworkFlyout` y `Ajustes → Red`.
   - **Batería ACPI/EC:** en VirtualBox ya está confirmada en tiempo real; falta probar en el portátil físico (con y sin cargador, comparando con Windows) la corrección del parser AML en `kernel/src/drivers/acpi_bat.rs` (`PkgLength`, `Name` locales, `_BIX`, fallback EC). Si falla, extraer `maxos-usb.log` con `tools/read_usblog.ps1` y revisar `acpi:` / `ec:`. Confirmar también `test=acpi_` en QEMU/KVM.
   - **Fecha/Hora, CMOS RTC y escritorio:** comprobar persistencia manual en CMOS RTC (`0x70/0x71`), steppers/reloj analógico en Ajustes, tooltips de bandeja, personalización U1–U5 (`/Data/Users/Max/.personalization.conf`), Escritorio seguro/cómodo (Fases 1–2) e integración `Archivos` ↔ Escritorio en QEMU (`--data`) y en el portátil.

---

## 7. Preguntas abiertas
- **Hardware real:** ¿traerán otros PCs `_PRT` con métodos AML (`If`/`LNKx`) o múltiples puentes PCI no cubiertos por el parser actual? ¿Funcionan teclado USB y hub USB físicos en el portátil?
- **VirtualBox / QEMU:** vigilar si vuelve a aparecer el bloqueo puntual del cursor PS/2 en QEMU GTK o `compositor: needs the display and input handles` al final de `maxos.log` en VirtualBox.
- **Self-tests:** `console_output_keeps_interrupt_latency_low` y `net_works_without_large_free_blocks` pueden saltar por timing de `irqwatch` en anfitriones lentos.

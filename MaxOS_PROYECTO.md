# MaxOS — Documento maestro (versión compacta)

> **IA que retome esto:** lee este archivo y `CLAUDE.md` del repo. **Regla (del usuario, permanente): en cuanto haya cualquier cambio (parche, prueba, decisión, resultado) la IA entrega este archivo actualizado (sec. 5 y 6) en esa misma respuesta.** Detalle histórico completo: `MaxOS_HISTORIAL.md` (NO lo leas salvo que haga falta; busca con `grep`).
> Última actualización: 2026-12-11 (madrugada). A17 ✅; UI VirtualBox ✅; A18 ✅ escritorio en PC físico; A19 ✅ (USB mass storage, log del kernel en la USB, ratón USB por MSI en el portátil); **A20 en curso: 1 ✅ (QEMU), 2 ✅ (el usuario confirma la prueba en caliente), 3a ✅ QEMU (hub en puerto raíz), 3b ✅ en QEMU (arranque y hot-plug tras el hub) y fix `wait_transfer` aplicado; **3c ✅ en QEMU (aviso por el endpoint de interrupción del hub, sin sondeo).** `maxlog.py` recreado en `tools/` (mkvdi OK). Commits: A20-1..3b + fix `0c1ac2e`; A20-3c `274191a` (pusheado).
> Nota de esta versión: la sección A19 se ha condensado (se conservan hallazgos, recetas y lecciones); los logs detallados de las pruebas 5-18 están en la versión anterior del documento / `MaxOS_HISTORIAL.md`.

## 1. Qué es
MaxOS = port x86_64 **personal, no comercial** de vibeOS (https://github.com/DimitriFourny/vibeOS; SO en Rust, antes solo arm64/QEMU). Licencia MIT (conservar avisos); fuentes Lato/Source Code Pro: SIL OFL 1.1.
**🎯 OBJETIVO FINAL: arrancar y funcionar en un PC x86_64 físico.** QEMU q35 = banco de pruebas; VirtualBox (ICH9) = paso intermedio. Orden: interrupciones PCI sin depender de q35 (MSI-X + `_PRT`) → VirtualBox → PC real (USB de arranque, serie para depurar) → SMP con TLB shootdown. Toda decisión debe valer en hardware real, no solo q35.

## 2. Forma de trabajo
- Sin Claude Code: trabajo por chat. La IA da comandos/parches **pequeños y verificables**; el usuario ejecuta y pega la salida. Parches como `apply-*.py` idempotentes (revertir con `git checkout <fichero>`). Ahorrar tokens: no pegar logs enormes, filtrar con `grep`/`sed`. La IA no ve el repo: pide fragmentos con `sed -n`/`grep -n` antes de parchear.
- Reglas heredadas: cero crates de terceros (`core`+`alloc`), Rust estable (1.100.1, `rust-toolchain.toml`), sin busy-wait (`hlt`), `unsafe` con `// SAFETY:`, listo para SMP, un cambio acaba cuando los tests pasan. Un commit por hito.
- La IA tiene autorización para decidir lo técnico; se registra en sec. 4 (revisable). Repo: el usuario hizo `git push` (2026-12-11) de `main` a su propio repo `github.com:MaxxCode93/MaxOS` (= `origin`); nunca hacia el repo de DimitriFourny. `*:Zone.Identifier` añadido a `.gitignore` (restos de descargas de Windows; pendiente de commit).
- Si la IA tiene sandbox: montar Rust/QEMU y compilar antes de entregar; si no, marcar "sin compilar". No sacar conclusiones de un test sin compararlo con la base (`git stash`).
- La IA da SIEMPRE los comandos completos (receta estándar al final).

## 3. Entorno
Windows + WSL2 Debian como root, `~/vibeOS`. **Rama: `main`** (`origin/main` = 42c1618). `python3` disponible. Paquetes: `qemu-system-x86`, `ovmf`. Compilar solo en WSL (`xtask` usa `std::os::unix`).
- Imagen/QEMU: `cargo xtask x86 [--selftest --append "test"] [--gui --ps2] [--data IMG] [--cpu host --qemu "-enable-kvm"] --run`; `--append "debug res=1280x800 ps2"`; `pci=nomsi` fuerza INTx. `--qemu "..."` añade dispositivos (con `--gui` solo hay UN xHCI, el que se declare con `-device qemu-xhci,id=xhci2`).
- **`cargo xtask test` a secas no vale para x86.** Usar `xtask x86 --selftest --append "test" --run`.
- Laboratorios en `~/maxos-lab/`. **`~/mkvdi.sh "ARGS"`** (un solo argumento = línea de arranque; ya acepta un `--append` inicial y lo ignora) genera `/mnt/c/vm/maxos.img` (128 MiB) para VirtualBox/USB; parcheado por 2c (mete `\maxos\log.txt` y añade `usblog=LBA,2048,ID` al cmdline). **Para el portátil usar siempre `"debug ps2 screenlog screenpause=15"`**; comprobar con `mtype -i /mnt/c/vm/maxos.img@@1M ::/maxos/cmdline.txt` (UNA línea sin `#`).
- Tests del cargador (host): `cargo test -p vibe-efi` (16 tests; no compila `main.rs`, eso lo hace `mkvdi.sh`).
- **VirtualBox:** EFI64, **chipset ICH9 obligatorio**, 1024 MiB, SATA (`maxos.vdi` p0, `data.vdi` p1), `--usbxhci on --mouse usbtablet --keyboard ps2`, COM1 → `maxos.log`. Ventana sin modo escalado (`GUI/Scale false`) y `EfiGraphicsResolution` = `res=`.
- **QEMU fiel al portátil (prueba 16):** `qemu-system-x86_64 -machine q35 -m 1024 -bios /usr/share/ovmf/OVMF.fd -device qemu-xhci,id=xhci2,msix=off,msi=on -drive if=none,id=stick,file=/tmp/stick.img,format=raw -device usb-storage,drive=stick,bus=xhci2.0,bootindex=0 -device usb-tablet,bus=xhci2.0 -serial stdio` (`/tmp/stick.img` = copia de `maxos.img`).
- **UI en QEMU:** OVMF elige 1920x1200; usar `res=1280x800` + `-display gtk,zoom-to-fit=on` (Ctrl+Alt+F pantalla completa, Ctrl+Alt+G suelta el ratón, Ctrl+Alt+2 monitor de QEMU).

## 4. Arquitectura y decisiones esenciales
- **Cargador** `boot/efi` (solo x86_64; `efi.rs`, `lib.rs` puro y probado en `tests.rs`, `main.rs` UEFI): lee ACPI (RSDP→XSDT→MADT, MCFG, FADT→DSDT), construye un **DT sintético** (`x86_tree_pci(madt, ecam, prt)`: `/serial@3f8`, `maxos,apic`, `maxos,ioapic`, `/cpus`, nodo `pci-host-ecam-generic` con `ranges` e `interrupt-map`, memoria/initrd/bootargs/fb). Entrega: modo largo, IRQ off, ExitBootServices hecho; tablas propias (identidad + mapa directo `0xffff_8000_0000_0000` + kernel `0xffff_ffff_8000_0000`); ABI `kmain` SysV `rdi`=dtb `rsi`=kernel_pa `rdx`=TSC. ESP: `\EFI\BOOT\BOOTX64.EFI`, `\maxos\kernel.bin`, `cmdline.txt`, `system.img` opcional.
- **Kernel** (`kernel/`, fachada `arch/x86_64`): GS base → `ArchCpu`; syscalls `rax`=nº, args `rdi rsi rdx r10 r8 r9`, `iretq`; sin SSE; `relocation-model=static`; consola 16550 (E/S 0x3F8, o `screenlog` sin UART); reloj TSC (CPUID/PIT) + LAPIC TSC-deadline; **SMP desactivado** (falta trampolín y TLB shootdown, deuda obligatoria antes de SMP); sin SMAP.
- **Interrupciones:** intid 0-14 IPI (0xF0+n), 16 temporizador (0xE0), 32-207 = GSI IOAPIC (0x30+gsi); MSI/MSI-X por encima (`Apic::msi_intids/msi_dest`, `pci/irq.rs::x86_msi`). Nivel ⇒ activo bajo; flanco ⇒ alto.
- **PCI:** driver `drivers/pci` sobre ECAM del DT. **Dec. 62:** en x86 no se reasignan BARs (`enumerate_trusted`). MSI-X → **MSI simple** (`enable_msi`, cap 0x05) → INTx → sondeo. Los drivers piden `d.intx()` y registran con `irq::register_spec`.
- **INTx:** `intx_gsi(prt, dev, pin)`: tabla `_PRT` leída por el cargador (sin intérprete AML, parser del `Package`, **dec. 61**) o regla q35 de respaldo. Deuda: `_PRT` real son métodos (`If (PICM) ...`), varios puentes, `LNKx`.
- **Pruebas:** self-tests (147) en TCG; los de tiempo son inestables por el anfitrión WSL (dec. 54/56). CMCI solo si `IA32_MCG_CAP` bit 10 (dec. 55). Decisión 60: PS/2 activo aunque haya otros dispositivos de entrada.
- **USB (`drivers/xhci.rs`, ~2400 líneas):** todo por sondeo del event ring en `enumerate`/`control`/`bulk` (`sched::sleep(1 ms)`, solo contexto de hilo); IRQ (`xhci_irq`) y sondeo comparten el event ring ⇒ candado `USB_BUSY` (la IRQ solo reconoce) + `USB_IRQ_GUARD` y drenaje final. Hilos: `xhci-watch` (solo si hay xHCI sin IRQ, `usblog=` o `xhcidiag=1`; despierta cada 5 s y vuelca el log), `usb-hotplug` (A20-2, bloqueado en un `Event`), `usb-hubwatch` (A20-3b/3c, dormido en un `Event`; sondeo de 500 ms solo para hubs sin endpoint de interrupción). Almacenamiento Bulk-Only (CBW/CSW, SCSI) por sondeo; log del kernel en RAM → `log.txt` de la USB (zona verificada por marca+ID, **nunca el sector 0, nunca `sda`**).
- **Reglas de seguridad de escritura:** nunca escribir en `sda` (Dahua 1 TB con datos del usuario) ni en ningún dispositivo sin marca+ID verificados.

## 5. Estado (todo ✅ en QEMU salvo lo indicado)
Cargador+kernel arrancan; virtio (gpu/blk/net/input) por INTx y MSI-X; AHCI; PS/2; e1000; RDRAND; RTC; xHCI + USB tablet/teclado/ratón HID (MSI-X→MSI→INTx→sondeo); `--gui`; userland x86_64; `res=WxH`.
**VirtualBox (ICH9) ✅:** `boot complete` ~390 ms, AHCI, `/data`, 2 HID por xHCI, PS/2, compositor, e1000 por GSI 19 gracias al `_PRT` (A17 pasos 1-4 ✅). UI borrosa en VirtualBox = `GUI/Scale=true`, no el kernel (arreglo: `VBoxManage setextradata MaxOS GUI/Scale false`, borrar `GUI/LastNormalWindowPosition` y `GUI/LastScaleWindowPosition`, `EfiGraphicsResolution`=`1280x800`).
**Tests:** `elf_accepts_valid` arreglado (`NATIVE_EM`/`OTHER_EM`). `console_output_keeps_interrupt_latency_low` falla a veces (anfitrión WSL; sin comparar con la base).
**Portátil físico (Intel i3-1115G4, x2APIC, GOP 1920x1080, sin UART) ✅ (A18/A19):** arranca desde la USB Kingston (`0951:1666`, puerto 13 SuperSpeed ya habilitado: se salta el reset) hasta el escritorio; teclado PS/2 ✅ (touchpad roto, no cuenta); **ratón USB `093a:2510` (xHCI 00:14.0) mueve el cursor** con **MSI simple** (irqs 45→2340, rescued 0); apps abren y cierran; log completo por USB (`C:\vm\maxos-usb.log`). NIC 8086:15fc y Wi-Fi 8086:095a sin driver. SATA interno Dahua = `sda` (intacto).

### A19 ✅ (condensado)
2a: puertos USB3 ya habilitados → sin reset, Enable Slot directo. 2b: Bulk-Only (INQUIRY, READ CAPACITY, READ(10)), probado en QEMU y en el portátil (GUID de disco coincide con la imagen). 2c-A: escritura WRITE(10) validada en el portátil, solo dentro de la zona `log.txt` verificada. 2c-B: captura del log en RAM y volcado por sondeo (`usblog_flush`), también en panic; QEMU y portátil ✅ (pruebas 13-14). 2c-C/3: hilo de vigilancia + volcado periódico. A19-3: MSI simple resolvió las IRQ del xHCI Intel sin `_PRT`; 3b quitó el sondeo diagnóstico (commit `7924d3a`).
**Pruebas 15-18:** msix/msi/intx/poll todos ✅ en QEMU; la receta "arrancar desde la imagen como USB" es el banco más fiel.
**Leer el log desde Windows** (la ESP de la Kingston no recibe letra; `wsl --mount` falla con USB). PowerShell **como administrador** (cambiar `$lba0` por el LBA de la última línea `usblog=` de `mkvdi.sh`; busca la Kingston por nombre, NUNCA la Dahua):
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
  if ($k -ge 2 -and $t.StartsWith('MAXOSLOG-v1')) { break }
  [void]$sb.Append($t)
}
$fs.Close()
$sb.ToString().TrimEnd() | Set-Content C:\vm\maxos-usb.log -Encoding ASCII
"guardado en C:\vm\maxos-usb.log"
```
**Aprendido:** (1) `mkvdi.sh` no acepta los args de VirtualBox para el portátil; (2) el `cmdline.txt` de xtask lleva un comentario `#` en la primera línea: nunca pegar líneas (el cargador ignoraría todo); (3) cada `mkvdi.sh` cambia ID, LBA y GUID; (4) los parches se escriben "sin compilar": si no compila, `mkvdi.sh`/cargo muestra los errores de `rustc` (pegarlos); (5) `mkvdi.sh` depende de `~/maxlog.py` (**copia versionada en `tools/maxlog.py`; si falta: `cp ~/vibeOS/tools/maxlog.py ~/`**; lo creó `apply-a19-paso2c.py`, mete `\maxos\log.txt` de 1 MiB contiguo con marca `MAXOSLOG-v1 id=<ID> s=<n>` por sector y añade `usblog=LBA,2048,ID` al `cmdline.txt`) y de `~/mkvdi.sh.bak` (copia previa); si se borran, el script falla antes de crear la imagen (2026-12-11).

### A20: USB de entrada "para cualquier PC"
Huecos y estado: (1) **ep0 Full Speed** (leer 8 B, Evaluate Context si mps 16/32/64): `apply-a20-1.py` ✅ en QEMU sin regresiones; el caso real (puerto 10 del portátil, babble) sin confirmar. (2) multi-interfaz HID (receptores combo): **aplazado** (sin hardware para probarlo). (3) **hubs**: 3a/3b/3c ✅ en QEMU (un nivel, hubs USB2); anidados y SuperSpeed pendientes; el camino TT (hub HS + LS/FS) sin probar. (4) **conexión en caliente**: `apply-a20-2.py` ✅ (el usuario confirma éxito; evento Port Status Change → hilo `usb-hotplug`, Disable Slot, `inputN` reutilizado). (5) sin xHCI (PCs < 2012, solo EHCI/UHCI/OHCI): no soportado. (6) teclado USB nunca probado en hardware real.
Hardware USB de pruebas real: solo el ratón USB. Commit de A20: **pendiente de hash** (`git add -A && git commit -m "A20: ep0 FS + hot-plug HID USB"`).
**A20-3a ✅ (QEMU, `apply-a20-3a.py`):** `bDeviceClass == 9` en `enumerate` → `hub_probe`: GET_DESCRIPTOR(config) → SET_CONFIGURATION → descriptor de hub (0x29 HS/FS, 0x2A SS) → SET_HUB_DEPTH (SS) → Configure Endpoint con slot context `Hub=1`, nº de puertos y TTT → PORT_POWER en todos los puertos → GET_STATUS (log). Resultado en QEMU (`usb-hub` = Full Speed, 8 puertos, VID:PID `0409:55aa`, en el puerto 5 del xHCI): `hub (USB 2), 8 ports`; el puerto 1 sale `status 0x0101 change 0x0001 (device connected)` (el `usb-kbd`), el resto `0x0100`; el tablet del puerto 6 sigue con MSI-X.
**A20-3b (`apply-a20-3b.py`; compila ✅; QEMU ✅ en el arranque, 2026-12-11):** resultado: `hub slot 1 port 1: device status 0x0103, speed id 1` → `slot 2 port 5 speed 1: usb 2.00 ... id 0627:0001` → HID 3/1/1 → `input0 Keyboard`; el tablet del puerto raíz 6 → `input1`; `MSI-X interrupts enabled, 2 HID device(s) running`. Con un teclado USB presente el PS/2 se omite (`a keyboard is already present`; `ps2` en la línea de arranque lo fuerza, ya se usa en el portátil). **Hot-plug tras el hub ✅ (QEMU, monitor por TCP, 2026-12-11):** `device_add` en el puerto 2 del hub → `hub slot 1 port 2: device status 0x0103` → `slot 4 ...` → `input2 Keyboard` (~0,5 s); `device_del` → `device removed` + `slot 4 removed: input2`; un segundo teclado en el puerto 3 reutiliza el slot 4 y el `input2`; quitar el teclado de arranque (`input0`) y el último también funciona; sin `warn` ni `timed out`. (Pendiente de confirmar a ojo: el cursor siguió moviéndose durante la prueba.) Descripción: `enumerate_at(port, Option<HubVia>)` (route string = puerto del hub, puerto raíz real, TT hub slot/port para LS/FS tras hub HS); `Hub` conservado en `Xhci.hubs`; `hub_scan` (PORT_RESET → C_PORT_RESET → speed del GET_STATUS → `enumerate_at`; desconexión → Disable Slot); hilo `usb-hubwatch` (500 ms, solo si hay hubs); desconexión del hub en el puerto raíz quita hijos y slot; un xHCI con solo un hub ya no se detiene. **Límites:** sin hubs anidados (aviso), sin puertos de hubs SuperSpeed (error "not supported yet"), sin MTT, un almacenamiento tras hub no se libera al desenchufar, un dispositivo que falla al enumerar deja su slot, el camino TT (HS hub + LS/FS) no se prueba en QEMU (su hub es FS).
**Bug encontrado (2026-12-11, leyendo `wait_event`): `control()` aceptaba el primer evento de transferencia de cualquier slot/endpoint** (un informe HID durante un control transfer se tomaba por su finalización y desfasaba el anillo). Existía desde A19; el sondeo de hubs (~16 control transfers/s) lo hace más probable. Arreglo `apply-a20-3b-fix.py` (aplicado, compila; ya no queda ningún `wait_event(EV_TRANSFER)` sin filtrar): `wait_transfer(slot, dci)` en `control()` y `dispatch` ignora eventos de endpoints que no son el de interrupción del HID. `bulk()` ya filtraba.
**Prueba QEMU de 3b (con ratón moviéndose y monitor por TCP; logs con `2>&1 | tee /tmp/q.log`):**
```bash
# Terminal 1
cd ~/vibeOS && cargo xtask x86 --gui --ps2 --append "debug res=1280x800" --qemu "-display gtk,zoom-to-fit=on -monitor tcp:127.0.0.1:5555,server,nowait -device qemu-xhci,id=xhci2 -device usb-hub,bus=xhci2.0,port=1 -device usb-kbd,id=k1,bus=xhci2.0,port=1.1 -device usb-tablet,bus=xhci2.0,port=2" --run 2>&1 | tee /tmp/q.log
# Terminal 2 (tras boot complete; mover el ratón en la ventana): device_add/device_del por el monitor
python3 - <<'EOF'
import socket, time
s = socket.create_connection(("127.0.0.1", 5555)); s.settimeout(1)
def q(cmd, wait=3):
    s.sendall((cmd + "\n").encode()); time.sleep(wait)
    try: s.recv(65536)
    except Exception: pass
    print(">>", cmd)
q("device_add usb-kbd,id=k2,bus=xhci2.0,port=1.2")
q("device_del k2")
q("device_add usb-kbd,id=k3,bus=xhci2.0,port=1.3")
q("device_del k1")
q("device_del k3")
print("hecho")
EOF
# Después: grep -a "hub\|slot\|input\|warn" /tmp/q.log | tail -40
```
**Prueba QEMU de 3b (original):**
```bash
cp /mnt/c/Users/*/Downloads/apply-a20-3b.py ~/
cd ~/vibeOS && python3 ~/apply-a20-3b.py
cargo xtask x86 --gui --ps2 --append "debug" --qemu "-device qemu-xhci,id=xhci2 -device usb-hub,bus=xhci2.0,port=1 -device usb-kbd,bus=xhci2.0,port=1.1 -device usb-tablet,bus=xhci2.0,port=2" --run
```
Esperado: `hub slot 1 port 1: device status ..., speed id 1`, `slot 2 port 5 speed 1: ... class 0x0/...`, `input1 Keyboard`, `2 HID device(s) running`. Hot-plug (monitor Ctrl+Alt+2): `device_add usb-kbd,id=k2,bus=xhci2.0,port=1.2` (tarda ≤0,5 s en verse) y `device_del k2` (debe verse `device removed` y `slot N removed: inputM`). Mover el ratón/teclado en la ventana para confirmar que el HID sigue vivo.
**A20-3c (`apply-a20-3c.py`; compila ✅; QEMU ✅; base: commit `0c1ac2e` = A20-1..3b + fix; commit `274191a`):** `hub_probe` lee la configuración completa y añade al Configure Endpoint el endpoint de interrupción IN del hub; `Hub` gana `dci/mps/armed/mask`; `hub_arm` encola un Normal TRB; `dispatch` copia el mapa de bits a `mask` y despierta `usb-hubwatch` (ahora dormido en un `Event`, 100 ms de agrupación, sin sondeo); solo se miran los puertos del mapa; un hub sin endpoint de interrupción mantiene el sondeo de 500 ms con aviso; `SCAN_SLOT/SCAN_GOT` cubren un evento que llega mientras el hub está fuera de la lista (escaneo). **Resultado QEMU ✅ (2026-12-11):** `hub slot 1: status-change endpoint dci 3 (max packet 2), no polling`; `device_add` en los puertos 2 y 3 del hub y las bajas (incluido el teclado de arranque `input0`) correctos, con reutilización de slot 4 e `input2`; sin `warn` ni `timed out`.
**3c-bis (después):** hubs anidados, hubs SS, MTT; luego prueba en el portátil con un hub real si se consigue. Después de A20: MSI en e1000, `_PRT` por métodos, SMP con TLB shootdown, personalización.
Revertir: `git checkout kernel/src/drivers/xhci.rs kernel/src/drivers/pci/mod.rs` (y reaplicar lo necesario en orden: 2c, 2c-B, 3, 3b-de-A19, A20-1, A20-2, A20-3a, A20-3b).

## 6. Siguiente paso
1. ✅ Commit de A20-1..3b + fix: **`0c1ac2e`**.
2. ✅ Commit de 3c: **`274191a`**.
3. ✅ **Bloqueo de `mkvdi.sh` resuelto (2026-12-11):** `~/maxlog.py` se había perdido (y el parche `apply-a19-paso2c.py` ya no existía). Recreado como **`tools/maxlog.py` en el repo** (copia en `~/maxlog.py`; subcomandos `make ID SECT RUTA` y `locate ID SECT IMG`). `mkvdi.sh` vuelve a generar `/mnt/c/vm/maxos.img` (`usblog=6022,2048,71201482`). **Corrección pendiente de verificar:** el kernel (`xhci.rs:1611`) espera el marcador `MAXOSLOG-v1 id=<ID> s=<n con 6 dígitos>` (`s={:06}`); la primera versión escribía `s=%d`. Arreglo: `%06d` en `hdr()`; comprobar con `xxd` y con `grep -c` que `kernel` y script coinciden antes de la prueba del portátil. Hacer `git add tools/maxlog.py .gitignore` y commit.
4. Prueba en el portátil de todo A20 (hasta ahora solo QEMU): `~/mkvdi.sh "debug ps2 screenlog screenpause=15"`, Rufus DD, arrancar; probar a desenchufar y enchufar el ratón USB (hot-plug real) y mirar si el dispositivo FS del puerto 10 ya se enumera (A20-1); leer el log por USB con el script de PowerShell.
3. Después: MSI en e1000, `_PRT` por métodos, SMP (TLB shootdown), personalización.

### Receta estándar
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
**Portátil:** `~/mkvdi.sh "debug ps2 screenlog screenpause=15"` → Rufus modo DD en la Kingston, Secure Boot OFF → arrancar → script de PowerShell de A19 para leer el log.
QEMU: `cd ~/vibeOS && cargo xtask x86 --gui --ps2 --run`. Tests x86: `cargo xtask x86 --selftest --append "test" --run`. Tests del cargador: `cargo test -p vibe-efi`.

## 7. Preguntas abiertas
- ¿Hardware real traerá `_PRT` por rutas distintas (varios puentes, `If`, `LNKx`)? (no cubierto)
- ¿`console_output_keeps_interrupt_latency_low` falla también en la base (`git stash`) o es el anfitrión WSL?
- ¿El dispositivo FS del puerto 10 del portátil se enumera con A20-1? (sin probar en real)
- `second_woken` intermitente; sin confirmar causa. `utest` pendientes de `system.img`.

## 8. Plantilla para retomar con otra IA
> Port vibeOS a x86_64 (MaxOS, uso personal). Adjunto `MaxOS_PROYECTO.md` y `CLAUDE.md`. WSL2 Debian como root en `~/vibeOS`. Sin agente de código: tú das comandos/parches, yo pego la salida. Lee, di en qué fase estamos y propón el siguiente paso pequeño y verificable. Cada vez que haya un cambio, devuélveme el documento actualizado. Sé eficiente con los tokens.

MaxOS 1.5b - refactor del kernel compartido a la API x86_64.
Aplicar: copiar el contenido de kernel/ sobre tu arbol (sobrescribe).
 - kernel/linker.ld es el nuevo (bloque .ktests incluido); borra kernel/src/linker.ld si lo copiaste en 1.5a.
 - NO incluye bootargs.rs, random.rs, console/pl011.rs ni boot/efi: eso es la fase 1.6.
Aviso: no se pudo compilar el kernel completo (faltan libs/fs, net, crypto, fdt reales);
con stubs solo fallan fs/disk.rs, fs/secrets.rs, net/*, syscall/net.rs, drivers/lfb.rs (por los stubs).

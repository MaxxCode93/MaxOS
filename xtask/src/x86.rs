//! MaxOS x86_64 build and run (phase 1.6b): `cargo xtask x86 [options]`.
//!
//! Builds `maxos-kernel` for `x86_64-unknown-none`, flattens it into `kernel.bin` (header
//! `MAXOSKRN`), builds the UEFI loader (`maxos-efi` for `x86_64-unknown-uefi`) and lays out an
//! ESP directory:
//!
//! ```text
//! target/maxos/<profile>/esp/EFI/BOOT/BOOTX64.EFI
//! target/maxos/<profile>/esp/maxos/kernel.bin
//! target/maxos/<profile>/esp/maxos/cmdline.txt
//! target/maxos/<profile>/esp/maxos/system.img      (only with --system PATH)
//! ```
//!
//! With `--run` it boots that directory in `qemu-system-x86_64` (q35 + OVMF, serial on the
//! terminal), the same way `loader-lab/run.sh` does. The aarch64 commands (`build`, `image`,
//! `run`, `test`) are untouched; they are replaced by x86 versions in later phases.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use crate::{image, root};

const KERNEL_TARGET: &str = "x86_64-unknown-none";
const LOADER_TARGET: &str = "x86_64-unknown-uefi";
const DEFAULT_OVMF: &str = "/usr/share/ovmf/OVMF.fd";

const USAGE: &str = "\
usage: cargo xtask x86 [options]

  --release          optimised kernel (the loader is always release)
  --selftest         build the kernel with the `selftest` feature
  --userland         build the x86_64 userland and install it as maxos/system.img
  --gui              with --run: GTK window + virtio keyboard/mouse (serial stays on the terminal)
  --run              boot the result in qemu-system-x86_64 (q35 + OVMF, serial on the terminal)
  --system PATH      copy PATH to maxos/system.img on the ESP (the initrd)
  --append \"ARGS\"    kernel command line (maxos/cmdline.txt)
  --ovmf PATH        firmware (default $MAXOS_OVMF, else /usr/share/ovmf/OVMF.fd)
  --mem MIB          guest RAM for --run (default 512)
  --cpu MODEL        `-cpu` for --run (default: QEMU's own)
  --smp N            `-smp` for --run (default 1)
  --ps2              with --gui: no virtio keyboard/tablet; the guest uses PS/2 (grab: Ctrl-Alt-G)
  --data IMG         with --run: attach IMG as a second SATA disk (q35 AHCI port ide.1)
  --qemu \"ARGS\"     extra qemu-system-x86_64 arguments for --run, split on whitespace (repeatable)
";

struct Opts {
    release: bool,
    selftest: bool,
    run: bool,
    system: Option<PathBuf>,
    userland: bool,
    gui: bool,
    append: String,
    ovmf: Option<PathBuf>,
    mem: u64,
    cpu: Option<String>,
    smp: u32,
    qemu: Vec<String>,
    data: Option<String>,
    ps2: bool,
}

fn parse(args: &[String]) -> Result<Option<Opts>, String> {
    let mut o = Opts {
        release: false,
        selftest: false,
        run: false,
        system: None,
        userland: false,
        gui: false,
        append: String::new(),
        ovmf: None,
        mem: 512,
        cpu: None,
        smp: 1,
        qemu: Vec::new(),
        data: None,
        ps2: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |what: &str| it.next().cloned().ok_or(format!("{a} needs {what}"));
        match a.as_str() {
            "--release" => o.release = true,
            "--selftest" => o.selftest = true,
            "--run" => o.run = true,
            "--userland" => o.userland = true,
            "--gui" => o.gui = true,
            "--system" => o.system = Some(PathBuf::from(val("a path")?)),
            "--append" => o.append = val("a string")?,
            "--ovmf" => o.ovmf = Some(PathBuf::from(val("a path")?)),
            "--mem" => {
                o.mem = val("a size in MiB")?
                    .parse()
                    .ok()
                    .filter(|&m| m >= 64)
                    .ok_or("--mem needs a size in MiB (>= 64)")?
            }
            "--cpu" => o.cpu = Some(val("a CPU model")?),
            "--smp" => {
                o.smp = val("a count")?
                    .parse()
                    .ok()
                    .filter(|&n| n >= 1)
                    .ok_or("--smp needs a count >= 1")?
            }
            "--ps2" => o.ps2 = true,
            "--data" => o.data = Some(val("an image path")?.to_string()),
            "--qemu" => o.qemu.extend(val("a string")?.split_whitespace().map(String::from)),
            "--help" | "-h" => return Ok(None),
            other => return Err(format!("unknown option '{other}'")),
        }
    }
    Ok(Some(o))
}

fn cargo(root: &Path, args: &[&str], what: &str) -> Result<(), String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let st = Command::new(cargo)
        .current_dir(root)
        .args(args)
        .status()
        .map_err(|e| format!("cargo: {e}"))?;
    if st.success() {
        Ok(())
    } else {
        Err(format!("{what} build failed"))
    }
}

fn write(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    std::fs::write(path, data).map_err(|e| format!("{}: {e}", path.display()))
}

/// Builds everything and returns the ESP directory.
fn build(o: &Opts) -> Result<PathBuf, String> {
    let root = root();
    let profile = if o.release { "release" } else { "debug" };

    // Kernel.
    let mut k = vec!["build", "-p", "maxos-kernel", "--target", KERNEL_TARGET];
    if o.release {
        k.push("--release");
    }
    if o.selftest {
        k.extend(["--features", "selftest"]);
    }
    cargo(&root, &k, "kernel")?;
    let elf_path = root
        .join("target")
        .join(KERNEL_TARGET)
        .join(profile)
        .join("maxos-kernel");
    let elf = std::fs::read(&elf_path).map_err(|e| format!("{}: {e}", elf_path.display()))?;
    let flat = image::elf_to_maxos_flat(&elf)?;

    // Loader.
    cargo(
        &root,
        &[
            "build", "-p", "maxos-efi", "--bin", "maxos-efi", "--target", LOADER_TARGET,
            "--release",
        ],
        "UEFI loader",
    )?;
    let loader_path = root
        .join("target")
        .join(LOADER_TARGET)
        .join("release")
        .join("maxos-efi.efi");
    let loader =
        std::fs::read(&loader_path).map_err(|e| format!("{}: {e}", loader_path.display()))?;

    // ESP directory (recreated, so stale files never boot).
    let esp = root.join("target").join("maxos").join(profile).join("esp");
    let _ = std::fs::remove_dir_all(&esp);
    write(&esp.join("EFI/BOOT/BOOTX64.EFI"), &loader)?;
    write(&esp.join("maxos/kernel.bin"), &flat)?;
    let cmd = format!(
        "# MaxOS kernel command line (read by the UEFI loader; '#' starts a comment)\n{}\n",
        o.append
    );
    write(&esp.join("maxos/cmdline.txt"), cmd.as_bytes())?;
    let built = if o.userland {
        Some(crate::userland::build_for(&root, o.release, "x86_64-unknown-none")?)
    } else {
        None
    };
    if let Some(sys) = built.as_ref().or(o.system.as_ref()) {
        let data = std::fs::read(sys).map_err(|e| format!("{}: {e}", sys.display()))?;
        write(&esp.join("maxos/system.img"), &data)?;
    }
    eprintln!(
        "xtask: kernel.bin {} KiB, loader {} KiB, ESP in {}",
        flat.len().div_ceil(1024),
        loader.len().div_ceil(1024),
        esp.display()
    );
    Ok(esp)
}

fn run(o: &Opts, esp: &Path) -> Result<ExitCode, String> {
    let ovmf = o
        .ovmf
        .clone()
        .or_else(|| std::env::var_os("MAXOS_OVMF").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(DEFAULT_OVMF));
    if !ovmf.exists() {
        return Err(format!(
            "firmware {} not found (apt install ovmf, or --ovmf PATH / MAXOS_OVMF)",
            ovmf.display()
        ));
    }
    let mut cmd = Command::new("qemu-system-x86_64");
    cmd.args(["-machine", "q35", "-no-reboot"]);
    if o.gui {
        cmd.env("GDK_BACKEND", "x11");
        cmd.args(["-display", "gtk,zoom-to-fit=on,grab-on-hover=on,full-screen=on", "-serial", "stdio"]);
        if !o.ps2 {
            cmd.args(["-device", "virtio-keyboard-pci", "-device", "virtio-tablet-pci"]);
        }
    } else {
        cmd.arg("-nographic");
    }
    cmd
        .args(["-m", &o.mem.to_string()])
        .args(["-smp", &o.smp.to_string()])
        .arg("-bios")
        .arg(&ovmf)
        .arg("-drive")
        .arg(format!("format=raw,file=fat:rw:{}", esp.display()));
    if let Some(img) = &o.data {
        cmd.args(["-drive", &format!("if=none,id=data0,format=raw,file={img}")]);
        cmd.args(["-device", "ide-hd,drive=data0,bus=ide.1"]);
    }
    if let Some(cpu) = &o.cpu {
        cmd.args(["-cpu", cpu]);
    }
    cmd.args(&o.qemu);
    eprintln!("xtask: qemu-system-x86_64 (Ctrl-A X quits)");
    let st = cmd
        .status()
        .map_err(|e| format!("qemu-system-x86_64: {e}"))?;
    Ok(if st.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

pub fn main(args: &[String]) -> Result<ExitCode, String> {
    let Some(o) = parse(args)? else {
        print!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    };
    let esp = build(&o)?;
    if o.run {
        run(&o, &esp)
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

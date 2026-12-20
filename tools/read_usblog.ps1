<#
.SYNOPSIS
  Extrae automaticamente el log USB de MaxOS (`MAXOSLOG-v1`) desde la USB Kingston a `C:\vm\maxos-usb.log`.
  Debe ejecutarse en PowerShell como Administrador.
#>
param(
    [long]$Lba0 = -1,
    [string]$DiskPattern = "Kingston*",
    [string]$OutFile = "C:\vm\maxos-usb.log"
)

$d = Get-Disk | Where-Object FriendlyName -like $DiskPattern | Select-Object -First 1
if (-not $d) {
    Write-Error "No encuentro ningun disco que coincida con '$DiskPattern'."
    exit 1
}

$fs = [System.IO.File]::Open("\\.\PHYSICALDRIVE$($d.Number)", 'Open', 'Read', 'ReadWrite')
$buf = New-Object byte[] 512

try {
    if ($Lba0 -lt 0) {
        # Busca automaticamente el sector 0 de la zona MAXOSLOG-v1 (normalmente en los primeros 32768 sectores).
        $found = -1L
        $chunk = New-Object byte[] (512 * 128)
        for ($base = 0L; $base -lt 65536L; $base += 128) {
            $fs.Seek($base * 512L, 'Begin') | Out-Null
            $read = $fs.Read($chunk, 0, $chunk.Length)
            if ($read -lt 512) { break }
            $nSec = [int]($read / 512)
            for ($i = 0; $i -lt $nSec; $i++) {
                $head = [Text.Encoding]::ASCII.GetString($chunk, $i * 512, 12)
                if ($head -eq 'MAXOSLOG-v1 ') {
                    $line = [Text.Encoding]::ASCII.GetString($chunk, $i * 512, 40)
                    if ($line -match 's=000000') {
                        $found = $base + $i
                        break
                    }
                }
            }
            if ($found -ge 0) { break }
        }
        if ($found -lt 0) {
            Write-Error "No encontre la cabecera MAXOSLOG-v1 (s=000000) en $($d.FriendlyName)."
            exit 1
        }
        $Lba0 = $found
        Write-Host "Zona MAXOSLOG-v1 detectada automaticamente en LBA $Lba0 ($($d.FriendlyName))"
    }

    $sb = New-Object System.Text.StringBuilder
    for ($k = 1; $k -lt 2047; $k++) {
        $fs.Seek(($Lba0 + $k) * 512L, 'Begin') | Out-Null
        $n = $fs.Read($buf, 0, 512)
        if ($n -lt 512) { break }
        $t = [Text.Encoding]::ASCII.GetString($buf)
        if ($k -ge 2 -and $t.StartsWith('MAXOSLOG-v1')) { break }
        [void]$sb.Append($t)
    }

    $dir = Split-Path -Parent $OutFile
    if ($dir -and -not (Test-Path $dir)) { New-Item -ItemType Directory -Path $dir | Out-Null }
    $sb.ToString().TrimEnd("`0", "`r", "`n", ' ') | Set-Content $OutFile -Encoding ASCII
    Write-Host "Log guardado en $OutFile"
}
finally {
    $fs.Close()
}

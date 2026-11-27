# Build rilis + installer Zov. Jalankan dari mana saja: pwsh installer\build.ps1
# Hasil: installer\Output\Zov-Setup-<versi>.exe.
#
# Pesan panic membawa path source dari PC yang mem-build, dan path itu ikut terkirim sebagai
# laporan crash. Karena itu folder user dan CARGO_HOME dipetakan ke nama netral lewat
# --remap-path-prefix (dihitung saat jalan, tidak ada path PC tertulis di repo), lalu binary
# dicek: tidak boleh berisi teks "C:\Users\".
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

# Versi dari Cargo.toml (bagian [package], kunci version pertama).
$version = (Select-String -Path 'Cargo.toml' -Pattern '^\s*version\s*=\s*"([^"]+)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value
if (-not $version) { throw 'versi tidak ditemukan di Cargo.toml' }

$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
$flags = @(
    "--remap-path-prefix=$env:USERPROFILE=user",
    "--remap-path-prefix=$cargoHome=cargo",
    "--remap-path-prefix=$rustupHome=rustup"
)
# CARGO_ENCODED_RUSTFLAGS (pemisah 0x1F): path berspasi tetap utuh, beda dengan RUSTFLAGS.
Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]0x1F
# Di PC dengan CARGO_TARGET_DIR global, build Slint gagal: pakai folder target repo.
$env:CARGO_TARGET_DIR = Join-Path $root 'target'

$exe = Join-Path $env:CARGO_TARGET_DIR 'release\zov.exe'
if (Test-Path $exe) {
    try { [IO.File]::Open($exe, 'Open', 'ReadWrite', 'None').Close() }
    catch { throw "zov.exe sedang dipakai (masih jalan?). Tutup dulu: $exe" }
}

cargo build --release
if ($LASTEXITCODE -ne 0) { throw 'cargo build gagal' }

# Cek teks "C:\Users\" (ASCII dan UTF-16) di binary, tanpa beda huruf besar/kecil.
$bytes = [IO.File]::ReadAllBytes($exe)
$text = [Text.Encoding]::GetEncoding(28591).GetString($bytes)
$needles = @(
    [Text.Encoding]::GetEncoding(28591).GetString([Text.Encoding]::ASCII.GetBytes('C:\Users\')),
    [Text.Encoding]::GetEncoding(28591).GetString([Text.Encoding]::Unicode.GetBytes('C:\Users\'))
)
foreach ($n in $needles) {
    if ($text.IndexOf($n, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
        throw 'zov.exe masih berisi teks "C:\Users\": path build bocor, installer dibatalkan'
    }
}
Write-Host 'cek binary: tidak ada "C:\Users\"'

$iscc = @(
    (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
    (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
    (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'ISCC.exe (Inno Setup 6) tidak ditemukan' }

& $iscc "/DMyAppVersion=$version" (Join-Path $root 'installer\zov.iss')
if ($LASTEXITCODE -ne 0) { throw 'ISCC gagal' }
Write-Host "selesai: installer\Output\Zov-Setup-$version.exe"

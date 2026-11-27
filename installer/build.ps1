# Build rilis + installer Zov. Jalankan dari mana saja: pwsh installer\build.ps1
# Hasil: installer\Output\Zov-Setup-<versi>.exe.
#
# Pesan panic dan kode hasil generate (Slint) membawa path dari PC yang mem-build, dan path itu
# ikut terkirim sebagai laporan crash. Karena itu folder repo, folder user, CARGO_HOME, dan
# RUSTUP_HOME dipetakan ke nama netral lewat --remap-path-prefix (dihitung saat jalan, tidak ada
# path PC tertulis di repo), lalu binary dicek: tidak boleh berisi "C:\Users\" atau folder repo.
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
    "--remap-path-prefix=$root=zov",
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

# Cek "C:\Users\" dan folder repo (ASCII dan UTF-16) di binary, tanpa beda huruf besar/kecil.
$bytes = [IO.File]::ReadAllBytes($exe)
$latin = [Text.Encoding]::GetEncoding(28591)
$text = $latin.GetString($bytes)
foreach ($word in @('C:\Users\', $root)) {
    foreach ($enc in @([Text.Encoding]::ASCII, [Text.Encoding]::Unicode)) {
        if ($text.IndexOf($latin.GetString($enc.GetBytes($word)), [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            throw "zov.exe masih berisi teks '$word': path build bocor, installer dibatalkan"
        }
    }
}
Write-Host 'cek binary: tidak ada "C:\Users\" dan folder repo'

$iscc = @(
    (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
    (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
    (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'ISCC.exe (Inno Setup 6) tidak ditemukan' }

& $iscc "/DMyAppVersion=$version" (Join-Path $root 'installer\zov.iss')
if ($LASTEXITCODE -ne 0) { throw 'ISCC gagal' }
$setup = Join-Path $root "installer\Output\Zov-Setup-$version.exe"

# Tanda tangan Ed25519 untuk update otomatis (examples/sign.rs). Kunci rahasia hanya di PC
# penerbit rilis, di luar repo. Tanpa kunci: installer tetap jadi, tapi rilis tanpa .sig tidak
# dipasang otomatis oleh fitur update.
$key = Join-Path $env:USERPROFILE '.zov-signing\release.key'
$sig = "$setup.sig"
Remove-Item $sig -ErrorAction SilentlyContinue
if (Test-Path $key) {
    cargo run --quiet --release --example sign -- sign $key $setup $version
    if ($LASTEXITCODE -ne 0) { throw 'tanda tangan gagal' }
    Write-Host "tanda tangan: installer\Output\Zov-Setup-$version.exe.sig"
} else {
    Write-Warning "kunci tanda tangan tidak ada ($key): installer tidak ditandatangani"
}
Write-Host "selesai: installer\Output\Zov-Setup-$version.exe"

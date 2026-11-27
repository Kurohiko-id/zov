# Membuat assets/zov.ico dan assets/zov-256.png: kotak membulat oranye (#FF5A3C) dengan logo
# Zov putih (Z titik ke titik, geometri sama dengan assets/zov-app.svg). Jalankan sekali,
# hasilnya di-commit:
#   powershell -ExecutionPolicy Bypass -File assets/make-icon.ps1
Add-Type -AssemblyName System.Drawing

$sizes = 16, 24, 32, 48, 256
$pngs = foreach ($s in $sizes) {
    $bmp = New-Object System.Drawing.Bitmap $s, $s
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'

    $r = [Math]::Max(2, [int]($s * 0.22))
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $path.AddArc(0, 0, 2 * $r, 2 * $r, 180, 90)
    $path.AddArc($s - 2 * $r - 1, 0, 2 * $r, 2 * $r, 270, 90)
    $path.AddArc($s - 2 * $r - 1, $s - 2 * $r - 1, 2 * $r, 2 * $r, 0, 90)
    $path.AddArc(0, $s - 2 * $r - 1, 2 * $r, 2 * $r, 90, 90)
    $path.CloseFigure()
    $g.FillPath((New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 0xFF, 0x5A, 0x3C))), $path)

    # Logo: skala 0.6875 di (40,40) pada kanvas 256, seperti zov-app.svg.
    $k = $s / 256.0
    $m = 0.6875 * $k
    function P($x, $y) { New-Object System.Drawing.PointF ((40 + 0.6875 * $x) * $k), ((40 + 0.6875 * $y) * $k) }
    $pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::White), (30 * $m)
    $pen.StartCap = 'Round'; $pen.EndCap = 'Round'; $pen.LineJoin = 'Round'
    $g.DrawLines($pen, [System.Drawing.PointF[]]@((P 60 64), (P 196 64), (P 60 192), (P 196 192)))
    foreach ($c in @(@(60, 64), @(196, 192))) {
        $p = P $c[0] $c[1]; $d = 60 * $m
        $g.FillEllipse([System.Drawing.Brushes]::White, $p.X - $d / 2, $p.Y - $d / 2, $d, $d)
    }
    $g.Dispose()

    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    if ($s -eq 256) { [System.IO.File]::WriteAllBytes((Join-Path $PSScriptRoot 'zov-256.png'), $ms.ToArray()) }
    , $ms.ToArray()
}

# Format ICO: header 6 byte, entri 16 byte per ukuran, lalu data PNG.
$out = New-Object System.IO.MemoryStream
$w = New-Object System.IO.BinaryWriter $out
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $s = $sizes[$i]; $len = $pngs[$i].Length
    $dim = if ($s -ge 256) { 0 } else { $s }
    $w.Write([byte]$dim); $w.Write([byte]$dim); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([uint16]1); $w.Write([uint16]32); $w.Write([uint32]$len); $w.Write([uint32]$offset)
    $offset += $len
}
foreach ($p in $pngs) { $w.Write($p) }
$w.Flush()
[System.IO.File]::WriteAllBytes((Join-Path $PSScriptRoot 'zov.ico'), $out.ToArray())

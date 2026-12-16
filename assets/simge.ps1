# Uygulama simgesini cizer: yan yana iki sayfa, eskide kirmizi, yenide yesil satir.
# Calistirmak icin: powershell -ExecutionPolicy Bypass -File assets\simge.ps1
# Uretilenler: simge.ico (16-256 piksel) ve simge.png (pencere simgesi).
Add-Type -AssemblyName System.Drawing

function New-RoundedPath([single]$x, [single]$y, [single]$w, [single]$h, [single]$r) {
    $path = [Drawing.Drawing2D.GraphicsPath]::new()
    $d = 2 * $r
    $path.AddArc($x, $y, $d, $d, 180, 90)
    $path.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $path.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
    $path.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $path.CloseFigure()
    $path
}

function Add-Shape($g, [string]$color, $x, $y, $w, $h, $r) {
    $brush = [Drawing.SolidBrush]::new([Drawing.ColorTranslator]::FromHtml($color))
    $path = New-RoundedPath $x $y $w $h $r
    $g.FillPath($brush, $path)
    $path.Dispose(); $brush.Dispose()
}

# Cizim 256 birimlik bir kare uzerinde tanimli, istenen boyuta olceklenir.
function New-IconPng([int]$size) {
    $bitmap = [Drawing.Bitmap]::new($size, $size, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [Drawing.Graphics]::FromImage($bitmap)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    $g.ScaleTransform($size / 256, $size / 256)

    Add-Shape $g '#2F4A7A' 4 4 248 248 56
    foreach ($page in @(@{ X = 32; Mark = '#E5484D'; Y = 100 }, @{ X = 136; Mark = '#30A46C'; Y = 140 })) {
        Add-Shape $g '#F4F6FA' $page.X 48 88 160 12
        foreach ($line in 68, 100, 140, 172) {
            if ($line -ne $page.Y) { Add-Shape $g '#A9B4C8' ($page.X + 14) $line 60 14 6 }
        }
        Add-Shape $g $page.Mark ($page.X + 8) ($page.Y - 6) 72 28 8
    }

    $g.Dispose()
    $stream = [IO.MemoryStream]::new()
    $bitmap.Save($stream, [Drawing.Imaging.ImageFormat]::Png)
    $bitmap.Dispose()
    , $stream.ToArray()
}

$sizes = 16, 24, 32, 48, 64, 128, 256
$images = foreach ($s in $sizes) { , (New-IconPng $s) }

# ICO: 6 baytlik baslik, boyut basina 16 baytlik kayit, ardindan PNG verileri.
$out = [IO.MemoryStream]::new()
$w = [IO.BinaryWriter]::new($out)
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $side = [byte]($sizes[$i] % 256)
    $w.Write($side); $w.Write($side); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([uint16]1); $w.Write([uint16]32)
    $w.Write([uint32]$images[$i].Length); $w.Write([uint32]$offset)
    $offset += $images[$i].Length
}
foreach ($image in $images) { $w.Write([byte[]]$image) }
$w.Flush()
[IO.File]::WriteAllBytes((Join-Path $PSScriptRoot 'simge.ico'), $out.ToArray())
[IO.File]::WriteAllBytes((Join-Path $PSScriptRoot 'simge.png'), $images[-1])

param(
    [string]$Source = "$PSScriptRoot\icon_vidplayer.png",
    [int]$RawSize = 256
)

# Gera, a partir de icon_vidplayer.png:
#   icon_vidplayer_256.rgba -> pixels RGBA usados como ícone da janela (embutido no .exe)
#   icon_vidplayer.ico      -> ícone do executável e do atalho
#
# O PNG de origem é quadrado com cantos transparentes; se não for exatamente
# quadrado, é centralizado em uma tela transparente antes da redução.

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class IconRaw {
    public static byte[] ToRgba(IntPtr scan0, int stride, int width, int height) {
        var src = new byte[stride * height];
        Marshal.Copy(scan0, src, 0, src.Length);
        var dst = new byte[width * height * 4];
        for (int y = 0; y < height; y++) {
            for (int x = 0; x < width; x++) {
                int i = y * stride + x * 4;
                int o = (y * width + x) * 4;
                dst[o + 0] = src[i + 2];
                dst[o + 1] = src[i + 1];
                dst[o + 2] = src[i + 0];
                dst[o + 3] = src[i + 3];
            }
        }
        return dst;
    }
}
"@

if (-not (Test-Path $Source)) {
    throw "PNG de origem nao encontrado: $Source"
}

$sourceBmp = [System.Drawing.Bitmap]::FromFile($Source)
$side = [Math]::Max($sourceBmp.Width, $sourceBmp.Height)
$square = New-Object System.Drawing.Bitmap $side, $side, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
$g = [System.Drawing.Graphics]::FromImage($square)
$g.Clear([System.Drawing.Color]::Transparent)
$g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
$g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
$g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
$dx = [int](($side - $sourceBmp.Width) / 2)
$dy = [int](($side - $sourceBmp.Height) / 2)
$g.DrawImage($sourceBmp, $dx, $dy, $sourceBmp.Width, $sourceBmp.Height)
$g.Dispose()
$sourceBmp.Dispose()

function New-IconBitmap([int]$size) {
    $bmp = New-Object System.Drawing.Bitmap $size, $size, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $graphics = [System.Drawing.Graphics]::FromImage($bmp)
    $graphics.Clear([System.Drawing.Color]::Transparent)
    $graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $graphics.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
    $graphics.DrawImage($square, (New-Object System.Drawing.Rectangle 0, 0, $size, $size))
    $graphics.Dispose()
    return $bmp
}

# RGBA puro (linha de cima para baixo) para `egui::IconData`.
$rawBmp = New-IconBitmap $RawSize
$rect = New-Object System.Drawing.Rectangle 0, 0, $RawSize, $RawSize
$locked = $rawBmp.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
$rgba = [IconRaw]::ToRgba($locked.Scan0, $locked.Stride, $RawSize, $RawSize)
$rawBmp.UnlockBits($locked)
$rawBmp.Dispose()
$rawPath = Join-Path $PSScriptRoot "icon_vidplayer_$RawSize.rgba"
[System.IO.File]::WriteAllBytes($rawPath, $rgba)

function Get-DibEntry([System.Drawing.Bitmap]$bmp) {
    $size = $bmp.Width
    $rect = New-Object System.Drawing.Rectangle 0, 0, $size, $size
    $locked = $bmp.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $stride = $locked.Stride
    $pixels = New-Object byte[] ($stride * $size)
    [System.Runtime.InteropServices.Marshal]::Copy($locked.Scan0, $pixels, 0, $pixels.Length)
    $bmp.UnlockBits($locked)

    $maskRow = [int]([Math]::Ceiling($size / 32.0) * 4)
    $maskBytes = $maskRow * $size
    $imageSize = $size * $size * 4 + $maskBytes

    $stream = New-Object System.IO.MemoryStream
    $writer = New-Object System.IO.BinaryWriter $stream
    $writer.Write([uint32]40)
    $writer.Write([int32]$size)
    $writer.Write([int32]($size * 2))
    $writer.Write([uint16]1)
    $writer.Write([uint16]32)
    $writer.Write([uint32]0)
    $writer.Write([uint32]$imageSize)
    $writer.Write([int32]0)
    $writer.Write([int32]0)
    $writer.Write([uint32]0)
    $writer.Write([uint32]0)
    for ($y = $size - 1; $y -ge 0; $y--) {
        $writer.Write($pixels, $y * $stride, $size * 4)
    }
    $writer.Write((New-Object byte[] $maskBytes))
    $writer.Flush()
    $data = $stream.ToArray()
    $writer.Dispose()
    $stream.Dispose()
    return ,$data
}

$sizes = @(16, 24, 32, 48, 64, 128, 256)
$images = New-Object System.Collections.ArrayList
foreach ($size in $sizes) {
    $bmp = New-IconBitmap $size
    [void]$images.Add((Get-DibEntry $bmp))
    $bmp.Dispose()
}

$icoPath = Join-Path $PSScriptRoot "icon_vidplayer.ico"
$file = [System.IO.File]::Create($icoPath)
$writer = New-Object System.IO.BinaryWriter $file
$writer.Write([uint16]0)
$writer.Write([uint16]1)
$writer.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $size = $sizes[$i]
    $data = $images[$i]
    $dim = if ($size -ge 256) { 0 } else { $size }
    $writer.Write([byte]$dim)
    $writer.Write([byte]$dim)
    $writer.Write([byte]0)
    $writer.Write([byte]0)
    $writer.Write([uint16]1)
    $writer.Write([uint16]32)
    $writer.Write([uint32]$data.Length)
    $writer.Write([uint32]$offset)
    $offset += $data.Length
}
foreach ($data in $images) { $writer.Write($data) }
$writer.Flush()
$writer.Dispose()
$file.Dispose()
$square.Dispose()

Write-Output "rgba=$rawPath bytes=$((Get-Item $rawPath).Length)"
Write-Output "ico=$icoPath bytes=$((Get-Item $icoPath).Length)"

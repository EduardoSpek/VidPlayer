param([switch]$NoBuild)

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

if (-not $NoBuild) {
    cargo build --release
}

New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item "target\release\vidplayer.exe" "dist\VidPlayer.exe" -Force
Copy-Item "icon\icon_vidplayer.ico" "dist\VidPlayer.ico" -Force

if (-not (Get-Command ffmpeg -ErrorAction SilentlyContinue)) {
    Write-Warning "ffmpeg não está no PATH. Coloque ffmpeg.exe/ffprobe.exe ao lado do VidPlayer.exe ou instale no PATH."
}

Write-Host "Gerado: $PSScriptRoot\dist\VidPlayer.exe"

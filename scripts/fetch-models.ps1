<#
.SYNOPSIS
Downloads and verifies ONLY the 5 offline TinyASR model files needed by Win-Flow
(English, Hindi, Hinglish + Silero VAD + TinyLID + TinyPar; ~68.5 MiB compressed total).

.PARAMETER OutDir
Target directory for decompressed models. Defaults to %LOCALAPPDATA%\WinFlow\models.

.PARAMETER Local
Store models in ./models inside the repository (gitignored) instead of %LOCALAPPDATA%.

.PARAMETER KeepCompressed
Keep the .gz archives after verification and decompression.
#>
[CmdletBinding()]
param(
    [string]$OutDir = "",
    [switch]$Local,
    [switch]$KeepCompressed
)

$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

if ([string]::IsNullOrWhiteSpace($OutDir)) {
    if ($Local) {
        $repoRoot = Split-Path -Parent $PSScriptRoot
        $OutDir = Join-Path $repoRoot "models"
    } else {
        $OutDir = Join-Path $env:LOCALAPPDATA "WinFlow\models"
    }
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
Write-Host "Win-Flow selective model directory: $OutDir" -ForegroundColor Cyan

$artifacts = @(
    @{
        Name     = "English ASR (en-ru-uk)"
        Gz       = "en-ru-uk.tzf.gz"
        Unpacked = "en-ru-uk.tzf"
        Bytes    = 33400935
        Sha256   = "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53"
        Url      = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/en-ru-uk.tzf.gz"
    },
    @{
        Name     = "Hindi / Hinglish ASR (hi-mr-ur)"
        Gz       = "hi-mr-ur.tzf.gz"
        Unpacked = "hi-mr-ur.tzf"
        Bytes    = 31845582
        Sha256   = "e3e961db0dfb0fc7508b70015280a1e7aae97d5a458840ca08b7d475e59a94ed"
        Url      = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/hi-mr-ur.tzf.gz"
    },
    @{
        Name     = "Silero VAD"
        Gz       = "silero_vad.onnx.gz"
        Unpacked = "silero_vad.onnx"
        Bytes    = 1936861
        Sha256   = "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13"
        Url      = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/silero_vad.onnx.gz"
    },
    @{
        Name     = "TinyLID (spoken language ID)"
        Gz       = "tinylid.bin.gz"
        Unpacked = "tinylid.bin"
        Bytes    = 3877996
        Sha256   = "40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876"
        Url      = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/tinylid.bin.gz"
    },
    @{
        Name     = "TinyPar (paragraph formatter)"
        Gz       = "tinypar.tpar.gz"
        Unpacked = "tinypar.tpar"
        Bytes    = 714826
        Sha256   = "cc84c450dd4e4fd84932e09f1e4154cced22ce2026a2e949d26ceeca072a4d50"
        Url      = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/tinypar.tpar.gz"
    }
)

function Expand-GzipAtomic {
    param(
        [string]$SourceGz,
        [string]$DestinationPath
    )
    [int64]$maxBytes = 128MB
    $tmpOut = "$DestinationPath.$PID.tmp"
    Remove-Item -Force -ErrorAction SilentlyContinue $tmpOut
    $inStream = [System.IO.File]::OpenRead($SourceGz)
    try {
        $gzStream = New-Object System.IO.Compression.GzipStream($inStream, [System.IO.Compression.CompressionMode]::Decompress)
        try {
            $outStream = [System.IO.File]::Open($tmpOut, [System.IO.FileMode]::CreateNew, [System.IO.FileAccess]::Write)
            try {
                $buf = New-Object byte[] 65536
                [int64]$total = 0
                while (($read = $gzStream.Read($buf, 0, $buf.Length)) -gt 0) {
                    $total += $read
                    if ($total -gt $maxBytes) {
                        throw "Gzip bomb safety limit exceeded ($maxBytes B) for $SourceGz"
                    }
                    $outStream.Write($buf, 0, $read)
                }
            } finally {
                $outStream.Dispose()
            }
        } finally {
            $gzStream.Dispose()
        }
    } finally {
        $inStream.Dispose()
    }
    Move-Item -Force $tmpOut $DestinationPath
}

foreach ($item in $artifacts) {
    $unpackedPath = Join-Path $OutDir $item.Unpacked
    $gzPath = Join-Path $OutDir $item.Gz

    if ((Test-Path $unpackedPath) -and ((Get-Item $unpackedPath).Length -gt 0)) {
        $sizeMb = [math]::Round((Get-Item $unpackedPath).Length / 1MB, 2)
        Write-Host "[OK] $($item.Name): $($item.Unpacked) already present ($sizeMb MiB)" -ForegroundColor Green
        continue
    }

    $needsDownload = $true
    if ((Test-Path $gzPath) -and ((Get-Item $gzPath).Length -eq $item.Bytes)) {
        $existingHash = (Get-FileHash -Path $gzPath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($existingHash -eq $item.Sha256) {
            $needsDownload = $false
        }
    }

    if ($needsDownload) {
        $tmpGz = "$gzPath.downloading"
        Remove-Item -Force -ErrorAction SilentlyContinue $tmpGz
        $mb = [math]::Round($item.Bytes / 1MB, 2)
        Write-Host "[DL] $($item.Name) ($mb MiB)..." -ForegroundColor Yellow
        Invoke-WebRequest -Uri $item.Url -OutFile $tmpGz -UseBasicParsing
        $actualBytes = (Get-Item $tmpGz).Length
        if ($actualBytes -ne $item.Bytes) {
            Remove-Item -Force -ErrorAction SilentlyContinue $tmpGz
            throw "Size mismatch for $($item.Gz): expected $($item.Bytes) B, got $actualBytes B"
        }
        $actualHash = (Get-FileHash -Path $tmpGz -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actualHash -ne $item.Sha256) {
            Remove-Item -Force -ErrorAction SilentlyContinue $tmpGz
            throw "SHA-256 mismatch for $($item.Gz): expected $($item.Sha256), got $actualHash"
        }
        Move-Item -Force $tmpGz $gzPath
    }

    Write-Host "[GZ] Unpacking $($item.Gz) -> $($item.Unpacked)..." -ForegroundColor Cyan
    Expand-GzipAtomic -SourceGz $gzPath -DestinationPath $unpackedPath
    if (-not $KeepCompressed) {
        Remove-Item -Force -ErrorAction SilentlyContinue $gzPath
    }
    $finalMb = [math]::Round((Get-Item $unpackedPath).Length / 1MB, 2)
    Write-Host "[OK] $($item.Unpacked) ready ($finalMb MiB)" -ForegroundColor Green
}

Write-Host "`nAll 5 selective offline Win-Flow models are verified and ready." -ForegroundColor Green

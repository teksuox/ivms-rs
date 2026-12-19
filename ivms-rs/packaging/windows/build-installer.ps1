#Requires -Version 5.1
<#
.SYNOPSIS
    Compila ivms-web y genera el instalador de Windows con Inno Setup 6.
.EXAMPLE
    .\build-installer.ps1
    .\build-installer.ps1 -SkipBuild
#>
param([switch]$SkipBuild)

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$repo = (Resolve-Path (Join-Path $here '..\..')).Path
$root = (Resolve-Path (Join-Path $repo '..')).Path
$vision = Join-Path $root 'tools\vision'
$requiredFiles = @(
    (Join-Path $root 'tools\go2rtc\go2rtc_windows_amd64.exe'),
    (Join-Path $root 'tools\go2rtc\LICENSE'),
    (Join-Path $vision 'yolox_nano.onnx'),
    (Join-Path $vision 'onnxruntime.dll'),
    (Join-Path $vision 'LICENSE-YOLOX.txt'),
    (Join-Path $vision 'LICENSE-onnxruntime.txt')
)
foreach ($f in $requiredFiles) {
    if (-not (Test-Path $f)) {
        throw "No encuentro $f (consulta la seccion de requisitos del README)"
    }
}

$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:LOCALAPPDATA\Programs\mingw64\bin;$env:PATH"

if (-not $SkipBuild) {
    Push-Location $repo
    try {
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release falló" }
    } finally {
        Pop-Location
    }
}

$exe = Join-Path $repo 'target\release\ivms-web.exe'
if (-not (Test-Path $exe)) { throw "No encuentro $exe" }

$candidates = @(
    (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
    (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
    (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
)
$iscc = $candidates | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1

if (-not $iscc) {
    throw "Inno Setup 6 no está instalado. Instálalo con: winget install JRSoftware.InnoSetup -e"
}

& $iscc (Join-Path $here 'ivms-web.iss')
if ($LASTEXITCODE -ne 0) { throw "ISCC falló con código $LASTEXITCODE" }

$out = Join-Path $repo 'dist\windows\ivms-web-setup-0.2.1.exe'
if (-not (Test-Path $out)) { throw "ISCC terminó pero no encuentro $out" }

Write-Host ""
Write-Host "Instalador listo: $out"
Write-Host "Tamano: $([math]::Round((Get-Item $out).Length / 1MB, 1)) MB"

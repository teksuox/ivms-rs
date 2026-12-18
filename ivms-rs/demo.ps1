# Demo en vivo de ivms-rs contra el NVR.
#
# La contrasena se toma de la variable de entorno IVMS_PASSWORD;
# NO va escrita aqui a proposito.
#
#   Uso:  .\demo.ps1
#   Puerto por defecto: 80 (el 8000 es el de la SDK y no habla HTTP)

$ErrorActionPreference = 'Continue'

$ivms = Join-Path $PSScriptRoot 'target\release\ivms.exe'
if (-not (Test-Path $ivms)) { $ivms = Join-Path $PSScriptRoot 'target\debug\ivms.exe' }
if (-not (Test-Path $ivms)) {
    Write-Host 'No se encontro ivms.exe. Compila antes:  cargo build --release' -ForegroundColor Red
    exit 1
}

$ip   = if ($env:IVMS_HOST)   { $env:IVMS_HOST }   else { '192.168.1.64' }
$port = if ($env:IVMS_PORT)   { [int]$env:IVMS_PORT } else { 80 }

if (-not $env:IVMS_PASSWORD) {
    $env:IVMS_PASSWORD = Read-Host 'Contrasena del NVR'
}

function Step($t) {
    Write-Host ''
    Write-Host "=== $t ===" -ForegroundColor Cyan
}

Step "1. Identidad del equipo (info)"
& $ivms --host $ip --port $port info

Step "2. Canales analogicos + camaras IP (channels)"
& $ivms --host $ip --port $port channels

Step "3. URLs RTSP"
& $ivms --host $ip --port $port stream-url 1
& $ivms --host $ip --port $port stream-url 9
& $ivms --host $ip --port $port stream-url 10

Step "4. Prueba completa (probe)"
& $ivms --host $ip --port $port probe

Write-Host ''
Write-Host 'Listo. IVMS_PASSWORD sigue cargada en esta sesion, asi que puedes' -ForegroundColor Yellow
Write-Host 'seguir probando sin volver a escribirla. Por ejemplo:' -ForegroundColor Yellow
Write-Host "  & '$ivms' --host $ip --port $port channels" -ForegroundColor DarkGray
Write-Host "  & '$ivms' --host $ip --port $port stream-url 9 --with-credentials" -ForegroundColor DarkGray
Write-Host ''

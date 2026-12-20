<#
.SYNOPSIS
  Compila el instalador propio de Obsidia (ObsidiaInstaller.exe).

.DESCRIPTION
  1. Compila el launcher y su setup NSIS (tauri build con bundle).
  2. Copia el setup a installer/payload/ y lo embebe en el instalador.
  3. Compila el instalador (Tauri + Svelte) y deja ObsidiaInstaller.exe listo.

  Requiere Node y Cargo en PATH. Usa CARGO_TARGET_DIR compartido para
  reutilizar dependencias ya compiladas del launcher.
#>
param(
  [string]$TargetDir = 'D:\obisida-comp',
  [switch]$SkipLauncher
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$appDir = Join-Path $root 'obsidia-app'
$instDir = Join-Path $root 'installer'
$payloadDir = Join-Path $instDir 'payload'
$payload = Join-Path $payloadDir 'Obsidia_setup.exe'

$env:CARGO_HOME = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { 'E:\cargo-home' }
$env:CARGO_TARGET_DIR = $TargetDir

if (-not $SkipLauncher) {
  if (-not $env:TAURI_SIGNING_PRIVATE_KEY) {
    throw 'Falta TAURI_SIGNING_PRIVATE_KEY: el build del launcher firma los artefactos del updater.'
  }
  Write-Host '== 1/3 Compilando Obsidia (bundle NSIS) =='
  Push-Location $appDir
  try { & npm run tauri -- build } finally { Pop-Location }
}

Write-Host '== 2/3 Preparando payload =='
$setup = Get-ChildItem (Join-Path $TargetDir 'release\bundle\nsis') -Filter '*-setup.exe' |
  Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $setup) { throw "No se encontró el setup NSIS en $TargetDir\release\bundle\nsis" }
New-Item -ItemType Directory -Force $payloadDir | Out-Null
Copy-Item $setup.FullName $payload -Force
Write-Host "Payload: $($setup.Name) ($([math]::Round($setup.Length/1MB,2)) MB)"

Write-Host '== 3/3 Compilando instalador =='
$env:OBSIDIA_SETUP_PATH = $payload
Push-Location $instDir
try {
  & npm run build
  & npm run tauri -- build --no-bundle
} finally {
  Pop-Location
}

$out = Join-Path $TargetDir 'release\obsidia-installer.exe'
if (Test-Path $out) {
  Write-Host "Listo: $out"
} else {
  throw "No se generó obsidia-installer.exe en $TargetDir\release"
}

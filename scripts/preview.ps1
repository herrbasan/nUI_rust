# Design review artifacts for nui-shell's setup window.
#
# Everything it produces lands in dist\ at the repo root - one place to look,
# never under target\ (which cargo clean wipes).
#
#   dist\preview\*.png    each setup page rendered from the real setup UI
#   dist\update\*.png     the update dialog in each of its states
#   dist\setup-demo.exe   a runnable installer window (LOOK, don't install: its
#                         payload is a stub and its default target is the app's
#                         real folder)
#
# Usage: powershell -File scripts\preview.ps1 [-Icon path\to\icon.png]

param(
    [string]$Icon = 'D:\DEV\soundApp_R\Material\soundApp_app_icon.png'
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $out = Join-Path $root 'dist\preview'
    New-Item -ItemType Directory -Path $out -Force | Out-Null

    foreach ($page in 'options', 'progress', 'done', 'error', 'uninstall') {
        $render = @('run', '-q', '-p', 'nui-shell', '--example', 'setup_pages', '--',
                    $page, (Join-Path $out "$page.png"), '720', '540')
        if (Test-Path $Icon) { $render += @('--icon', $Icon) }
        & cargo @render
        if ($LASTEXITCODE -ne 0) { throw "render $page failed" }
    }

    $dialogs = Join-Path $root 'dist\update'
    New-Item -ItemType Directory -Path $dialogs -Force | Out-Null
    foreach ($state in 'available', 'downloading', 'ready', 'failed') {
        & cargo run -q -p nui-shell --example update_dialog -- `
            $state (Join-Path $dialogs "$state.png") 640 480
        if ($LASTEXITCODE -ne 0) { throw "render dialog $state failed" }
    }

    # A stub package: the setup binary pointing at itself, so the window opens
    # with a real version and the app's icon.
    $stub = Join-Path $env:TEMP 'nui-preview-stub'
    if (Test-Path $stub) { Remove-Item $stub -Recurse -Force }
    New-Item -ItemType Directory -Path "$stub\app" -Force | Out-Null
    & cargo build -q -p soundapp-setup --manifest-path 'D:\DEV\soundApp_R\Cargo.toml'
    $setup = 'D:\DEV\soundApp_R\target\debug\soundapp_r_setup.exe'
    Copy-Item $setup "$stub\app\soundapp_r.exe"
    & cargo run -q -p nui-shell --bin nui-pack -- --id SoundAppR `
        --manifest 'D:\DEV\soundApp_R\crates\soundapp\Cargo.toml' `
        --app-dir "$stub\app" --setup $setup --out "$stub\out"
    if ($LASTEXITCODE -ne 0) { throw 'pack failed' }
    Move-Item "$stub\out\SoundAppR-0.2.9-setup.exe" (Join-Path $root 'dist\setup-demo.exe') -Force
    Remove-Item $stub -Recurse -Force

    Write-Host ''
    Write-Host 'dist\setup-demo.exe    run it to see the window'
    Get-ChildItem $out -Filter *.png | ForEach-Object { Write-Host "dist\preview\$($_.Name)" }
    Get-ChildItem $dialogs -Filter *.png | ForEach-Object { Write-Host "dist\update\$($_.Name)" }
}
finally {
    Pop-Location
}

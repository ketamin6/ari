# Сборка и запуск ari neo (GNU-тулчейн, без Visual Studio).
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$mingw = 'D:\winlibs\mingw64\bin'
if (Test-Path $mingw) { $env:PATH = "$mingw;$env:PATH" }

& "$env:USERPROFILE\.cargo\bin\cargo.exe" '+stable-x86_64-pc-windows-gnu' build
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# GNU-сборке нужен WebView2Loader.dll рядом с exe.
$loader = Get-ChildItem "$env:USERPROFILE\.cargo\registry\src" -Recurse -Filter WebView2Loader.dll -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match 'webview2-com-sys-[^\\]+\\x64\\WebView2Loader\.dll$' } |
    Select-Object -First 1
if ($loader) { Copy-Item $loader.FullName 'target\debug\WebView2Loader.dll' -Force }

& '.\target\debug\ari.exe'

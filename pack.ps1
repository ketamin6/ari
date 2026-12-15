# ari build: dist\ari + dist\ari-<version>-win64.zip + dist\ari-setup-<version>.exe
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$mingw = 'D:\winlibs\mingw64\bin'
if (Test-Path $mingw) { $env:PATH = "$mingw;$env:PATH" }
$cargo = "$env:USERPROFILE\.cargo\bin\cargo.exe"
$toolchain = '+stable-x86_64-pc-windows-gnu'

& $cargo $toolchain build --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# GNU build needs WebView2Loader.dll beside the exe
$loader = Get-ChildItem "$env:USERPROFILE\.cargo\registry\src" -Recurse -Filter WebView2Loader.dll -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match 'webview2-com-sys-[^\\]+\\x64\\WebView2Loader\.dll$' } |
    Select-Object -First 1
if (-not $loader) { throw 'WebView2Loader.dll not found in cargo registry' }

$version = (Select-String -Path 'Cargo.toml' -Pattern '^version\s*=\s*"([^"]+)"').Matches.Groups[1].Value
$dist = Join-Path $PSScriptRoot 'dist'
$app = Join-Path $dist 'ari'
Remove-Item $dist -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $app | Out-Null

Copy-Item 'target\release\ari.exe' $app
Copy-Item $loader.FullName (Join-Path $app 'WebView2Loader.dll')
Copy-Item 'ui' $app -Recurse

$zip = Join-Path $dist "ari-$version-win64.zip"
Compress-Archive -Path $app -DestinationPath $zip -CompressionLevel Optimal

# setup: один exe, файлы из dist\ari упакованы внутрь; общий target — без пересборки wry
$env:CARGO_TARGET_DIR = Join-Path $PSScriptRoot 'target'
& $cargo $toolchain build --release --manifest-path 'setup-ui\Cargo.toml'
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
& $cargo $toolchain build --release --manifest-path 'setup\Cargo.toml'
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$setup = Join-Path $dist "ari-setup-$version.exe"
Copy-Item 'target\release\ari-setup.exe' $setup

"Built $zip"
"Built $setup"

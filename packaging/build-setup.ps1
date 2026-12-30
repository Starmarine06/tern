# Builds dist\TernSetup.exe: Tern, its dock, and the latest Blinkseek release
# from the Spotlight repository (checked against the SHA-256 GitHub publishes).
# Needs Inno Setup 6 and the GitHub CLI.
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
New-Item -ItemType Directory -Force dist | Out-Null

cargo build --release -p tern-files -p tern-shell
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root "target" }
if ($LASTEXITCODE) { throw "build failed" }

$release = gh release view -R Starmarine06/Spotlight --json tagName,assets | ConvertFrom-Json
$asset = $release.assets | Where-Object name -eq "BlinkseekSetup.exe"
if (-not $asset) { throw "the latest Spotlight release ($($release.tagName)) has no BlinkseekSetup.exe" }
$file = "dist\BlinkseekSetup.exe"
gh release download $release.tagName -R Starmarine06/Spotlight -p BlinkseekSetup.exe -D dist --clobber
if ($LASTEXITCODE) { throw "could not download Blinkseek" }
$hash = (Get-FileHash $file -Algorithm SHA256).Hash.ToLower()
if ("sha256:$hash" -ne $asset.digest) { throw "Blinkseek does not match the SHA-256 GitHub publishes" }
Write-Host "Blinkseek $($release.tagName) verified"

$version = ([regex]'(?m)^version = "([^"]+)"').Match((Get-Content crates\tern-files\Cargo.toml -Raw)).Groups[1].Value
$iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
& $iscc /Q "/DAppVersion=$version" "/DBuildDir=$target\release" packaging\tern.iss
if ($LASTEXITCODE) { throw "the installer did not build" }
$setup = Get-Item dist\TernSetup.exe
$sum = (Get-FileHash $setup -Algorithm SHA256).Hash.ToLower()
"$sum  TernSetup.exe" | Set-Content dist\TernSetup.exe.sha256 -Encoding ascii
Write-Host "dist\TernSetup.exe ($([int]($setup.Length/1MB)) MB) sha256 $sum"

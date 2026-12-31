param(
    [string]$Version = "",
    [switch]$SkipBuild,
    [switch]$Offline
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

if (-not $Version) {
    $cargoToml = Get-Content -Path (Join-Path $repoRoot "Cargo.toml") -Raw
    if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Could not read version from Cargo.toml"
    }
}

# Convert SemVer (e.g. 0.1.1-beta.42) to numeric PE FileVersion (0.1.1.42)
$core = $Version.Split('-')[0].Split('+')[0]
$fileVersion = "$core.0"
if ($Version -match '-beta\.(\d+)') {
    $fileVersion = "$core.$($Matches[1])"
}

if (-not $SkipBuild) {
    $cargoArgs = @("build", "--release")
    if ($Offline) { $cargoArgs += "--offline" }

    $vcvars = "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvars64.bat"
    if (Test-Path $vcvars) {
        $cmd = "`"$vcvars`" >nul && cargo $($cargoArgs -join ' ')"
        cmd /c $cmd
    } else {
        & cargo @cargoArgs
    }
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }
}

$exePath = Join-Path $repoRoot "target\release\voxpup.exe"
if (-not (Test-Path $exePath)) {
    throw "Release binary not found at $exePath"
}

$iscc = Get-Command iscc -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -ErrorAction SilentlyContinue
if (-not $iscc) {
    $candidates = @(
        "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
        "C:\Program Files\Inno Setup 6\ISCC.exe"
    )
    $iscc = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $iscc) {
    throw "Inno Setup 6 (ISCC.exe) not found. Install Inno Setup 6 and retry."
}

$distDir = Join-Path $repoRoot "dist"
New-Item -ItemType Directory -Path $distDir -Force | Out-Null

$issPath = Join-Path $repoRoot "installer\VoxPup.iss"
& $iscc `
    "/DMyAppVersion=$Version" `
    "/DMyAppFileVersion=$fileVersion" `
    "/DMySourceExe=$exePath" `
    "/DMyOutputDir=$distDir" `
    $issPath
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

$versionedSetup = Join-Path $distDir "VoxPup-Setup-$Version.exe"
$latestSetup = Join-Path $distDir "VoxPup-Setup.exe"
Copy-Item -Path $versionedSetup -Destination $latestSetup -Force

$hash = (Get-FileHash -Path $versionedSetup -Algorithm SHA256).Hash.ToLowerInvariant()
Set-Content -Path "$versionedSetup.sha256" -Value "$hash  VoxPup-Setup-$Version.exe" -Encoding ASCII

Write-Host "Built installer: $versionedSetup"
Write-Host "Versionless copy: $latestSetup"
Write-Host "SHA256: $hash"

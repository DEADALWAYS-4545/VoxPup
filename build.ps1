param(
    [switch]$PreferIgpu,
    [switch]$Run
)

$proc = Get-Process -Name "voxpup" -ErrorAction SilentlyContinue
if ($proc) {
    Write-Host "Stopping running voxpup..."
    $proc | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 300
}

$cargoArgs = @("build", "--release", "--offline")
if ($PreferIgpu) {
    $cargoArgs += @("--features", "prefer-igpu")
}

$cmd = "`"C:\Program Files\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvars64.bat`" >nul && cargo $($cargoArgs -join ' ')"
cmd /c $cmd
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

if ($Run) {
    Start-Process -FilePath ".\target\release\voxpup.exe"
}

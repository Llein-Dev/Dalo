# Build Dalo release executable on Windows (requires Rust >= 1.91 & VS 2022 Build Tools)
$ErrorActionPreference = "Stop"

$vcvars = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
if (-not (Test-Path $vcvars)) {
    $vcvars = "C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat"
}
if (-not (Test-Path $vcvars)) {
    Write-Error "Khong tim thay vcvars64.bat (Visual Studio 2022 Build Tools)."
    exit 1
}

$rustcVer = (& rustc --version)
Write-Host "Using $rustcVer"

cmd /c "call `"$vcvars`" >nul && cargo build --release --bin dalo"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

New-Item -ItemType Directory -Force -Path "dist" | Out-Null
Copy-Item -Force "target\release\dalo.exe" "dist\Dalo.exe"
Write-Host "Build thanh cong! File thuc thi: $(Resolve-Path 'dist\Dalo.exe')"

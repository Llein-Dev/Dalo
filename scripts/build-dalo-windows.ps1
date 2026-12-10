# Build Dalo release executable on Windows (requires Rust >= 1.91 & VS 2022 Build Tools)
$ErrorActionPreference = "Stop"

# Uu tien toolchain rustup trong %USERPROFILE%\.cargo\bin len dau PATH (tranh dinh ban cu trong Program Files)
$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if (Test-Path (Join-Path $cargoBin "rustc.exe")) {
    $env:PATH = "$cargoBin;$env:PATH"
}

# Them Strawberry Perl (uu tien) hoac Portable Perl vao PATH cho openssl-sys (SQLCipher)
$perlCandidates = @(
    "C:\Strawberry\perl\bin",
    "C:\Users\Admin\.gemini\antigravity\brain\72994975-3daa-4c29-a654-736a321e816e\scratch\perl\perl\bin"
)
$foundPerl = $perlCandidates | Where-Object { Test-Path (Join-Path $_ "perl.exe") } | Select-Object -First 1
if ($foundPerl) {
    $env:PATH = "$foundPerl;$env:PATH"
} else {
    $gitUsrBin = "C:\Program Files\Git\usr\bin"
    if (-not (Get-Command perl -ErrorAction SilentlyContinue) -and (Test-Path (Join-Path $gitUsrBin "perl.exe"))) {
        $env:PATH = "$env:PATH;$gitUsrBin"
    }
}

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

cmd /c "call `"$vcvars`" >nul && cargo build --release --bin dalo --offline"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

New-Item -ItemType Directory -Force -Path "dist" | Out-Null
Copy-Item -Force "target\release\dalo.exe" "dist\Dalo.exe"
Write-Host "Build thanh cong! File thuc thi: $(Resolve-Path 'dist\Dalo.exe')"

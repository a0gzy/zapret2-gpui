# ==============================================================================
# zapret2 (egui) - release packaging
# ==============================================================================
# Produces in dist\:
#   zapret2-v<ver>-win64.zip   portable folder: zapret2.exe, zapret2-svc.exe,
#                              bin\, lists\, strategies\ (top-level zapret2\)
#   zapret2-v<ver>-win64.exe   single file: the same payload embedded into the
#                              GUI, unpacked next to it on first start
#   SHA256SUMS.txt             checksums of both
#
# The zip is also the auto-update asset: the app downloads it from the
# GitHub release and swaps its install folder.
#
# Engine files come from scripts\setup_binaries.ps1 (pinned upstream
# releases, SHA256-verified). The hidden-driver (Monkey) DLL is built with
# Visual Studio when present, otherwise with MinGW-w64 gcc (-MingwBin).
#
# Toolchain: MSVC when Visual Studio is installed, otherwise the GNU Rust
# toolchain with MinGW-w64 from -MingwBin.
#
# Usage:  powershell -ExecutionPolicy Bypass -File scripts\build_dist.ps1 [-OutDir <folder>]
# ==============================================================================
param(
    [string]$MingwBin = "C:\Temp\zapret2-egui-toolchain\mingw64\bin",
    # Where the package goes (default: dist\). Use another folder when the
    # program is running from dist\zapret2: its files are in use.
    [string]$OutDir = ""
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$Manifest = Join-Path $Root "app\Cargo.toml"
$Release = Join-Path $Root "app\target\release"
$Dist = if ($OutDir) { $OutDir } else { Join-Path $Root "dist" }
$Version = (Select-String -Path $Manifest -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$Name = "zapret2-v$Version-win64"

# 1. Engine files.
$VsWhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
$HasVs = Test-Path $VsWhere
$NeedEngine = -not (Test-Path (Join-Path $Root "bin\winws2.exe"))
$NeedMonkey = -not (Test-Path (Join-Path $Root "bin\monkey\WinDivert.dll"))
if ($NeedEngine -or $NeedMonkey) {
    Write-Host "==> Fetching engine files and building the hidden driver DLL" -ForegroundColor Cyan
    $Setup = Join-Path $PSScriptRoot "setup_binaries.ps1"
    if ($HasVs) { & $Setup } else { & $Setup -MingwBin $MingwBin }
}

# 2. Toolchain.
$Toolchain = @()
if (-not $HasVs) {
    if (-not (Test-Path (Join-Path $MingwBin "dlltool.exe"))) {
        throw "Neither Visual Studio nor MinGW-w64 found. Install VS Build Tools or pass -MingwBin <mingw64\bin>."
    }
    $env:PATH = "$MingwBin;$env:PATH"
    $Toolchain = @("+stable-x86_64-pc-windows-gnu")
    Write-Host "==> Using GNU toolchain with $MingwBin" -ForegroundColor Cyan
    # MinGW windres breaks on spaces in include paths (the UAC manifest and
    # the icon are compiled from the build directory): build outside it.
    if ($Root.Contains(" ")) {
        $env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA "zapret2-target"
        $Release = Join-Path $env:CARGO_TARGET_DIR "release"
        Write-Host "==> Build directory: $env:CARGO_TARGET_DIR" -ForegroundColor Cyan
    }
}
# Smaller binaries: no debug symbols in the shipped exes.
$env:CARGO_PROFILE_RELEASE_STRIP = "true"
$CargoArgs = @("build", "--release", "--locked", "--manifest-path", $Manifest)

function Invoke-Cargo([string[]]$Extra) {
    & cargo @Toolchain @CargoArgs @Extra
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}

# Zip with forward-slash entry names (CreateFromDirectory on Windows
# PowerShell writes backslashes, which other unzip tools mishandle).
function New-Zip([string]$Source, [string]$Destination, [string]$Prefix) {
    $Source = (Resolve-Path $Source).Path
    $Archive = [System.IO.Compression.ZipFile]::Open($Destination, "Create")
    try {
        Get-ChildItem $Source -Recurse -File | ForEach-Object {
            $Rel = $_.FullName.Substring($Source.Length).TrimStart([char]92).Replace([string][char]92, "/")
            [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $Archive, $_.FullName, $Prefix + $Rel, [System.IO.Compression.CompressionLevel]::Optimal)
        }
    } finally {
        $Archive.Dispose()
    }
}

# 3. Plain GUI + service.
Write-Host "==> Building zapret2 and zapret2-svc" -ForegroundColor Cyan
Remove-Item Env:ZAPRET2_PAYLOAD -ErrorAction SilentlyContinue
Invoke-Cargo @("--bin", "zapret2", "--bin", "zapret2-svc")

# 4. Portable folder.
New-Item -ItemType Directory -Path $Dist -Force | Out-Null
$Stage = Join-Path $Dist "zapret2"
if (Test-Path $Stage) {
    # A program started from the stage folder keeps its exe files open.
    # Check before deleting: a half-removed folder breaks that program.
    foreach ($Exe in Get-ChildItem $Stage -Recurse -File -Filter *.exe) {
        try { [IO.File]::Open($Exe.FullName, "Open", "ReadWrite", "None").Dispose() }
        catch { throw "$($Exe.FullName) is in use: close the program started from $Stage or pass -OutDir <folder>" }
    }
    Remove-Item $Stage -Recurse -Force
}
New-Item -ItemType Directory -Path $Stage | Out-Null
Copy-Item (Join-Path $Release "zapret2.exe") (Join-Path $Stage "zapret2.exe")
Copy-Item (Join-Path $Release "zapret2-svc.exe") (Join-Path $Stage "zapret2-svc.exe")
foreach ($Dir in @("bin", "lists", "strategies")) {
    Copy-Item (Join-Path $Root $Dir) (Join-Path $Stage $Dir) -Recurse
}
# Empty placeholder folders carry nothing useful.
Get-ChildItem $Stage -Recurse -Directory | Sort-Object FullName -Descending |
    Where-Object { -not (Get-ChildItem $_.FullName -Force) } | Remove-Item

# 5. Portable archive (with a top-level zapret2\ folder).
$Zip = Join-Path $Dist "$Name.zip"
if (Test-Path $Zip) { Remove-Item $Zip }
New-Zip -Source $Stage -Destination $Zip -Prefix "zapret2/"

# 6. Payload for the single-file build: everything except the GUI itself.
$PayloadDir = Join-Path $Release "payload"
$Payload = Join-Path $Release "payload.zip"
if (Test-Path $PayloadDir) { Remove-Item $PayloadDir -Recurse -Force }
Copy-Item $Stage $PayloadDir -Recurse
Remove-Item (Join-Path $PayloadDir "zapret2.exe")
if (Test-Path $Payload) { Remove-Item $Payload }
New-Zip -Source $PayloadDir -Destination $Payload -Prefix ""

# 7. Single-file GUI with the payload embedded.
Write-Host "==> Building the single-file zapret2.exe" -ForegroundColor Cyan
$env:ZAPRET2_PAYLOAD = $Payload
try {
    Invoke-Cargo @("--bin", "zapret2")
} finally {
    Remove-Item Env:ZAPRET2_PAYLOAD -ErrorAction SilentlyContinue
}
$Single = Join-Path $Dist "$Name.exe"
Copy-Item (Join-Path $Release "zapret2.exe") $Single -Force

# 8. Checksums.
$Sums = foreach ($File in @($Zip, $Single)) {
    $Hash = (Get-FileHash $File -Algorithm SHA256).Hash.ToLower()
    "$Hash  $(Split-Path $File -Leaf)"
}
$Sums | Set-Content -Path (Join-Path $Dist "SHA256SUMS.txt") -Encoding ascii

Write-Host "==> Done:" -ForegroundColor Green
Get-ChildItem $Dist -File -Filter "zapret2-*" | ForEach-Object {
    Write-Host ("    {0}  {1:N1} MB" -f $_.Name, ($_.Length / 1MB))
}
Write-Host "    Portable folder: $Stage"

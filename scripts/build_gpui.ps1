# ==============================================================================
# zapret2 (gpui window) - release packaging
# ==============================================================================
# Produces in dist\gpui\ (or -OutDir):
#   zapret2\                  portable folder: zapret2.exe (the gpui window),
#                             zapret2-svc.exe, bin\, lists\, strategies\
#   zapret2-v<ver>-win64.zip  the same folder zipped, with a top-level
#                             zapret2\ folder. This exact name is what the
#                             in-app updater looks for in a GitHub release.
#   SHA256SUMS.txt            checksum of the zip
#
# Toolchain: MSVC when Visual Studio is installed (CI), otherwise the GNU
# Rust toolchain with MinGW-w64 from -MingwBin. The GNU route needs two
# extras, both handled here:
#   - gpui compiles its shaders with fxc.exe from the Windows SDK in release
#     builds; without the SDK, tools\fxc-shim stands in for it (it calls the
#     system d3dcompiler_47.dll);
#   - gpui's build script does not quote paths, so the cargo target folder
#     must not contain spaces (-TargetDir).
#
# Engine files come from scripts\setup_binaries.ps1 (pinned upstream
# releases, SHA256-verified) when bin\ is not populated yet.
#
# Usage:  powershell -ExecutionPolicy Bypass -File scripts\build_gpui.ps1 [-OutDir <folder>]
# ==============================================================================
param(
    [string]$MingwBin = "C:\Temp\zapret2-egui-toolchain\mingw64\bin",
    # GNU toolchain only: where cargo builds (no spaces allowed).
    [string]$TargetDir = "C:\Temp\zapret2-gpui-target",
    # Where the package goes (default: dist\gpui). Use another folder when
    # the program is running from the default one: its files are in use.
    [string]$OutDir = ""
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$Manifest = Join-Path $Root "app\Cargo.toml"
$Dist = if ($OutDir) { $OutDir } else { Join-Path $Root "dist\gpui" }
$Version = (Select-String -Path $Manifest -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$Name = "zapret2-v$Version-win64"

$VsWhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
$HasVs = Test-Path $VsWhere

# cargo writes progress to stderr; under "Stop" PowerShell 5.1 would turn
# the first such line into a terminating error.
function Invoke-Cargo([string[]]$CargoArgs) {
    $Previous = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    & cargo @CargoArgs 2>&1 | ForEach-Object { "$_" }
    $ErrorActionPreference = $Previous
    if ($LASTEXITCODE -ne 0) { throw "cargo $($CargoArgs[0]) failed" }
}

# Zip with forward-slash entry names (Compress-Archive on Windows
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

# 1. Engine files.
$NeedEngine = -not (Test-Path (Join-Path $Root "bin\winws2.exe"))
$NeedMonkey = -not (Test-Path (Join-Path $Root "bin\monkey\WinDivert.dll"))
if ($NeedEngine -or $NeedMonkey) {
    Write-Host "==> Fetching engine files and building the hidden driver DLL"
    $Setup = Join-Path $PSScriptRoot "setup_binaries.ps1"
    if ($HasVs) { & $Setup } else { & $Setup -MingwBin $MingwBin }
}

# 2. Toolchain.
$Build = @(
    "build", "--release", "--locked", "--manifest-path", $Manifest,
    "--features", "gpui-ui", "--bin", "zapret2-gpui", "--bin", "zapret2-svc"
)
if ($HasVs) {
    Write-Host "==> Using MSVC (shaders compiled by fxc.exe from the Windows SDK)"
    $Release = Join-Path $Root "app\target\release"
    if ($Root.Contains(" ")) {
        # Same limitation as on GNU: gpui's build script and paths with spaces.
        $Build += @("--target-dir", $TargetDir)
        $Release = Join-Path $TargetDir "release"
    }
} else {
    if (-not (Test-Path (Join-Path $MingwBin "dlltool.exe"))) {
        throw "Neither Visual Studio nor MinGW-w64 found. Install VS Build Tools or pass -MingwBin <mingw64\bin>."
    }
    if ($TargetDir -match "\s") { throw "TargetDir must not contain spaces: $TargetDir" }
    Write-Host "==> Using GNU toolchain with $MingwBin"
    $env:PATH = "$MingwBin;$env:PATH"
    $Gnu = "+stable-x86_64-pc-windows-gnu"

    Write-Host "==> fxc shim"
    $ShimTarget = Join-Path $TargetDir "fxc-shim"
    Invoke-Cargo @(
        $Gnu, "build", "--release",
        "--manifest-path", (Join-Path $Root "tools\fxc-shim\Cargo.toml"),
        "--target-dir", $ShimTarget
    )
    $env:GPUI_FXC_PATH = Join-Path $ShimTarget "release\fxc.exe"

    $Build = @($Gnu) + $Build + @("--target-dir", $TargetDir)
    $Release = Join-Path $TargetDir "release"
}

# 3. The window and the service.
Write-Host "==> zapret2-gpui, zapret2-svc"
# Smaller binaries: no debug symbols in the shipped exes.
$env:CARGO_PROFILE_RELEASE_STRIP = "true"
Invoke-Cargo $Build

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
Copy-Item (Join-Path $Release "zapret2-gpui.exe") (Join-Path $Stage "zapret2.exe")
Copy-Item (Join-Path $Release "zapret2-svc.exe") (Join-Path $Stage "zapret2-svc.exe")
foreach ($Dir in @("bin", "lists", "strategies")) {
    Copy-Item (Join-Path $Root $Dir) (Join-Path $Stage $Dir) -Recurse
}
# Empty placeholder folders carry nothing useful.
Get-ChildItem $Stage -Recurse -Directory | Sort-Object FullName -Descending |
    Where-Object { -not (Get-ChildItem $_.FullName -Force) } | Remove-Item

# 5. Archive with a top-level zapret2\ folder, and its checksum.
$Zip = Join-Path $Dist "$Name.zip"
if (Test-Path $Zip) { Remove-Item $Zip -Force }
New-Zip -Source $Stage -Destination $Zip -Prefix "zapret2/"
$Hash = (Get-FileHash $Zip -Algorithm SHA256).Hash.ToLower()
"$Hash  $Name.zip" | Set-Content -Path (Join-Path $Dist "SHA256SUMS.txt") -Encoding ascii

Write-Host "==> Done:"
Write-Host ("    {0}  {1:N1} MB" -f (Split-Path $Zip -Leaf), ((Get-Item $Zip).Length / 1MB))
Write-Host ("    zapret2.exe  {0:N1} MB" -f ((Get-Item (Join-Path $Stage "zapret2.exe")).Length / 1MB))
Write-Host "    Portable folder: $Stage"

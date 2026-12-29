# Windows x64, rustup stable GNU and the Qt MinGW kit. Environment changes
# apply to this invocation only. Pass cargo arguments or run with no arguments.
$ErrorActionPreference = 'Stop'
$tools = if ($env:TWINSCP_TOOLS) { $env:TWINSCP_TOOLS } else { 'C:\Tools\TwinSCP' }
$qt = Join-Path $tools 'Qt\6.8.3\mingw_64\bin'
$mingw = Join-Path $tools 'Qt\Tools\mingw1310_64\bin'
if (!(Test-Path "$qt\qmake.exe") -or !(Test-Path "$mingw\g++.exe")) {
    throw "Qt 6.8.3 / MinGW 13.1 not found in $tools. See README.md."
}

# GCC 13 cannot resolve non-ASCII paths to the Rust libraries on Windows.
# Use local directory junctions without copying or moving the user's SDK.
function Get-ToolPath([string]$Path, [string]$AliasName) {
    $source = (Resolve-Path -LiteralPath $Path).Path
    if ($source -notmatch '[^\x21-\x7e]') { return $source }
    $link = Join-Path $tools $AliasName
    if (!(Test-Path -LiteralPath $link)) {
        New-Item -ItemType Junction -Path $link -Target $source | Out-Null
    }
    $item = Get-Item -LiteralPath $link -Force
    if ($item.LinkType -ne 'Junction' -or @($item.Target)[0] -ne $source) {
        throw "$link must point to $source"
    }
    return $link
}

$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$HOME\.cargo" }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { "$HOME\.rustup" }
$old = @{}
foreach ($key in 'Path', 'QMAKE', 'CARGO_HOME', 'RUSTUP_HOME', 'RUSTFLAGS', 'TEMP', 'TMP', 'CARGO_BUILD_JOBS') {
    $old[$key] = [Environment]::GetEnvironmentVariable($key)
}
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    $env:CARGO_HOME = Get-ToolPath $cargoHome '.cargo'
    $env:RUSTUP_HOME = Get-ToolPath $rustupHome '.rustup'
    $env:Path = "$env:CARGO_HOME\bin;$qt;$mingw;$env:Path"
    $env:QMAKE = "$qt\qmake.exe"
    $env:TMP = (New-Item -ItemType Directory -Force -Path "$tools\tmp").FullName
    $env:TEMP = $env:TMP
    $toolchain = 'stable-x86_64-pc-windows-gnu'
    $sysroot = "$env:RUSTUP_HOME\toolchains\$toolchain"
    if (!(Test-Path "$sysroot\bin\rustc.exe")) { throw "Run rustup toolchain install $toolchain" }
    $env:RUSTFLAGS = "--sysroot=$sysroot -C link-self-contained=yes $env:RUSTFLAGS".Trim()
    if (!$env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = '3' }
    if ($args.Count -eq 0) { $args = @('run', '--locked') }
    & cargo "+$toolchain" @args
    $code = $LASTEXITCODE
} finally {
    Pop-Location
    foreach ($key in $old.Keys) { [Environment]::SetEnvironmentVariable($key, $old[$key]) }
}
exit $code

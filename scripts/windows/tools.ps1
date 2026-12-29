# The Cargo wrapper and the Windows packager must use the same kit.
$tools = if ($env:TWINSCP_TOOLS) { $env:TWINSCP_TOOLS } else { 'C:\Tools\TwinSCP' }
$qt = Join-Path $tools 'Qt\6.8.3\mingw_64\bin'
$mingw = Join-Path $tools 'Qt\Tools\mingw1310_64\bin'
if (!(Test-Path -LiteralPath "$qt\qmake.exe") -or !(Test-Path -LiteralPath "$mingw\g++.exe")) {
    throw "Qt 6.8.3 / MinGW 13.1 not found in $tools. See rust/README.md."
}

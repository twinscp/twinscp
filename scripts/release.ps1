#Requires -Version 5.1
# Build the Windows x64 GUI and publish a self-contained ZIP and SHA-256 file.
[CmdletBinding()]
param(
    [ValidateNotNullOrEmpty()][string]$OutputDirectory = "$PSScriptRoot\..\target\dist",
    [switch]$SmokeTest
)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\windows\tools.ps1"
Add-Type -AssemblyName System.IO.Compression.FileSystem

function Assert-ReleaseFiles([string]$Directory) {
    # windeployqt may only warn about missing optional Qt modules. These are
    # required by TwinSCP, including dynamically loaded styles and codecs.
    $required = @(
        'TwinSCP.exe', 'qt.conf', 'Qt6Core.dll', 'Qt6Gui.dll', 'Qt6Network.dll',
        'Qt6Qml.dll', 'Qt6Quick.dll', 'Qt6QuickControls2.dll', 'Qt6QuickLayouts.dll',
        'Qt6QuickDialogs2.dll', 'Qt6Svg.dll',
        'libgcc_s_seh-1.dll', 'libstdc++-6.dll', 'libwinpthread-1.dll',
        'D3Dcompiler_47.dll', 'opengl32sw.dll', 'translations\qt_ru.qm',
        'plugins\platforms\qwindows.dll', 'plugins\tls\qschannelbackend.dll',
        'plugins\imageformats\qgif.dll', 'plugins\imageformats\qico.dll',
        'plugins\imageformats\qjpeg.dll', 'plugins\imageformats\qsvg.dll',
        'plugins\imageformats\qwebp.dll', 'plugins\iconengines\qsvgicon.dll',
        'qml\QtQuick\Controls\Basic\qmldir', 'qml\QtQuick\Controls\FluentWinUI3\qmldir',
        'qml\QtQuick\Layouts\qmldir', 'qml\QtQuick\Dialogs\qmldir',
        'qml\QtQuick\Controls\FluentWinUI3\qtquickcontrols2fluentwinui3styleplugin.dll',
        'qml\QtQuick\Dialogs\qtquickdialogsplugin.dll'
    )
    foreach ($file in $required) {
        if (!(Test-Path -LiteralPath (Join-Path $Directory $file) -PathType Leaf)) {
            throw "Missing $file in release. Check the Qt kit and MinGW. See rust/README.md."
        }
    }

    # Inspect the import tables, including all QML and image plugins. Do not
    # resolve missing imports against the developer's PATH.
    Push-Location -LiteralPath $Directory
    try {
        $libraries = Get-ChildItem -Recurse -File -Filter '*.dll'
        $paths = @('TwinSCP.exe') + @($libraries | ForEach-Object { $_.FullName.Substring($Directory.Length + 1) })
        if ($paths -like 'plugins\qmltooling\*' -or $paths -contains 'plugins\tls\qopensslbackend.dll') {
            throw 'Unexpected QML debugging or OpenSSL plugin in release'
        }
        $info = & "$mingw\objdump.exe" -p @paths | Select-String 'file format|Subsystem\s+0|DLL Name:'
        if ($LASTEXITCODE) { throw 'Could not inspect release binaries' }
        $subsystems = @($info.Line -match '^Subsystem\s+')
        if (@($info.Line -match 'file format pei-x86-64').Count -ne $paths.Count -or
            $subsystems[0] -notmatch '^Subsystem\s+0*2\b') {
            throw 'Expected a Windows GUI executable and x64 binaries'
        }
        foreach ($line in $info.Line) {
            if ($line -match 'DLL Name:\s*(\S+)') {
                $dll = $Matches[1]
                if ($dll -notmatch '^(api|ext)-ms-win-' -and $dll -notin $libraries.Name -and
                    !(Test-Path -LiteralPath "$env:SystemRoot\System32\$dll" -PathType Leaf)) {
                    throw "Missing dependency: $dll"
                }
            }
        }
        Write-Host "Verified $($paths.Count) Windows x64 binaries."
    } finally {
        Pop-Location
    }
}

foreach ($tool in "$qt\windeployqt.exe", "$qt\qmlimportscanner.exe", "$mingw\strip.exe", "$mingw\objdump.exe") {
    if (!(Test-Path -LiteralPath $tool -PathType Leaf)) { throw "Missing $tool" }
}

$cargo = "$PSScriptRoot\rust.ps1"
$metadata = & $cargo metadata --locked --format-version 1 --no-deps | ConvertFrom-Json
if ($LASTEXITCODE) { throw 'Cargo metadata failed' }
$package = $metadata.packages | Where-Object name -eq 'twinscp'
if (!$package.version) { throw 'Missing twinscp package version' }
$name = "TwinSCP-$($package.version)-windows-x64"

# Apply the GUI subsystem only to the client, not build tools or test runners.
$messages = & $cargo rustc --release --locked -p twinscp --bin twinscp --message-format=json-render-diagnostics '--' -C link-arg=-mwindows
if ($LASTEXITCODE) { throw 'Release build failed' }
$artifact = $messages | ForEach-Object { $_ | ConvertFrom-Json } |
    Where-Object { $_.package_id -eq $package.id -and $_.executable }
if (!$artifact.executable) { throw 'Cargo did not report the TwinSCP executable' }

$destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
$dist = [IO.Directory]::CreateDirectory($destination).FullName
$stage = New-Item -ItemType Directory -Path (Join-Path $dist ".twinscp-$([guid]::NewGuid().ToString('N'))")
try {
    $app = (New-Item -ItemType Directory -Path (Join-Path $stage.FullName $name)).FullName
    $exe = Join-Path $app 'TwinSCP.exe'
    Copy-Item -LiteralPath $artifact.executable -Destination $exe
    & "$mingw\strip.exe" --strip-unneeded $exe
    if ($LASTEXITCODE) { throw 'Could not strip the release executable' }

    Write-Host "Deploying Qt for $name..."
    $deploy = @(
        '--release', '--compiler-runtime', '--no-system-dxc-compiler',
        '--qmldir', "$PSScriptRoot\..\rust\desktop\qml", '--translations', 'ru,en',
        '--skip-plugin-types', 'qmltooling', '--exclude-plugins', 'qopensslbackend',
        '--include-plugins', 'qgif,qico,qjpeg,qsvg,qwebp,qsvgicon,qschannelbackend',
        '--dir', $app, '--plugindir', "$app\plugins", '--qml-deploy-dir', "$app\qml"
    )
    $oldPath = $env:Path
    try {
        $env:Path = "$qt;$mingw;$oldPath"
        # With Qt 6.8.3, --verbose 0 also disables plugin exclusions.
        & "$qt\windeployqt.exe" @deploy $exe | ForEach-Object { Write-Verbose $_ }
        if ($LASTEXITCODE) { throw 'Qt deployment failed' }
    } finally {
        $env:Path = $oldPath
    }
    Copy-Item -LiteralPath "$PSScriptRoot\windows\qt.conf", "$PSScriptRoot\windows\README.txt" -Destination $app
    Assert-ReleaseFiles $app

    $zip = Join-Path $stage.FullName "$name.zip"
    [IO.Compression.ZipFile]::CreateFromDirectory($app, $zip, [IO.Compression.CompressionLevel]::Optimal, $true)
    if ($SmokeTest) {
        $test = Join-Path $stage.FullName 'unpacked'
        [IO.Compression.ZipFile]::ExtractToDirectory($zip, $test)
        & "$PSScriptRoot\windows\test-startup.ps1" -Executable "$test\$name\TwinSCP.exe" -ProfileDirectory "$test\profile"
    }

    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $name.zip" | Set-Content -LiteralPath "$zip.sha256" -Encoding ascii
    Move-Item -LiteralPath $zip, "$zip.sha256" -Destination $dist -Force
    Write-Host "ZIP: $(Join-Path $dist "$name.zip")"
    Write-Host "SHA-256: $hash"
} finally {
    # Only the private staging directory belongs to this run.
    if ($stage.Parent.FullName.TrimEnd('\') -eq $dist.TrimEnd('\') -and $stage.Name -match '^\.twinscp-[0-9a-f]{32}$') {
        Remove-Item -LiteralPath $stage.FullName -Recurse -Force
    }
}

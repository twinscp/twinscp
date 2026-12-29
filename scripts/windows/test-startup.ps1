# Run the real Qt window with a temporary profile and no developer search paths.
param(
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$ProfileDirectory
)

$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Path $ProfileDirectory | Out-Null
$info = [Diagnostics.ProcessStartInfo]::new($Executable, '--workspace')
$info.WorkingDirectory = $ProfileDirectory
$info.UseShellExecute = $false
$info.RedirectStandardInput = $true
$info.RedirectStandardOutput = $true
$info.RedirectStandardError = $true
$envVars = $info.EnvironmentVariables
$envVars.Clear()
foreach ($key in 'SystemRoot', 'windir', 'SystemDrive', 'ComSpec', 'ProgramData', 'OS', 'USERNAME') {
    $envVars[$key] = [Environment]::GetEnvironmentVariable($key)
}
foreach ($key in 'TMP', 'TEMP', 'USERPROFILE', 'HOME', 'APPDATA', 'LOCALAPPDATA') {
    $envVars[$key] = $ProfileDirectory
}
$envVars['PATH'] = "$env:SystemRoot\System32;$env:SystemRoot"
$envVars['QT_FORCE_STDERR_LOGGING'] = '1'

$process = [Diagnostics.Process]::Start($info)
try {
    $errors = $process.StandardError.ReadToEndAsync()
    $ready = $process.StandardOutput.ReadLineAsync()
    if (!$ready.Wait(30000) -or !$ready.Result -or ($ready.Result | ConvertFrom-Json).op -ne 'ready') {
        throw 'TwinSCP did not signal that the workspace was ready'
    }
    $process.StandardInput.WriteLine('{"op":"bye"}')
    $process.StandardInput.Close()
    if (!$process.WaitForExit(15000) -or $process.ExitCode -ne 0) {
        throw 'TwinSCP did not shut down cleanly'
    }
    Write-Host 'Workspace started and closed from the extracted ZIP.'
} finally {
    if (!$process.HasExited) { $process.Kill() }
    $process.WaitForExit()
    if ($errors.Result) { Write-Warning $errors.Result }
    $process.Dispose()
}

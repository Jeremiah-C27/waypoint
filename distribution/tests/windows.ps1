# Run only on a clean hosted Windows runner. Do not launch Waypoint or configure adapters.
param([Parameter(Mandatory)][string] $Version)
$ErrorActionPreference = 'Stop'
$dir = Join-Path $env:LOCALAPPDATA 'Programs\AstraRMM\Waypoint'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Waypoint.lnk'
if ($env:WAYPOINT_RUNNER -ne 'github-hosted' -or (Test-Path $dir) -or (Test-Path $shortcut)) {
    throw 'Expected a clean GitHub-hosted Windows runner'
}
$setup = (Resolve-Path "target/windows/Waypoint-$Version-x64-setup.exe").Path
function Invoke-Setup([string]$File) {
    $process = Start-Process -FilePath $File -ArgumentList '/S' -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "Installer exited with $($process.ExitCode)" }
}
Invoke-Setup $setup
$files = @('Waypoint.exe','waypoint-ipmi.exe','waypoint-lbfo.exe','waypoint-tailnets.exe',
           'waypoint-health.exe', 'waypoint-teleport.exe','wintun.dll','Wintun license.txt','Third-party notices.txt','dependencies.json','LICENSE.txt','Uninstall.exe')
foreach ($name in $files) {
    if (!(Test-Path (Join-Path $dir $name))) { throw "Missing $name" }
}
$before = (Get-FileHash "$dir\Waypoint.exe").Hash
$lock = [IO.File]::OpenRead("$dir\waypoint-ipmi.exe")
try {
    $busy = Start-Process -FilePath $setup -ArgumentList '/S' -Wait -PassThru
    if (!$busy.ExitCode) { throw 'Installer did not reject a busy helper' }
} finally {
    $lock.Dispose()
}
if ($before -ne (Get-FileHash "$dir\Waypoint.exe").Hash) { throw 'Aborted installation changed the app' }
Invoke-Setup $setup
$uninstaller = Join-Path $env:TEMP "Waypoint-uninstall-$Version.exe"
Copy-Item -Path "$dir\Uninstall.exe" -Destination $uninstaller -Force
try {
    $uninstall = Start-Process -FilePath $uninstaller -ArgumentList @('/S', "_?=$dir") -Wait -PassThru
    if ($uninstall.ExitCode -ne 0) { throw "Uninstaller exited with $($uninstall.ExitCode)" }
} finally {
    Remove-Item -Path $uninstaller -Force -ErrorAction SilentlyContinue
}
if ((Test-Path $dir) -or (Test-Path $shortcut)) { throw 'Uninstall left application files behind' }

#Requires -Version 5.1
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Archive,
    [Parameter(Mandatory)][ValidatePattern('^[0-9A-Fa-f]{64}$')][string] $Sha256,
    [ValidateRange(2, 20)][int] $Runs = 5,
    [ValidateRange(5, 120)][int] $IdleSeconds = 10,
    [ValidateRange(1, 30000)][int] $TargetMs = 300,
    [switch] $EnforceTarget,
    [switch] $RequireSigned
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# ProjectDirs resolves Windows Known Folders, so changing APPDATA alone cannot
# isolate an existing user. Only run as a new standard user in a disposable VM.
if ($env:OS -ne 'Windows_NT' -or ![Environment]::Is64BitProcess -or
    $env:WAYPOINT_DISPOSABLE_VM -ne '1' -or ![Environment]::UserInteractive) {
    throw 'Requires an interactive x64 disposable Windows VM. See validate-windows.md.'
}
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = [Security.Principal.WindowsPrincipal]::new($identity)
if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator) -or
    $identity.Name -ne "$env:COMPUTERNAME\WaypointTest") {
    throw 'Use the non-elevated local WaypointTest account only.'
}
if (Get-Process -Name 'waypoint*' -ErrorAction SilentlyContinue) {
    throw 'Another Waypoint process is running.'
}
$roaming = [Environment]::GetFolderPath('ApplicationData')
$local = [Environment]::GetFolderPath('LocalApplicationData')
$profilePath = [Environment]::GetFolderPath('UserProfile')
foreach ($base in @($roaming, $local)) {
    if (!$base.StartsWith("$profilePath\", [StringComparison]::OrdinalIgnoreCase) -or
        (Test-Path -LiteralPath (Join-Path $base 'Astra'))) {
        throw 'Requires a fresh local profile with no Astra data or redirected folders.'
    }
}

$zip = Get-Item -LiteralPath $Archive
if ($zip.Name -notmatch '^Waypoint-(\d+\.\d+\.\d+)-windows-x64\.zip$') {
    throw 'Supply the original versioned Windows x64 ZIP.'
}
$release = "Waypoint-$($Matches[1])"
$work = Join-Path $local ("WaypointValidation-" + [guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $work
$copy = Join-Path $work 'package.zip'
Copy-Item -LiteralPath $zip.FullName -Destination $copy
if ((Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash -ne $Sha256) {
    throw 'Archive hash mismatch.'
}
Expand-Archive -LiteralPath $copy -DestinationPath $work -ErrorAction Stop
$folder = Join-Path $work $release
$manifest = @{}
foreach ($line in Get-Content -LiteralPath (Join-Path $folder 'SHA256SUMS') -Encoding UTF8) {
    if ($line -notmatch '^([a-fA-F0-9]{64})  ([^\\/:]+)$' -or $manifest.ContainsKey($Matches[2])) {
        throw 'Malformed or duplicate manifest entry.'
    }
    $manifest[$Matches[2]] = $Matches[1]
}
$files = @(Get-ChildItem -LiteralPath $folder -Force | Where-Object { $_.Name -ne 'SHA256SUMS' })
if ($files.Count -ne $manifest.Count) { throw 'Unexpected package contents.' }
foreach ($file in $files) {
    if ($file.PSIsContainer -or !$manifest.ContainsKey($file.Name) -or
        (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash -ne $manifest[$file.Name]) {
        throw "Invalid package member $($file.Name)"
    }
}
$unsigned = @()
foreach ($name in @("$release.exe", 'waypoint-ipmi.exe', 'waypoint-tailnets.exe',
                     'waypoint-health.exe', 'waypoint-teleport.exe', 'waypoint-lbfo.exe', 'wintun.dll')) {
    if (!$manifest.ContainsKey($name)) { throw "Missing binary $name" }
    $signature = Get-AuthenticodeSignature -LiteralPath (Join-Path $folder $name)
    if ($signature.Status -ne 'Valid') {
        if ($RequireSigned -or $signature.Status -ne 'NotSigned') {
            throw "Signature verification failed for $name ($($signature.Status))"
        }
        $unsigned += $name
    }
}

function Get-RouteSnapshot {
    Get-NetRoute -PolicyStore ActiveStore -ErrorAction Stop | ForEach-Object {
        "$($_.InterfaceIndex)|$($_.DestinationPrefix)|$($_.NextHop)|$($_.RouteMetric)"
    } | Sort-Object
}

$settings = Join-Path $roaming 'Astra\Waypoint\config'
$null = New-Item -ItemType Directory -Path $settings
$stream = [IO.File]::Open((Join-Path $settings 'settings.conf'), 'CreateNew', 'Write')
try {
    $content = "public_ip=false`nnotifications=false`nonboarded=true`nclose_to_tray=false`ncheck_interval=manual`n"
    $bytes = [Text.Encoding]::ASCII.GetBytes($content)
    $stream.Write($bytes, 0, $bytes.Length)
} finally { $stream.Dispose() }

$routes = @(Get-RouteSnapshot)
if (!$routes.Count) { throw 'Cannot establish route baseline.' }
$start = [Diagnostics.ProcessStartInfo]::new()
$start.FileName = Join-Path $folder "$release.exe"
$start.UseShellExecute = $false
$start.WorkingDirectory = $folder
$start.EnvironmentVariables.Remove('WAYPOINT_DEV_VAULT')
$measurements = foreach ($i in 1..$Runs) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $app = [Diagnostics.Process]::Start($start)
    try {
        do {
            $app.Refresh()
            if ($app.HasExited) { throw 'Exited before showing the main window.' }
            if ($watch.ElapsedMilliseconds -gt 15000) { throw 'Main window timeout.' }
            if ($app.MainWindowHandle -ne [IntPtr]::Zero -and $app.MainWindowTitle -eq 'Waypoint') { break }
            [Threading.Thread]::Sleep(5)
        } while ($true)
        $visible = $watch.Elapsed.TotalMilliseconds
        if (!$app.WaitForInputIdle(5000)) { throw 'Message loop timeout.' }
        $idle = $watch.Elapsed.TotalMilliseconds
        Start-Sleep -Seconds 3
        $app.Refresh()
        $cpu = $app.TotalProcessorTime
        $sample = [Diagnostics.Stopwatch]::StartNew()
        Start-Sleep -Seconds $IdleSeconds
        $app.Refresh()
        if ($app.HasExited -or !$app.Responding) { throw 'Window stopped responding.' }
        $percent = 100 * ($app.TotalProcessorTime - $cpu).TotalSeconds / $sample.Elapsed.TotalSeconds
        $row = [pscustomobject]@{
            Run = $i
            VisibleMs = [math]::Round($visible, 2)
            InputIdleMs = [math]::Round($idle, 2)
            CpuPercentOneCore = [math]::Round($percent, 2)
            WorkingSetMiB = [math]::Round($app.WorkingSet64 / 1048576, 2)
            PrivateMiB = [math]::Round($app.PrivateMemorySize64 / 1048576, 2)
            Handles = $app.HandleCount
        }
        if (!$app.CloseMainWindow() -or !$app.WaitForExit(10000) -or $app.ExitCode -ne 0) {
            throw 'Failed to close cleanly.'
        }
        if (Compare-Object -ReferenceObject $routes -DifferenceObject @(Get-RouteSnapshot)) {
            throw 'Active routes changed during validation. Investigate before releasing.'
        }
        $row
    } finally {
        try { if (!$app.HasExited) { $app.Kill(); $null = $app.WaitForExit(5000) } }
        finally { $app.Dispose() }
    }
}
$warm = @($measurements | Select-Object -Skip 1 -ExpandProperty VisibleMs | Sort-Object)
$p95 = $warm[([int][math]::Ceiling(0.95 * $warm.Count) - 1)]
[pscustomobject]@{
    Release = $release
    ArchiveSha256 = $Sha256
    UnsignedBinaries = $unsigned
    FirstVisibleMs = $measurements[0].VisibleMs
    WarmP95VisibleMs = $p95
    TargetMs = $TargetMs
    WarmTargetMet = ($p95 -lt $TargetMs)
    Samples = $measurements
} | ConvertTo-Json -Depth 4
if ($EnforceTarget -and $p95 -ge $TargetMs) { throw 'Warm launch target missed.' }

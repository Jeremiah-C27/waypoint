#Requires -Version 5.1
$ErrorActionPreference = 'SilentlyContinue'

function Section($name) { "`n=== $name ===" }
function Has($cmd) { [bool](Get-Command $cmd -ErrorAction SilentlyContinue) }

Section 'System'
$os = Get-CimInstance Win32_OperatingSystem
"{0} | build {1} | {2}" -f $os.Caption, $os.BuildNumber, $os.OSArchitecture
"PowerShell {0} | elevated: {1}" -f $PSVersionTable.PSVersion, ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

Section 'Physical adapters'
Get-NetAdapter -Physical | Sort-Object Name |
    Format-Table -AutoSize Name, InterfaceDescription, Status, LinkSpeed, MacAddress | Out-String -Width 200

Section 'All adapters (virtual included)'
Get-NetAdapter -IncludeHidden | Sort-Object Name |
    Format-Table -AutoSize Name, InterfaceDescription, Status, Virtual, DriverProvider | Out-String -Width 200

Section 'LBFO (Windows Server NIC Teaming)'
"NetLbfo module present: {0}" -f [bool](Get-Module -ListAvailable NetLbfo)
"New-NetLbfoTeam cmdlet present: {0}" -f (Has 'New-NetLbfoTeam')
if ($os.ProductType -eq 1) {
    "Note: this is a client edition. Microsoft doesn't support creating LBFO teams here even when the cmdlet exists."
}
$lbfoBinding = Get-NetAdapterBinding -ComponentID ms_lbfo -AllBindings -IncludeHidden
"ms_lbfo protocol bindings: {0}" -f (@($lbfoBinding).Count)
$lbfoBinding | Format-Table -AutoSize Name, DisplayName, Enabled | Out-String -Width 200
if (Has 'Get-NetLbfoTeam') {
    $teams = Get-NetLbfoTeam
    "LBFO teams: {0}" -f (@($teams).Count)
    foreach ($t in $teams) {
        "  {0}: mode={1} lb={2} status={3}" -f $t.Name, $t.TeamingMode, $t.LoadBalancingAlgorithm, $t.Status
        Get-NetLbfoTeamMember -Team $t.Name | ForEach-Object {
            "    member {0}: {1} {2} {3}" -f $_.Name, $_.AdministrativeMode, $_.OperationalStatus, $_.ReceiveLinkSpeed
        }
    }
}
$driver = Get-CimInstance Win32_SystemDriver | Where-Object { $_.Name -match 'lbfo|mslbfo|NdisImPlatform' }
$driver | Format-Table -AutoSize Name, State, PathName | Out-String -Width 200

Section 'Hyper-V and Switch Embedded Teaming (SET)'
$hv = Get-WindowsOptionalFeature -Online -FeatureName Microsoft-Hyper-V-All
"Hyper-V feature: {0}" -f $hv.State
"Hyper-V module: {0}" -f [bool](Get-Module -ListAvailable Hyper-V)
if (Has 'Get-VMSwitch') {
    Get-VMSwitch | ForEach-Object {
        "  switch {0}: type={1} embeddedTeaming={2} allowManagementOS={3}" -f $_.Name, $_.SwitchType, $_.EmbeddedTeamingEnabled, $_.AllowManagementOS
        if ($_.EmbeddedTeamingEnabled) {
            $team = Get-VMSwitchTeam -Name $_.Name
            "    members: {0} | lb={1} mode={2}" -f (($team.NetAdapterInterfaceDescription) -join ', '), $team.LoadBalancingAlgorithm, $team.TeamingMode
        }
    }
}

Section 'NetSwitchTeam'
"New-NetSwitchTeam available: {0}" -f (Has 'New-NetSwitchTeam')
if (Has 'Get-NetSwitchTeam') {
    Get-NetSwitchTeam | ForEach-Object { "  {0}: members={1}" -f $_.Name, (($_.Members) -join ', ') }
}

Section 'Vendor teaming'
Get-NetAdapter -IncludeHidden | Where-Object {
    $_.InterfaceDescription -match 'Multiplexor|\bTeam(ing)?\b|\bBond\b|Link Aggregation|Advanced Network Services|\bLACP\b'
} | Format-Table -AutoSize Name, InterfaceDescription, DriverProvider, DriverVersion | Out-String -Width 200
$uninstall = @(
    'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*'
)
Get-ItemProperty -Path $uninstall | Where-Object {
    $_.DisplayName -match 'PROSet|Advanced Network Services|Realtek.*(Diagnostic|Team)|Killer|Marvell|Aquantia|Broadcom.*(BACS|Advanced Control)'
} | Sort-Object DisplayName -Unique |
    Format-Table -AutoSize DisplayName, DisplayVersion, Publisher | Out-String -Width 200

Section 'Default routes'
Get-NetRoute -DestinationPrefix '0.0.0.0/0', '::/0' |
    Format-Table -AutoSize InterfaceAlias, NextHop, RouteMetric, ifIndex | Out-String -Width 200

"`nDone. This script only reads system state."

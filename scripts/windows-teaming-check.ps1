#Requires -Version 5.1
# Run the production inventory and review logic against mock cmdlets only.
$ErrorActionPreference = 'Stop'
$file = Join-Path $PSScriptRoot '../src/network/windows_teaming.ps1'
$tree = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path $file),[ref]$null,[ref]$null)
foreach ($def in $tree.EndBlock.Statements) {
    if ($def -is [Management.Automation.Language.FunctionDefinitionAst] -and $def.Name -ne 'Test-Elevated') {
        . ([scriptblock]::Create($def.Extent.Text))
    }
}
function Assert-True($test,$message) { if (!$test) {throw $message} }
function Test-Elevated { return $script:admin }
function Get-CimInstance($class,$Filter) {
    if ($class -eq 'Win32_OperatingSystem') { return @{Caption='Microsoft Windows 11 Pro'} }
    if ($script:service) { return @{State='Running'} }
}
function Get-NetAdapter([switch]$Physical) { $script:nics }
function Set-NetAdapter($InputObject,$VlanID) {
    Assert-True ($InputObject.InterfaceGuid -eq 'id-1') 'Changed the wrong physical device.'
    $script:writes++
    $InputObject.VlanID=$VlanID
}
function Get-NetRoute { @{DestinationPrefix='0.0.0.0/0';InterfaceAlias='Ethernet'} }
function Get-NetLbfoTeam { $script:teams }
function Get-NetLbfoTeamMember($TeamOfTheMember) { $TeamOfTheMember.Members }
function Get-NetAdapterBinding { }
function Get-VMSwitchTeam { throw 'Insufficient permissions.' }
function Get-NetSwitchTeam {}
function New-NetLbfoTeam($Name, $TeamMembers, $TeamingMode, $LoadBalancingAlgorithm) {
    $script:writes++
    $members = @(foreach ($member in $TeamMembers) {
        @{Name=$member; AdministrativeMode='Active'; OperationalStatus='Active'}
    })
    $script:teams = @(@{Name=$Name; Members=$members; TeamingMode=$TeamingMode; LoadBalancingAlgorithm=$LoadBalancingAlgorithm; Status='Up'})
}
function Set-NetLbfoTeam($InputObject, $TeamingMode, $LoadBalancingAlgorithm) {
    $script:writes++
    $InputObject.TeamingMode = $TeamingMode
    $InputObject.LoadBalancingAlgorithm = $LoadBalancingAlgorithm
}
function Remove-NetLbfoTeam($InputObject) {
    Assert-True ($InputObject.Name -ceq 'Lab') 'Unexpected team removal.'
    $script:writes++
    $script:teams = @()
}
function Get-NetLbfoTeamNic($TeamOfTheTeamNic) { $script:vlans }
function Add-NetLbfoTeamNic($Team,$VlanID){
    Assert-True ($Team -eq 'Lab' -and $VlanID -eq 42) 'Wrong team or tag.'
    $script:writes++
    $script:vlans += @{Name='Lab VLAN 42';VlanID=42;Primary=$false;Default=$false}
    $script:nics += @{Name='Lab VLAN 42';Status='Up';InterfaceGuid='tag42'}
}
function Remove-NetLbfoTeamNic($InputObject) {
    Assert-True ($InputObject.Name -ceq 'Lab VLAN 42') 'Targeted the wrong interface.'
    $script:writes++
    $script:vlans=@($script:vlans|Where-Object{$_.VlanID -ne 42})
    $script:nics=@($script:nics|Where-Object{$_.InterfaceGuid -ne 'tag42'})
}
function Add-NetLbfoTeamMember($Team,$Name,$AdministrativeMode){
    Assert-True ($Team -ceq 'Lab' -and $Name -ceq 'Ethernet 3') 'Wrong member.'
    $script:writes++
    $script:teams[0].Members += @{Name=$Name;AdministrativeMode=$AdministrativeMode;OperationalStatus='Active'}
}
function Set-NetLbfoTeamMember($InputObject,$AdministrativeMode){
    $script:writes++
    $InputObject.AdministrativeMode=$AdministrativeMode
}
function Remove-NetLbfoTeamMember($InputObject){
    $script:writes++
    $script:teams[0].Members=@($script:teams[0].Members|Where-Object{$_.Name -ne $InputObject.Name})
}
function Assert-Blocked($request,$snapshot=(Get-Inventory)) {
    $before = $script:writes
    try { $null = Set-ReviewedTeam $request $snapshot; throw 'Should have refused.' }
    catch { if ($_.Exception.Message -eq 'Should have refused.') { throw } }
    Assert-True ($script:writes -eq $before) 'Windows changed a stale team.'
}
function Test-Path { $script:service }
function Get-Item { @{VersionInfo=@{FileVersion='10.0.20348.1'}} }
function Start-Sleep {}
$originalRoot=$env:SystemRoot
try {
    $env:SystemRoot = $PSScriptRoot
    $writes=0
    $teams=@()
    $vlans=@(@{Name='Lab';VlanID=0;Primary=$true;Default=$true})
    $nics=@()
    $admin=$true
    $service=$false
    $empty=Get-Inventory
    Assert-True ($empty.lbfo -eq 'ready' -and $empty.hyperv -eq 'denied' -and $empty.switch -eq 'ready') 'Incorrect Windows capability detection'
    Assert-True ($empty.provider -eq 'missing' -and $null -ne $empty.ethernet -and $empty.ethernet.Count -eq 0) 'Missing driver or empty inventory misreported'
    $service=$true
    $nics=@(
        @{Name='Ethernet'; ifType=6; Status='Up'; InterfaceGuid='id-1'; TransmitLinkSpeed=1000000000; InterfaceDescription='USB 1'},
        @{Name='Ethernet 2'; ifType=6; Status='Disconnected'; InterfaceGuid='id-2'; TransmitLinkSpeed=5000000000; InterfaceDescription='USB 2'},
        @{Name='Wi-Fi'; ifType=71; Status='Up'; InterfaceGuid='id-3'; InterfaceDescription='Wi-Fi adapter'}
    )
    $inv=Get-Inventory
    Assert-True ($inv.ethernet.Count -eq 2 -and $inv.provider -eq 'registered') 'Wrong physical adapters or provider'
    Assert-True ($inv.ethernet[0].primary -and $null -eq $inv.ethernet[1].speed) 'Down or default link misreported'
    $req=@{action='create';name='Lab';mode='SwitchIndependent';balance='Dynamic';members=$inv.ethernet}
    $admin=$false
    Assert-Blocked $req
    $admin=$true
    $nics[1].InterfaceGuid='replacement'
    Assert-Blocked $req
    $nics[1].InterfaceGuid='id-2'
    $req.name='Lab*'
    Assert-Blocked $req
    $req.name='Lab'
    $made=Set-ReviewedTeam (ConvertFrom-Json (ConvertTo-Json -Depth 12 -InputObject $req)) (Get-Inventory)
    Assert-True ($made.teams.Count -eq 1 -and $made.teams[0].members.Count -eq 2) 'Team readback failed'
    Assert-Blocked $req
    $edit=@{action='edit';name='Lab';mode='LACP';balance='TransportPorts';previous=$made.teams[0]}
    $changed=Set-ReviewedTeam (ConvertFrom-Json (ConvertTo-Json -Depth 12 -InputObject $edit)) (Get-Inventory)
    Assert-True ($changed.teams[0].mode -eq 'LACP') 'Team mode did not change'
    foreach ($action in @('detach','standby')) {
        $risk=@{action=$action;id='id-1';name='Lab';mode='LACP';balance='TransportPorts';previous=$changed.teams[0]}
        Assert-Blocked $risk
        $nics[1].Status='Up'
        $healthy=Get-Inventory
        $risk.previous=$healthy.teams[0]
        $teams[0].Members[1].OperationalStatus='Failed'
        Assert-Blocked $risk $healthy
        $risk.previous=(Get-Inventory).teams[0]
        Assert-Blocked $risk
        $teams[0].Members[1].OperationalStatus='Active'
        $nics[1].Status='Disconnected'
        $risk.previous=$healthy.teams[0]
        Assert-Blocked $risk $healthy
    }
    $nics+=@{Name='Ethernet 3';ifType=6;InterfaceGuid='id-4';Status='Up';TransmitLinkSpeed=1000000000}
    $fresh=Get-Inventory
    $member=@{action='add';name='Lab';mode='SwitchIndependent';balance='Dynamic';previous=$fresh.teams[0];members=@($fresh.ethernet[2])}
    $added=Set-ReviewedTeam (ConvertFrom-Json (ConvertTo-Json -Depth 12 -InputObject $member)) $fresh
    Assert-True ($added.teams[0].members.Count -eq 3) 'Did not attach adapter.'
    Assert-Blocked $member
    $member.action='standby';$member.id='id-4';$member.previous=$added.teams[0];$member.members=@()
    $backup=Set-ReviewedTeam (ConvertFrom-Json (ConvertTo-Json -Depth 12 -InputObject $member)) $added
    Assert-True ($backup.teams[0].members[2].role -eq 'Standby') 'Role was not read back.'
    $member.id='id-2';$member.previous=$backup.teams[0]
    Assert-Blocked $member
    $member.id='id-4';$member.action='activate'
    $activated=Set-ReviewedTeam (ConvertFrom-Json (ConvertTo-Json -Depth 12 -InputObject $member)) $backup
    $member.previous=$activated.teams[0];$member.action='detach'
    $shorter=Set-ReviewedTeam (ConvertFrom-Json (ConvertTo-Json -Depth 12 -InputObject $member)) $activated
    Assert-True ($shorter.teams[0].members.Count -eq 2) 'Did not detach adapter.'
    $v=@{action='addvlan';name='Lab';mode='SwitchIndependent';balance='Dynamic';previous=$shorter.teams[0];vlan=0}
    Assert-Blocked $v
    $v.vlan=4095;Assert-Blocked $v
    $v.vlan=42
    $tagged=Set-ReviewedTeam (ConvertFrom-Json (ConvertTo-Json -Depth 12 -InputObject $v)) $shorter
    Assert-True ($tagged.teams[0].interfaces.Count -eq 2 -and $tagged.teams[0].interfaces[1].id -eq 'tag42') 'No VLAN interface.'
    $v.previous=$tagged.teams[0]
    Assert-Blocked $v
    $v.action='detachvlan'
    $vlans[1].Primary=$true;Assert-Blocked $v
    $vlans[1].Primary=$false
    $v.vlan=0;Assert-Blocked $v
    $v.vlan=42
    $changed=Set-ReviewedTeam (ConvertFrom-Json (ConvertTo-Json -Depth 12 -InputObject $v)) (Get-Inventory)
    Assert-True ($changed.teams[0].interfaces.Count -eq 1) 'VLAN was not removed.'
    $edit.action='remove'
    Assert-Blocked $edit
    $edit.previous=$changed.teams[0]
    $removed=Set-ReviewedTeam (ConvertFrom-Json (ConvertTo-Json -Depth 12 -InputObject $edit)) (Get-Inventory)
    Assert-True ($removed.teams.Count -eq 0 -and $writes -eq 9) 'Unexpected number of operations'
    $nics[0].VlanID=0
    $service=$false
    $single=Get-Inventory
    $req=@{action='tag';name='Ethernet';members=@($single.ethernet[0]);vlan=300}
    Assert-True ($single.ethernet[0].vlan -eq 0 -and $null -eq $single.ethernet[1].vlan) 'Unknown tag must not become a zero.'
    $admin=$false;Assert-Blocked $req;$admin=$true
    $nics[0].VlanID=31;Assert-Blocked $req;$nics[0].VlanID=0
    $req.vlan=0;Assert-Blocked $req
    $req.vlan=4095;Assert-Blocked $req
    $req.vlan=300
    $tagged = Set-ReviewedTeam $req (Get-Inventory)
    Assert-True ($tagged.ethernet[0].vlan -eq 300) 'Driver VLAN was not confirmed.'
    Assert-Blocked $req
    $req.action='untag';$req.members=@($tagged.ethernet[0])
    $clear = Set-ReviewedTeam $req (Get-Inventory)
    Assert-True ($clear.ethernet[0].vlan -eq 0 -and $writes -eq 11) 'Driver tag removal failed.'
    Write-Output 'Standalone adapter VLAN checks passed.'
    Write-Output 'Windows 11 LBFO inventory, missing provider, permission, exact identity, create, edit, add, standby, activate, detach, VLAN safety and removal passed.'
} finally {
    $env:SystemRoot=$originalRoot
}

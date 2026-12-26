# Windows PowerShell 5.1. The only input is a single JSON request on stdin.
# Names, modes and adapter IDs are values. No expressions are constructed.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$WarningPreference = 'SilentlyContinue'
[Console]::InputEncoding = [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

function Test-Tool($name) {
    return [bool](Get-Command -Name $name -CommandType Function,Cmdlet -ErrorAction SilentlyContinue)
}
function Get-Failure($failure) {
    if ($failure.CategoryInfo.Category -in @('PermissionDenied','SecurityError','AuthenticationError') -or
        $failure.Exception -is [UnauthorizedAccessException] -or
        $failure.Exception.Message -match 'access.+denied|permissions?|0x80070005|unauthorized') { return 'denied' }
    return 'error'
}
function Get-Up($nic) {
    if (!$nic) { return $null }
    if ($nic.Status -eq 'Up') { return $true }
    if ($nic.Status -in @('Down','Disconnected','Disabled','Not Present','LowerLayerDown')) { return $false }
    return $null
}
function Get-Speed($nic) {
    if (!$nic -or $nic.Status -ne 'Up') { return $null }
    try {
        if ($nic.PSBase.CimInstanceProperties) {
            $value = [double]$nic.PSBase.CimInstanceProperties['TransmitLinkSpeed'].Value
            if ($value -le 0) { $value = [double]$nic.PSBase.CimInstanceProperties['ReceiveLinkSpeed'].Value }
        } else {
            $value = [double]$nic.TransmitLinkSpeed
            if ($value -le 0) { $value = [double]$nic.ReceiveLinkSpeed }
        }
    } catch { return $null }
    if ($value -ge 1000000 -and $value -lt 1e15) { return [int]($value / 1000000) }
    return $null
}
function Get-Member($name, $status='', $role='') {
    $matchesByName = @($adapters | Where-Object { $_.Name -eq $name })
    if (!$matchesByName.Count) {
        $matchesByName = @($adapters | Where-Object { $_.InterfaceDescription -eq $name })
    }
    $nic = $null
    if ($matchesByName.Count -eq 1) {
        $nic = $matchesByName[0]
        $name = $nic.Name
        if (!$status) { $status = [string]$nic.Status }
    }
    [ordered]@{name=[string]$name; id=[string]$nic.InterfaceGuid; role=[string]$role
        status=[string]$status; up=(Get-Up $nic); speed=(Get-Speed $nic)}
}
function Get-Team($item, $kind) {
    $name = [string]$item.Name
    $members = @()
    $interfaces = $null
    if ($kind -eq 'lbfo') {
        $members = @(Get-NetLbfoTeamMember -TeamOfTheMember $item -ErrorAction Stop | ForEach-Object {
            Get-Member $_.Name $_.OperationalStatus $_.AdministrativeMode
        })
        if (Test-Tool 'Get-NetLbfoTeamNic') {
            try {
                $interfaces = @(Get-NetLbfoTeamNic -TeamOfTheTeamNic $item -ErrorAction Stop | ForEach-Object {
                    $title = [string]$_.Name
                    $tag = [int]$_.VlanID
                    $matchesByName = @($adapters | Where-Object { $_.Name -eq $title })
                    $id = ''
                    if ($matchesByName.Count -eq 1) { $id = [string]$matchesByName[0].InterfaceGuid }
                    $keep = $tag -le 0 -or [string]$_.Primary -notin @('False','0') -or [string]$_.Default -notin @('False','0')
                    [ordered]@{name=$title; id=$id; vlan=$tag; protected=$keep; route=[bool]($title -in $routes)}
                })
            } catch { $interfaces = $null }
        }
    } elseif ($kind -eq 'set') {
        $members = @(foreach ($nic in $item.NetAdapterInterfaceDescription) { Get-Member $nic })
    } else {
        $names = $item.Members
        if (!$names) { $names = $item.TeamMembers }
        $members = @(foreach ($nic in $names) {
            if ($nic.Name) { Get-Member $nic.Name } else { Get-Member $nic }
        })
    }
    [ordered]@{kind=$kind; name=$name; mode=[string]$item.TeamingMode
        balance=[string]$item.LoadBalancingAlgorithm; status=[string]$item.Status
        primary=[bool]($name -in $routes -or @($interfaces | Where-Object { $_.route }).Count -gt 0)
        members=$members; interfaces=$interfaces}
}

function Test-Elevated {
    return ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Get-Inventory {
    $os = 'Windows'
    try { $os = [string](Get-CimInstance Win32_OperatingSystem -ErrorAction Stop).Caption } catch {}
    $admin = Test-Elevated
    $adapters = @()
    $physical = $null
    try {
        $adapters = @(Get-NetAdapter -ErrorAction Stop)
        $physical = @(Get-NetAdapter -Physical -ErrorAction Stop | Where-Object {
            ($_.ifType -eq 6 -or $_.PhysicalMediaType -eq '802.3') -and $_.Status -ne 'Not Present'
        } | Sort-Object Name)
    } catch {}
    $routes = @()
    $routeKnown = $false
    try {
        $routes = @(Get-NetRoute -ErrorAction Stop | Where-Object { $_.DestinationPrefix -in @('0.0.0.0/0','::/0') } |
                       ForEach-Object { [string]$_.InterfaceAlias })
        $routeKnown = $true
    } catch {}
    $info = [ordered]@{
        os=$os; admin=$admin; create=(Test-Tool 'New-NetLbfoTeam'); edit=(Test-Tool 'Set-NetLbfoTeam')
        remove=(Test-Tool 'Remove-NetLbfoTeam'); route_known=$routeKnown
        set_vlan=(Test-Tool 'Set-NetAdapter')
        add_member=(Test-Tool 'Add-NetLbfoTeamMember'); detach_member=(Test-Tool 'Remove-NetLbfoTeamMember')
        set_role=(Test-Tool 'Set-NetLbfoTeamMember'); add_vlan=(Test-Tool 'Add-NetLbfoTeamNic')
        detach_vlan=(Test-Tool 'Remove-NetLbfoTeamNic')
        lbfo='missing'; hyperv='missing'; switch='missing'; teams=@(); ethernet=$null
        provider='unknown'; driver=''; service=''; bindings=$null
    }
    if (Test-Tool 'Get-NetLbfoTeam') {
        try {
            $items = @(Get-NetLbfoTeam -ErrorAction Stop | ForEach-Object { Get-Team $_ 'lbfo' })
            $info.teams += $items
            $info.lbfo = 'ready'
        } catch { $info.lbfo = Get-Failure $_ }
    }
    if (Test-Tool 'Get-VMSwitchTeam') {
        try {
            $items = @(Get-VMSwitchTeam -ErrorAction Stop | ForEach-Object { Get-Team $_ 'set' })
            $info.teams += $items
            $info.hyperv = 'ready'
        } catch { $info.hyperv = Get-Failure $_ }
    }
    if (Test-Tool 'Get-NetSwitchTeam') {
        try {
            $items = @(Get-NetSwitchTeam -ErrorAction Stop | ForEach-Object { Get-Team $_ 'switch' })
            $info.teams += $items
            $info.switch = 'ready'
        } catch { $info.switch = Get-Failure $_ }
    }
    $claimed = @($info.teams | ForEach-Object { $_.members } | ForEach-Object { $_.name })
    try {
        $claimed += @(Get-NetAdapterBinding -ComponentID vms_pp -ErrorAction SilentlyContinue |
            Where-Object { $_.Enabled } | ForEach-Object { $_.Name })
    } catch {}
    if ($null -ne $physical) {
        $info.ethernet = @(foreach ($nic in $physical) {
            $vlan=$null
            if ($null -ne $nic.VlanID -and $nic.VlanID -ge 0 -and $nic.VlanID -le 4094) { $vlan=[int]$nic.VlanID }
            [ordered]@{vlan=$vlan; name=[string]$nic.Name; id=[string]$nic.InterfaceGuid; model=[string]$nic.InterfaceDescription
                up=(Get-Up $nic); speed=(Get-Speed $nic); primary=[bool]($nic.Name -in $routes)
                claimed=[bool]($nic.Name -in $claimed)}
        })
    }
    try {
        $info.bindings = @(Get-NetAdapterBinding -AllBindings -IncludeHidden -ComponentID ms_lbfo -ErrorAction Stop).Count
    } catch {}
    try {
        $driver = Join-Path $env:SystemRoot 'System32\drivers\mslbfoprovider.sys'
        $file = Test-Path -LiteralPath $driver -PathType Leaf
        if ($file) { $info.driver = [string](Get-Item -LiteralPath $driver).VersionInfo.FileVersion }
        $svc = Get-CimInstance Win32_SystemDriver -Filter "Name='mslbfoprovider'" -ErrorAction Stop
        if ($svc) { $info.service = [string]$svc.State }
        if (($svc -and $file) -or @($info.teams | Where-Object { $_.kind -eq 'lbfo' }).Count) {
            $info.provider = 'registered'
        } elseif ($svc -or $file -or $info.bindings -or (Test-Path 'HKLM:\SYSTEM\CurrentControlSet\Services\MsLbfoProvider')) {
            $info.provider = 'partial'
        } else { $info.provider = 'missing' }
    } catch {}
    return $info
}

function Test-LiteralName([string]$name) {
    return ($name.Length -ge 1 -and $name.Length -le 128 -and $name.Trim() -ceq $name -and
            $name -notmatch '[\x00-\x1F\x7F*?\[\]`]')
}
function Test-SameMembers($a,$b,$checkLinks=$false) {
    if (!$a.Count -or $a.Count -ne $b.Count) { return $false }
    foreach ($member in $a) {
        $match = @($b | Where-Object { $_.name -ceq $member.name -and $_.id -eq $member.id })
        if ($match.Count -ne 1 -or ($member.role -and $member.role -cne $match[0].role)) { return $false }
        if ($checkLinks -and ($member.status -cne $match[0].status -or [string]$member.up -cne [string]$match[0].up)) { return $false }
    }
    return $true
}
function Test-SameInterfaces($a,$b) {
    if (($null -eq $a) -ne ($null -eq $b) -or $a.Count -ne $b.Count) { return $false }
    foreach ($nic in $a) {
        $same = @($b | Where-Object {
            $_.name -ceq $nic.name -and $_.id -eq $nic.id -and $_.vlan -eq $nic.vlan -and
            $_.protected -eq $nic.protected -and $_.route -eq $nic.route
        })
        if ($same.Count -ne 1) { return $false }
    }
    return $true
}
function Get-ExactTeam($inventory,$name) {
    $same = @($inventory.teams | Where-Object { $_.kind -eq 'lbfo' -and $_.name -ceq $name })
    if ($same.Count -eq 1) { $same[0] }
}
function Set-AdapterTag($change,$before) {
    $stale='Adapter configuration changed. Refresh and review the adapter again.'
    if (!$before.admin -or !$before.set_vlan -or $before.lbfo -notin @('ready','missing') -or
        $before.switch -notin @('ready','missing') -or $change.members.Count -ne 1 -or $change.previous) { throw $stale }
    $nic=$change.members[0]
    if (!$nic.id -or $nic.claimed -or $null -eq $nic.vlan -or $change.name -cne $nic.name -or
        !(Test-LiteralName $nic.name)) { throw $stale }
    if ($change.action -ceq 'untag') {
        $tag=0
    } else {
        $tag=[int]$change.vlan
        if ($tag -lt 1 -or $tag -gt 4094) { throw 'Enter a VLAN ID from 1 through 4094.' }
    }
    $eligible=@($before.ethernet | Where-Object {
        $_.id -eq $nic.id -and $_.name -ceq $nic.name -and !$_.claimed -and
            $_.primary -eq $nic.primary -and $null -ne $_.vlan -and $_.vlan -eq $nic.vlan
    })
    if ($eligible.Count -ne 1 -or $tag -eq $nic.vlan) { throw $stale }
    $target=@(Get-NetAdapter -Physical -ErrorAction Stop | Where-Object {
        $_.InterfaceGuid -eq $nic.id -and $_.Name -ceq $nic.name -and
        $null -ne $_.VlanID -and $_.VlanID -eq $nic.vlan
    })
    if ($target.Count -ne 1) { throw $stale }
    $null=Set-NetAdapter -InputObject $target[0] -VlanID $tag -Confirm:$false -ErrorAction Stop
    for ($i=0; $i -lt 4; $i++) {
        Start-Sleep -Milliseconds 800
        $after=Get-Inventory
        $match=@($after.ethernet | Where-Object {
            $_.id -eq $nic.id -and $_.name -ceq $nic.name -and $null -ne $_.vlan -and $_.vlan -eq $tag
        })
        if ($match.Count -eq 1) { return $after }
    }
    throw 'Windows did not confirm this VLAN setting. Check the Ethernet driver and refresh before trying again.'
}
function Set-ReviewedTeam($change, $before) {
    if ($change.action -cin @('tag','untag')) { return Set-AdapterTag $change $before }
    $name = [string]$change.name
    $mode = [string]$change.mode
    $balance = [string]$change.balance
    if (!$before.admin -or $before.lbfo -ne 'ready') { throw 'LBFO requires administrator access and a working local provider.' }
    if (!(Test-LiteralName $name) -or $mode -cnotin @('SwitchIndependent','LACP','Static') -or
        $balance -cnotin @('Dynamic','TransportPorts','IPAddresses','MacAddresses','HyperVPort')) { throw 'Invalid LBFO request.' }
    $stale = 'The team or adapters changed. Refresh and review the selection again.'
    $operation = [string]$change.action
    $addingTag = $operation -ceq 'addvlan'
    $changingTag = $addingTag -or $operation -ceq 'detachvlan'
    if ($change.action -ceq 'create') {
        if ($before.provider -eq 'missing') { throw 'Install the LBFO provider on this computer before creating a team.' }
        if (!$before.create -or $null -eq $before.ethernet -or $change.members.Count -lt 1 -or $change.members.Count -gt 32) { throw $stale }
        if (@($before.teams | Where-Object { $_.name -eq $name }).Count -or @(Get-NetAdapter -ErrorAction Stop | Where-Object { $_.Name -eq $name }).Count) {
            throw 'A team or adapter already has this name.'
        }
        $aliases = @()
        $speeds = @()
        foreach ($chosen in $change.members) {
            $eligible = @($before.ethernet | Where-Object {
                $_.id -and $_.id -eq $chosen.id -and $_.name -ceq $chosen.name -and !$_.claimed -and $_.primary -eq $chosen.primary -and $_.vlan -eq $chosen.vlan
            })
            if ($eligible.Count -ne 1 -or $chosen.name -in $aliases -or !(Test-LiteralName $chosen.name)) { throw $stale }
            $aliases += $eligible[0].name
            if ($eligible[0].up -and $eligible[0].speed) { $speeds += $eligible[0].speed }
        }
        if (@($speeds | Sort-Object -Unique).Count -gt 1) { throw 'LBFO requires matching link speeds.' }
        $members = $change.members
        $null = New-NetLbfoTeam -Name $name -TeamMembers $aliases -TeamingMode $mode -LoadBalancingAlgorithm $balance -Confirm:$false -ErrorAction Stop
    } elseif ($operation -cin @('edit','remove','add','detach','standby','activate','addvlan','detachvlan')) {
        $team = Get-ExactTeam $before $name
        $old = $change.previous
        if (!$team -or $old.kind -cne 'lbfo' -or $name -cne $old.name -or $team.mode -cne $old.mode -or
            $team.balance -cne $old.balance -or $team.primary -ne $old.primary -or !(Test-SameMembers $old.members $team.members) -or
            !(Test-SameInterfaces $old.interfaces $team.interfaces)) { throw $stale }
        $current = @(Get-NetLbfoTeam -ErrorAction Stop | Where-Object { $_.Name -ceq $name })
        if ($current.Count -ne 1) { throw $stale }
        $members = @($old.members)
        if ($operation -cne 'edit') {
            $mode=$team.mode
            $balance=$team.balance
        }
        if ($changingTag) {
            $tag = [int]$change.vlan
            if ($tag -lt 1 -or $tag -gt 4094 -or !$team.interfaces.Count) { throw 'Use a tagged VLAN from 1 through 4094 on a team with readable interfaces.' }
            $nic = @($team.interfaces | Where-Object { $_.vlan -eq $tag })
            if ($addingTag) {
                if (!$before.add_vlan -or $nic.Count) { throw $stale }
                $null=Add-NetLbfoTeamNic -Team $name -VlanID $tag -Confirm:$false -ErrorAction Stop
            } else {
                if (!$before.detach_vlan -or $team.interfaces.Count -lt 2 -or $nic.Count -ne 1 -or
                    $nic[0].protected -or !$nic[0].id) { throw $stale }
                $target = @(Get-NetLbfoTeamNic -TeamOfTheTeamNic $current[0] -ErrorAction Stop | Where-Object {
                    $_.Name -ceq $nic[0].name -and $_.VlanID -eq $tag -and
                        [string]$_.Primary -in @('False','0') -and [string]$_.Default -in @('False','0')
                })
                if ($target.Count -ne 1) { throw $stale }
                $null=Remove-NetLbfoTeamNic -InputObject $target[0] -Confirm:$false -ErrorAction Stop
            }
        } elseif ($operation -ceq 'add') {
            if (!$before.add_member -or $members.Count -ge 32 -or $change.members.Count -ne 1) { throw $stale }
            $adapter=$change.members[0]
            $eligible=@($before.ethernet | Where-Object {
                $_.id -and $_.id -eq $adapter.id -and $_.name -ceq $adapter.name -and !$_.claimed -and $_.primary -eq $adapter.primary -and $_.vlan -eq $adapter.vlan
            })
            if ($eligible.Count -ne 1 -or !(Test-LiteralName $adapter.name) -or
                @($members | Where-Object { $_.id -eq $adapter.id -or $_.name -eq $adapter.name }).Count) { throw $stale }
            if (@(($members + $eligible) | Where-Object { $_.up -and $_.speed } | ForEach-Object { $_.speed } | Sort-Object -Unique).Count -gt 1) {
                throw 'Choose matching link speeds.'
            }
            $members+=@{id=$adapter.id; name=$adapter.name; role='Active'}
            $null=Add-NetLbfoTeamMember -Name $adapter.name -Team $name -AdministrativeMode Active -Confirm:$false -ErrorAction Stop
        } elseif ($operation -cin @('detach','standby','activate')) {
            $selection=@($team.members | Where-Object { $_.id -and $_.id -eq $change.id })
            if ($selection.Count -ne 1 -or !(Test-LiteralName $selection[0].name)) { throw $stale }
            $ports=@(Get-NetLbfoTeamMember -TeamOfTheMember $current[0] -ErrorAction Stop)
            $target=@($ports | Where-Object {
                $_.Name -ceq $selection[0].name -and [string]$_.AdministrativeMode -ceq $selection[0].role
            })
            if ($target.Count -ne 1) { throw $stale }
            $members=@($members | Where-Object { $_.id -ne $change.id })
            if ($operation -cne 'activate') {
                # Read both LBFO forwarding state and physical carrier again immediately before the write.
                $adapters = @(Get-NetAdapter -ErrorAction Stop)
                $live = @($ports | ForEach-Object { Get-Member $_.Name $_.OperationalStatus $_.AdministrativeMode })
                if ($old.status -cne [string]$current[0].Status -or !(Test-SameMembers $old.members $live $true)) { throw $stale }
                $remaining = @($live | Where-Object {
                    $_.id -and $_.id -ne $change.id -and $_.role -ceq 'Active' -and $_.status -ceq 'Active' -and $_.up -eq $true
                })
                if ([string]$current[0].Status -cnotin @('Up','Degraded','OK') -or !$remaining.Count) {
                    throw 'No other connected, operationally active adapter would remain. Restore another link first to avoid losing remote access.'
                }
            }
            if ($operation -ceq 'detach') {
                if (!$before.detach_member) { throw $stale }
                $null=Remove-NetLbfoTeamMember -InputObject $target[0] -Confirm:$false -ErrorAction Stop
            } else {
                if (!$before.set_role) { throw $stale }
                if ($operation -ceq 'standby') {
                    if ($selection[0].role -ne 'Active' -or @($members | Where-Object { $_.role -eq 'Standby' }).Count) { throw $stale }
                    $newRole='Standby'
                } else {
                    if ($selection[0].role -ne 'Standby') { throw $stale }
                    $newRole='Active'
                }
                $members+=@{name=$selection[0].name; id=$change.id; role=$newRole}
                $null=Set-NetLbfoTeamMember -InputObject $target[0] -AdministrativeMode $newRole -Confirm:$false -ErrorAction Stop
            }
        } elseif ($change.action -ceq 'edit' -and $before.edit) {
            $null = Set-NetLbfoTeam -InputObject $current[0] -TeamingMode $mode -LoadBalancingAlgorithm $balance -Confirm:$false -ErrorAction Stop
        } elseif ($change.action -ceq 'remove' -and $before.remove) {
            $null = Remove-NetLbfoTeam -InputObject $current[0] -Confirm:$false -ErrorAction Stop
        } else { throw 'The requested LBFO command is unavailable.' }
    } else { throw 'Unsupported team action.' }

    # Confirm the actual state. Never retry a network mutation.
    for ($i=0; $i -lt 3; $i++) {
        Start-Sleep -Milliseconds 550
        $after = Get-Inventory
        if ($after.lbfo -ne 'ready') { continue }
        $found = Get-ExactTeam $after $name
        if ($change.action -eq 'remove') {
            if (!$found) { return $after }
        } elseif ($found -and $found.mode -eq $mode -and $found.balance -eq $balance -and (Test-SameMembers $members $found.members)) {
            if ($changingTag) {
                if (!$found.interfaces.Count) { continue }
                $observed=@($found.interfaces | Where-Object { $_.vlan -eq $tag })
                if ($addingTag -and $observed.Count -ne 1) { continue }
                if (!$addingTag -and $observed.Count) { continue }
            }
            return $after
        }
    }
    throw 'Windows did not confirm the requested team configuration. Refresh before trying again.'
}

try {
    $req = ConvertFrom-Json -InputObject ([Console]::In.ReadToEnd())
    $snapshot = Get-Inventory
    if ($req.change) { $snapshot = Set-ReviewedTeam $req.change $snapshot }
    $result = @{inventory=$snapshot}
} catch {
    $result = @{error=$_.Exception.Message}
}
[Console]::WriteLine((ConvertTo-Json -InputObject $result -Depth 8 -Compress))

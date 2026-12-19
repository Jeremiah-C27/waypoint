#Requires -Version 5.1
# Offline UI Automation fixture. No desktop, vendor app, account or network needed.
$ErrorActionPreference = 'Stop'
$file = Join-Path $PSScriptRoot '../src/network/teleport/wifiman.ps1'
$tree = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path $file),[ref]$null,[ref]$null)
$load = @('Get-TeleportDocument','Get-TeleportView','Get-Options','Get-SiteRows','Read-SiteList','Wait-Selection','Get-Result','Invoke-Teleport')
foreach ($def in $tree.EndBlock.Statements) {
    if ($def -is [Management.Automation.Language.FunctionDefinitionAst] -and $def.Name -in $load) {
        . ([scriptblock]::Create($def.Extent.Text))
    }
}
if ($env:OS -eq 'Windows_NT') {
    Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
} else {
    Add-Type @'
namespace Windows.Automation {
    public class ElementNotAvailableException : System.Exception {}
    public enum ControlType { Button, Text, List, Group, Edit, Image, Document }
    public class ValuePattern { public static int ValueProperty; }
}
'@
}

function New-Node($type, $name, $kids=@()) {
    $node = [pscustomobject]@{
        Current = [pscustomobject]@{
            ControlType=[Windows.Automation.ControlType]::$type; Name=$name
            ClassName=''; IsEnabled=$true; IsOffscreen=$false; IsPassword=$false; BoundingRectangle=@{Left=0}
        }
        Children=$kids
    }
    return $node
}
function Get-Children($node, $type, [switch]$All) {
    foreach ($child in $node.Children) {
        if ($child.Current.IsPassword -or (!$All -and $child.Current.IsOffscreen)) { continue }
        if ($null -eq $type -or $type -eq $child.Current.ControlType) { $child }
    }
}
function Find-Visible($node, $type, [switch]$All) {
    foreach ($child in $node.Children) {
        if ($child.Current.IsPassword) { continue }
        if (($All -or !$child.Current.IsOffscreen) -and $type -eq $child.Current.ControlType) { $child }
        Find-Visible $child $type -All:$All
    }
}
function Invoke-Control($node) {
    if ($node -eq $arrow) {
        $selector.Children += $box
    } elseif ($node -eq $button) {
        $script:commands++
        if ($label.Current.Name -ceq 'Disconnected') {
            $label.Current.Name = 'Connected'
            $button.Current.Name = 'Disconnect'
        } else {
            $label.Current.Name = 'Disconnected'
            $button.Current.Name = 'Connect'
        }
    } elseif ($node.Current.ControlType -eq [Windows.Automation.ControlType]::Group) {
        if ($script:delaySelection) {
            $script:pendingName = $node.Children[1].Current.Name
            $script:remainingReads = 3
        } elseif (!$script:ignoreSelection) { $edit.Current.Name = $node.Children[1].Current.Name }
        $doc.SetFocus()
    } else { throw 'Unknown control' }
}
function New-Row($name) {
    New-Node Group '' @((New-Node Image ''),(New-Node Text $name))
}
function Assert-True($value,$reason) {
    if (!$value) { throw $reason }
}
function Assert-Blocked($expected) {
    $before = $commands
    try { Invoke-Teleport; throw 'Expected refusal' } catch {
        if ($_.Exception.Message -cne $expected) { throw }
    }
    Assert-True ($before -eq $commands) 'A rejected request invoked a VPN action.'
}

$commands = 0
$instance = '3-42'
$label = New-Node Text 'Disconnected'
$button = New-Node Button 'Connect'
$arrow = New-Node Button ''
$arrow.Current.BoundingRectangle.Left = 60
$arrow.Current.ClassName = 'icon-after__fixture'
$edit = New-Node Edit 'North'
$edit.Current.ClassName = 'selected-option'
$edit | Add-Member ScriptMethod GetCurrentPropertyValue {
    param($property)
    if ($script:remainingReads -gt 0) {
        $script:remainingReads--
        if ($script:remainingReads -eq 0) { $this.Current.Name = $script:pendingName }
    }
    $this.Current.Name
}
$selector = New-Node List '' @((New-Node Button ''),$edit,$arrow)
$root = New-Node Group '' @($label,$button,$selector)
$doc = New-Node Group ''
$doc | Add-Member ScriptMethod SetFocus { $selector.Children = @($selector.Children | Where-Object { $_ -ne $box }) }
$special = 'R&D * "1" $() [42]'
$box = New-Node List '' @((New-Row 'North'),(New-Row $special),(New-Node Button 'Add New'))
$req = @{ action='list' }
$snapshot = Invoke-Teleport
Assert-True ($snapshot.sites.Count -eq 2 -and $snapshot.sites[1] -ceq $special) 'Unexpected sites'
Assert-True ($snapshot.selected -ceq 'North' -and !$commands -and !(Get-Options $selector)) 'Loading sites changed selection or left the picker open'
$req = @{action='connect'; target=$special; previous=$snapshot}
$edit.Current.Name = 'Different'
Assert-Blocked 'changed'
$edit.Current.Name = 'North'
$instance = '4-42'
Assert-Blocked 'changed'
$instance = '3-42'
$box.Children[1].Children[1].Current.Name = 'New site'
Assert-Blocked 'changed'
$box.Children[1].Children[1].Current.Name = $special
$ignoreSelection = $true
Assert-Blocked 'selection'
$ignoreSelection = $false
$delaySelection = $true
$connected = Invoke-Teleport
$delaySelection = $false
Assert-True ($commands -eq 1 -and $connected.state -ceq 'connected' -and $connected.selected -ceq $special) 'Wrong site connected'
Assert-Blocked 'changed'
$req = @{action='disconnect'; target='North'; previous=$connected}
Assert-Blocked 'changed'
$req.target = $special
$off = Invoke-Teleport
Assert-True ($off.state -ceq 'disconnected' -and $commands -eq 2) 'Disconnect was not confirmed'
$box.Children += (New-Row $special)
$req = @{action='list'}
$req = @{action='connect'; target=$special; previous=(Invoke-Teleport)}
Assert-Blocked 'ambiguous'
$req = @{action='list'}
$selector.Children += $box
Assert-Blocked 'busy'
Assert-True ($null -ne (Get-Options $selector)) 'Pre-existing picker was closed'
$doc.SetFocus()
# WiFiman 1.3.3 can expose extra WebView groups between the app root,
# buttons and picker. Generated class names and document titles vary.
$arrow.Current.ClassName = 'generated'
$edit.Current.ClassName = ''
$selector.Children = @((New-Node Group '' @($edit, $arrow)))
$edit.Current.Name = 'North'
$box.Children = @('North','West','HQ','South','Remote','Storage' | ForEach-Object { New-Row $_ })
$box.Children[5].Current.IsOffscreen = $true
$box.Children[5].Children[1].Current.IsOffscreen = $true
$box.Children += (New-Node Button 'Add New')
$root = New-Node Group '' @((New-Node Text 'Teleport'),(New-Node Group '' @($button,$selector)))
$browser = New-Node Document 'Different window title' @($root)
$win = New-Node Group '' @((New-Node Document 'Welcome'), $browser)
$list = Invoke-Teleport
Assert-True ($list.sites.Count -eq 6 -and $list.sites[5] -ceq 'Storage' -and $list.selected -ceq 'North') 'Nested picker did not return all six consoles.'
Assert-True ($commands -eq 2 -and !(Get-Options $selector)) 'Reading a nested list changed the connection.'
Assert-True ((Get-TeleportDocument $win) -eq $browser) 'Expected the unique WebView containing Teleport.'
$win.Children += $browser
try { $null = Get-TeleportDocument $win; throw 'Accepted duplicate documents' } catch { if ($_.Exception.Message -ne 'document') { throw } }
$root.Children += (New-Node Button 'Connect')
Assert-Blocked 'controls'
$root.Children = @($root.Children[0], $root.Children[1])
$root.Children += (New-Node List '' @($edit, $arrow))
Assert-Blocked 'picker'
$root.Children = @($root.Children[0], $root.Children[1])
$box.Children[0].Children += New-Node Text 'Extra detail'
Assert-Blocked 'rows'
Assert-True (!(Get-Options $selector)) 'An unreadable picker stayed open.'
Write-Output 'WiFiman UI fixture passed. Verified six nested sites, stale and ambiguous requests, list closure, connect, disconnect and busy picker.'

# Run with PowerShell. Exercise the shipped functions without a browser or login.
$ErrorActionPreference = 'Stop'
$path = Join-Path $PSScriptRoot '../src/network/teleport/direct/networks.ps1'
$tokens = $null
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($path, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw $errors[0] }
foreach ($statement in $ast.EndBlock.Statements) {
    if ($statement -is [Management.Automation.Language.FunctionDefinitionAst]) {
        . ([scriptblock]::Create($statement.Extent.Text))
    }
}

$expected = 'https://unifi.ui.com/consoles/gw:9/network/default/settings/networks'
foreach ($url in @($expected, "$expected/?sort=1", $expected.Replace(':9','%3A9'))) {
    if (!(Test-NetworkPage $url $expected)) { throw 'valid page rejected' }
}
foreach ($url in @($expected.Replace('gw:9','gw:91'), $expected.Replace('default','other'),
    $expected.Replace('https','http'), $expected.Replace('ui.com','ui.com.example'),
    $expected.Replace('consoles','network-servers'), "$expected/other", "https://example.com/?$expected")) {
    if (Test-NetworkPage $url $expected) { throw 'wrong page accepted' }
}
function New-Cell([string]$name, [bool]$password=$false, [bool]$hidden=$false) {
    [pscustomobject]@{Current=@{Name=$name; IsPassword=$password; IsOffscreen=$hidden}}
}
$nodes = @((New-Cell 'Office 10.1.2.1/24'),(New-Cell '10.1.2.1/24'),
    (New-Cell '10.2.2.0/24' $true),(New-Cell '10.3.2.0/24' $false $true),
    (New-Cell '10.9.9.1'),(New-Cell 'Test 172.20.0.0/16'))
$fake = [pscustomobject]@{Current=@{IsOffscreen=$false}}
$fake | Add-Member -MemberType ScriptMethod -Name FindAll -Value { $nodes }
function Get-MatchingDocument($target) { if ($present) { $fake } }
function Get-PageUrl($doc) { $after }
# Replace the unavailable UIA enum on Linux. The extraction logic runs unchanged.
if (!$IsWindows -and $PSVersionTable.PSVersion.Major -ge 6) {
    Add-Type 'namespace Windows.Automation { public enum TreeScope { Descendants } }'
} else { Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes }
$present=$false
if ((Read-NetworkPage $expected).status -ne 'missing') { throw 'missing page' }
$present=$true
$after=$expected.Replace('default','other')
if ((Read-NetworkPage $expected).status -ne 'changed') { throw 'changed page' }
$after=$expected
$reply = Read-NetworkPage $expected
if ($reply.status -ne 'ok' -or ($reply.cells -join ',') -ne '10.1.2.1/24,172.20.0.0/16') { throw 'wrong cells' }
Write-Output 'Verified page identity, navigation rejection, missing page, hidden and password cells, duplicates and prefix extraction with synthetic documents.'
$after = $expected.Replace('settings/networks','devices')
function New-Row([string]$line) {
    $row = New-Cell $line
    $row | Add-Member -MemberType ScriptMethod -Name FindAll -Value { @() }
    $row
}
$nodes = @((New-Row 'USW Pro 48 PoE 10.15.2.9'), (New-Row 'UAP 10.15.2.11'), (New-Row 'USW Lite 10.1.0.1 10.1.0.2'),(New-Row 'USW-24'),(New-Row '10.1.0.4'))
$reply = Read-NetworkPage $after
if ($reply.status -ne 'ok' -or ($reply.cells -join ',') -ne 'USW Pro 48 PoE 10.15.2.9') { throw 'wrong devices' }
Write-Output 'Verified device rows exclude APs, multiple IPs, and unrelated neighboring cells.'
function New-TextCell([string]$text, [int]$y) {
    $cell = New-Cell $text
    $cell.Current.BoundingRectangle = @{Top=$y;Width=128;Height=16}
    $cell | Add-Member -MemberType ScriptMethod -Name FindAll -Value { @() }
    $cell
}
$nodes = @((New-TextCell 'USW Pro 48 PoE' 60), (New-TextCell '10.0.0.4' 62),
    (New-TextCell '10.0.0.5' 100), (New-TextCell 'USW-8' 120),
    (New-TextCell 'USW-24' 140),(New-TextCell '10.0.0.8' 140),(New-TextCell '10.0.0.9' 140),
    (New-TextCell 'U7 Pro' 170), (New-TextCell '10.0.0.10' 170))
$reply=Read-NetworkPage $after
if ($reply.status -ne 'ok' -or ($reply.cells -join ',') -ne 'USW Pro 48 PoE 10.0.0.4') { throw 'Unstructured device cells' }
$nodes[1].Current.IsOffscreen=$true
if ((Read-NetworkPage $after).status -ne 'empty') { throw 'invisible IP used' }
Write-Output 'Verified visual row fallback and rejection of ambiguous, adjacent or hidden addresses.'

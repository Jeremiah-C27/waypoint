# Read-only Windows accessibility. Only the selected Networks or Devices page is eligible.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::InputEncoding = [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

function Test-NetworkPage([string]$url, [string]$target) {
    # The browser may escape the colon in a UniFi host ID. Keep all other
    # characters literal, including the site reference and URL path.
    $path = ($url -split '[?#]',2)[0].TrimEnd('/') -replace '%3[aA]', ':'
    return [string]::Equals($path, $target, [StringComparison]::Ordinal)
}

function Get-Value($node) {
    $pattern = $null
    if ($node.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$pattern)) {
        return $pattern.Current.Value
    }
    return ''
}

function Get-PageUrl($doc) {
    $url = Get-Value $doc
    if ($url) { return $url }
    # Some Chromium accessibility providers expose the URL only on the browser
    # toolbar. Never accept a text field inside the web page or an edited URL.
    $win = $script:browser
    if (!$win) { return '' }
    $edits = $win.FindAll([Windows.Automation.TreeScope]::Descendants, $addressFilter)
    $walker = [Windows.Automation.TreeWalker]::RawViewWalker
    foreach ($edit in $edits) {
        if ($edit.Current.IsOffscreen -or $edit.Current.IsPassword -or $edit.Current.HasKeyboardFocus) { continue }
        $parent = $edit
        $toolbar = $false
        for ($i=0; $i -lt 24; $i++) {
            $parent = $walker.GetParent($parent)
            if (!$parent -or $parent.Current.ControlType -eq [Windows.Automation.ControlType]::Document) { break }
            if ($parent.Current.ControlType -eq [Windows.Automation.ControlType]::ToolBar) { $toolbar=$true }
            if ([Windows.Automation.Automation]::Compare($parent,$win)) {
                if ($toolbar) { return (Get-Value $edit) }
                break
            }
        }
    }
    return ''
}

function Get-MatchingDocument([string]$target) {
    $windows = [Windows.Automation.AutomationElement]::RootElement.FindAll(
        [Windows.Automation.TreeScope]::Children,
        [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ClassNameProperty,'Chrome_WidgetWin_1'))
    $match = $null
    $owner = $null
    foreach ($win in $windows) {
        if ($win.Current.IsOffscreen) { continue }
        $app = Get-Process -Id $win.Current.ProcessId -ErrorAction SilentlyContinue
        if ($app.ProcessName -notin @('chrome','msedge','brave')) { continue }
        $script:browser = $win
        # Browser titles can show just the customer or application name.
        # Select only the outer visible document. Do not descend into frames.
        try {
            $doc = $win.FindFirst([Windows.Automation.TreeScope]::Descendants,$documentFilter)
            if ($null -eq $doc) { continue }
            $url = Get-PageUrl $doc
        } catch { continue }
        if (!$url) {
            if ($win.Current.Name -match 'UniFi' -and $script:reason -eq 'missing') { $script:reason='url' }
            continue
        }
        if (!(Test-NetworkPage $url $target)) {
            if ($url -cmatch '^https://unifi\.ui\.com/') { $script:reason='wrong_page' }
            continue
        }
        if ($null -ne $match) { throw 'multiple' }
        $match = $doc
        $owner = $win
    }
    $script:browser = $owner
    return $match
}

function Get-SubnetCells($doc) {
    $nodes = $doc.FindAll([Windows.Automation.TreeScope]::Descendants,$cellFilter)
    if ($nodes.Count -gt 5000) { throw 'limit' }
    $found = [Collections.Generic.HashSet[string]]::new()
    foreach ($node in $nodes) {
        if ($node.Current.IsPassword -or $node.Current.IsOffscreen) { continue }
        $value = $node.Current.Name
        if (!$value -or $value.Length -gt 512) { continue }
        foreach ($part in ($value -split '[\s,;|()\[\]"]+')) {
            if ($part -cmatch '^[0-9]{1,3}(\.[0-9]{1,3}){3}/[0-9]{1,2}$' -and $found.Add($part)) {
                if ($found.Count -gt 512) { throw 'limit' }
                $part
            }
        }
    }
}

$deviceMac = '(?i)^(?:[a-f0-9]{12}|(?:[a-f0-9]{2}:){5}[a-f0-9]{2}|(?:[a-f0-9]{2}-){5}[a-f0-9]{2}|(?:[a-f0-9]{4}\.){2}[a-f0-9]{4})$'
function Get-SwitchLine([string]$line, [string[]]$columns) {
    if ($line.Length -gt 4096) { return }
    $line = $line -replace '[\u2010\u2011\u2013]', '-'
    $models = [regex]::Matches($line,'(?i)\b(USW(?:-[a-z0-9-]+|(?:\s+(?:Pro|Max|PoE|Enterprise|Lite|Ultra|Flex|Aggregation|Mini|HD|XG|8|16|24|48|24P|48P|2\.5G|10G)\b){0,5})|US-[a-z0-9-]+|US(?:8|16|24|48)[A-Z0-9]+|U7NHD|UniFi Switch|Dream (?:Machine|Router)|(?:UDM|UDR|UDW|UXG|UCG|USG|EFG|UX7|UAP|U6|U7|E7|ECS)(?:-[a-z0-9-]+|(?:\s+(?:Pro|Max|SE|Lite|Ultra|HD|LR|In-Wall|Plus|PoE|Enterprise|Wall|Outdoor|Mesh|Fiber|48|24|XG)\b){0,4}))\b')
    if (!$models.Count) { return }
    $ips = @($line -split '[\s,;|()\[\]"]+' | Where-Object { $_ -match '^[0-9]{1,3}(\.[0-9]{1,3}){3}$' } | Sort-Object -Unique)
    if ($ips.Count -ne 1) { return }
    $macs = @($line -split '[\s,;|()\[\]"]+' | Where-Object { $_ -match $deviceMac } | ForEach-Object { ($_ -replace '[:.-]','').ToUpperInvariant() } | Sort-Object -Unique)
    if ($macs.Count -gt 1) { return }
    $entry = "$($models[0].Value) $($ips[0])"
    if ($macs.Count) { return "$entry $($macs[0])" }
    # Only pass a name the selected site already supplied. Do not return
    # arbitrary browser text, client names, or other columns to the app.
    $names = @($columns | Where-Object { $_ -and $knownNames.Contains($_.Trim()) } | Sort-Object -Unique)
    if ($names.Count -eq 1) { return "$entry\t$($names[0].Trim())".Replace('\t', [string][char]9) }
    return $entry
}

function Get-SwitchCells($doc) {
    $rows = $doc.FindAll([Windows.Automation.TreeScope]::Descendants,$rowFilter)
    if ($rows.Count -gt 1500) { throw 'limit' }
    $seen = [Collections.Generic.HashSet[string]]::new()
    foreach ($row in $rows) {
        if ($row.Current.IsOffscreen -or $row.Current.IsPassword) { continue }
        $parts = @($row.Current.Name)
        foreach ($cell in $row.FindAll([Windows.Automation.TreeScope]::Descendants,$cellFilter)) {
            if (!$cell.Current.IsOffscreen -and !$cell.Current.IsPassword) { $parts += $cell.Current.Name }
        }
        $entry = Get-SwitchLine ($parts -join ' ') $parts
        if ($entry -and $seen.Add($entry)) { $entry }
    }
    if ($seen.Count) { return }
    # Some browser versions expose only text. Accept complete lines and
    # aligned cells sharing a single small visual row, never adjacent rows.
    $nodes = $doc.FindAll([Windows.Automation.TreeScope]::Descendants,$cellFilter)
    if ($nodes.Count -gt 5000) { throw 'limit' }
    $cells = foreach ($node in $nodes) {
        $cur = $node.Current
        if ($cur.IsPassword -or $cur.IsOffscreen -or !$cur.Name -or $cur.Name.Length -gt 512) { continue }
        $box = $cur.BoundingRectangle
        if (!$box -or $box.Height -le 0 -or $box.Height -gt 64 -or $box.Width -le 0) { continue }
        if ($knownNames.Contains($cur.Name.Trim()) -or $cur.Name -match $deviceMac -or $cur.Name -match '(?i)\b(USW|US-|US(?:8|16|24|48)[A-Z0-9]+|UniFi Switch|UDM|UDR|UDW|UXG|UCG|USG|EFG|UX7|UAP|U6|U7|E7|ECS|Dream Machine|Dream Router|\d{1,3}\.\d{1,3}\.)') {
            [pscustomobject]@{Y=$box.Top+$box.Height/2; Text=$cur.Name}
        }
    }
    foreach ($cell in $cells) {
        if ($cell.Text -notmatch '(?i)\b(USW|US-|US(?:8|16|24|48)[A-Z0-9]+|UniFi Switch|UDM|UDR|UDW|UXG|UCG|USG|EFG|UX7|UAP|U6|U7|E7|ECS|Dream Machine|Dream Router)') { continue }
        $aligned = @($cells | Where-Object { [Math]::Abs($_.Y-$cell.Y) -le 3 })
        if (@($aligned | Where-Object { $_.Text -match '(?i)\b(USW|US-|US(?:8|16|24|48)[A-Z0-9]+|UniFi Switch|UDM|UDR|UDW|UXG|UCG|USG|EFG|UX7|UAP|U6|U7|E7|ECS|Dream Machine|Dream Router)' }).Count -ne 1) { continue }
        $entry = Get-SwitchLine ($aligned.Text -join ' ') $aligned.Text
        if ($entry -and $seen.Add($entry)) { $entry }
    }
}

function Read-NetworkPage([string]$target) {
    if ($target -cnotmatch '^https://unifi\.ui\.com/(consoles|network-servers)/[A-Za-z0-9_.:-]+/network/[A-Za-z0-9_-]+/(settings/networks|devices)$') { throw 'target' }
    $script:reason='missing'
    $doc = Get-MatchingDocument $target
    if ($null -eq $doc) { return @{status=$script:reason} }
    if ($target.EndsWith('/devices')) {
        $cells = @(Get-SwitchCells $doc)
    } else {
        $cells = @(Get-SubnetCells $doc)
    }
    if ($doc.Current.IsOffscreen -or !(Test-NetworkPage (Get-PageUrl $doc) $target)) {
        return @{status='changed'}
    }
    if (!$cells.Count) { return @{status='empty'} }
    return @{status='ok'; cells=$cells}
}

try {
    $request = [Console]::In.ReadToEnd() | ConvertFrom-Json
    Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
    $control = [Windows.Automation.AutomationElement]::ControlTypeProperty
    $documentFilter = [Windows.Automation.PropertyCondition]::new($control,[Windows.Automation.ControlType]::Document)
    $visible = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::IsOffscreenProperty,$false)
    $documentFilter = [Windows.Automation.AndCondition]::new($documentFilter,$visible)
    $barNames = [Windows.Automation.Condition[]]@(
        foreach ($name in @('Address and search bar','Address bar','Search or enter web address')) {
            [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty,$name)
        }
    )
    $addressFilter = [Windows.Automation.AndCondition]::new(
        [Windows.Automation.PropertyCondition]::new($control,[Windows.Automation.ControlType]::Edit),
        [Windows.Automation.OrCondition]::new($barNames))
    $cellFilter = [Windows.Automation.OrCondition]::new(
        [Windows.Automation.PropertyCondition]::new($control,[Windows.Automation.ControlType]::Text),
        [Windows.Automation.PropertyCondition]::new($control,[Windows.Automation.ControlType]::DataItem))
    if ($request.target.EndsWith('/devices')) {
        $knownNames = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
        foreach ($name in $request.names) {
            if ($name -and $name.Length -le 256 -and $name -notmatch '[,|\x00-\x1f]') { [void]$knownNames.Add($name.Trim()) }
        }
        $filters = @(
            [Windows.Automation.PropertyCondition]::new($control,[Windows.Automation.ControlType]::DataItem)
            [Windows.Automation.PropertyCondition]::new($control,[Windows.Automation.ControlType]::ListItem)
            [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::LocalizedControlTypeProperty,'row')
        )
        $role = [Windows.Automation.AutomationProperty]::LookupById(30101)
        if ($null -ne $role) { $filters += [Windows.Automation.PropertyCondition]::new($role,'row') }
        $rowFilter = [Windows.Automation.OrCondition]::new([Windows.Automation.Condition[]]$filters)
    }
    $response = Read-NetworkPage $request.target
} catch {
    $errorCode = switch ($_.Exception.Message) {
        'multiple' { 'multiple' }
        'limit' { 'limit' }
        default { 'unavailable' }
    }
    $response = @{status=$errorCode}
}
[Console]::WriteLine((ConvertTo-Json -InputObject $response -Depth 3 -Compress))

# WiFiman Desktop 1.3.3. Only the Teleport view of the requested executable
# is eligible. UI labels from the app are data, never commands or patterns.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::InputEncoding = [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

function Get-Children($node, $type, [switch]$All) {
    $e = $walker.GetFirstChild($node)
    while ($null -ne $e) {
        if (-not $e.Current.IsPassword -and ($All -or (-not $e.Current.IsOffscreen -and -not $e.Current.BoundingRectangle.IsEmpty)) -and
            (!$type -or $e.Current.ControlType -eq $type)) { $e }
        $e = $walker.GetNextSibling($e)
    }
}

function Find-Visible($node, $type, [switch]$All) {
    $filter = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty,$type)
    $node.FindAll([Windows.Automation.TreeScope]::Descendants,$filter) |
        Where-Object { !$_.Current.IsPassword -and ($All -or (!$_.Current.IsOffscreen -and !$_.Current.BoundingRectangle.IsEmpty)) }
}

function Get-TeleportDocument($window) {
    $docs = @(foreach ($web in @(Find-Visible $window ([Windows.Automation.ControlType]::Document))) {
        $tabs = @(Find-Visible $web ([Windows.Automation.ControlType]::Text) | Where-Object { $_.Current.Name -ceq 'Teleport' })
        if ($tabs.Count -eq 1) { $web }
    })
    if ($docs.Count -ne 1) { throw 'document' }
    $docs[0]
}

function Invoke-Control($node) {
    if ($null -eq $node -or !$node.Current.IsEnabled -or $node.Current.IsPassword) { throw 'busy' }
    if ($node.Current.IsOffscreen) {
        $node.GetCurrentPattern([Windows.Automation.ScrollItemPattern]::Pattern).ScrollIntoView()
        Start-Sleep -Milliseconds 100
    }
    if ($node.Current.IsOffscreen -or $node.Current.BoundingRectangle.IsEmpty) { throw 'controls' }
    $node.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
}

function Get-TeleportView {
    $labels = @(Find-Visible $root ([Windows.Automation.ControlType]::Text))
    $actions = @(Find-Visible $root ([Windows.Automation.ControlType]::Button) |
            Where-Object { $_.Current.Name -cin @('Connect','Disconnect') })
    if ($actions.Count -gt 1) { throw 'controls' }
    $changing = @($labels | Where-Object { $_.Current.Name -cmatch '^(Connecting|Disconnecting)(\.{3}|\u2026)?$' }).Count -gt 0
    $state = 'changing'
    if (!$changing -and $actions.Count -eq 1 -and $actions[0].Current.IsEnabled) {
        if ($actions[0].Current.Name -ceq 'Connect' -and @($labels | Where-Object { $_.Current.Name -ceq 'Connected' }).Count -eq 0) {
            $state = 'disconnected'
        }
        if ($actions[0].Current.Name -ceq 'Disconnect' -and @($labels | Where-Object { $_.Current.Name -ceq 'Disconnected' }).Count -eq 0) {
            $state = 'connected'
        }
    }
    if ($actions.Count -eq 0 -and !$changing) { throw 'setup' }
    $selected = $null
    $selector = $null
    $toggle = $null
    # WebView2 can insert wrapper groups. Identify the picker by the edit
    # field and right-hand arrow, never by generated CSS classes.
    foreach ($list in @(Find-Visible $root ([Windows.Automation.ControlType]::List))) {
        $fields = @(Find-Visible $list ([Windows.Automation.ControlType]::Edit))
        if ($fields.Count -eq 0) { continue }
        if ($selector -or $fields.Count -ne 1) { throw 'picker' }
        $selector = $list
        $field = $fields[0]
        $arrows = @(Find-Visible $list ([Windows.Automation.ControlType]::Button) |
                Where-Object { $_.Current.Name -cin @('', 'Open', 'Expand', 'Show options', 'Show sites', 'Open menu') -and
                    $_.Current.BoundingRectangle.Left -gt $field.Current.BoundingRectangle.Left })
        $value = $field.GetCurrentPropertyValue([Windows.Automation.ValuePattern]::ValueProperty)
        if ($value -is [string] -and ![string]::IsNullOrWhiteSpace($value)) { $selected = $value }
        if ($arrows.Count -eq 1) { $toggle = $arrows[0] }
    }
    # Some versions replace the picker with a plain site label while connected.
    if ($state -eq 'connected' -and !$selected -and $req.previous.instance -ceq $instance) {
        $visible = @($labels | Where-Object { $_.Current.Name -cin $req.previous.sites -and $_.Current.Name -cne 'Connected' })
        if ($visible.Count -eq 1) { $selected = $visible[0].Current.Name }
    }
    [pscustomobject]@{state=$state; selected=$selected; selector=$selector; toggle=$toggle; button=$actions[0]}
}

function Get-Options($selector) {
    if ($null -eq $selector) { return }
    $boxes = @(Find-Visible $selector ([Windows.Automation.ControlType]::List))
    if ($boxes.Count -gt 1) { throw 'picker' }
    if ($boxes.Count -eq 1) { $boxes[0] }
}

function Get-SiteRows($box) {
    # Read all child rows, including the ones outside the scroll viewport.
    # The separate Add New button must never be treated as a console.
    foreach ($item in @(Get-Children $box $null -All)) {
        if ($item.Current.ControlType -eq [Windows.Automation.ControlType]::Button -and $item.Current.Name -ceq 'Add New') { continue }
        if ($item.Current.ControlType -ne [Windows.Automation.ControlType]::Group) { throw 'rows' }
        $labels = @(Find-Visible $item ([Windows.Automation.ControlType]::Text) -All)
        $icons = @(Find-Visible $item ([Windows.Automation.ControlType]::Image) -All)
        if ($labels.Count -ne 1 -or $icons.Count -lt 1 -or [string]::IsNullOrWhiteSpace($labels[0].Current.Name)) { throw 'rows' }
        [pscustomobject]@{name=$labels[0].Current.Name; node=$item}
    }
}

function Read-SiteList($view) {
    $selecting = $false
    if (!$view.toggle -or !$view.toggle.Current.IsEnabled) { throw 'picker' }
    if (Get-Options $view.selector) { throw 'busy' }
    try {
        Invoke-Control $view.toggle
        for ($i=0; $i -lt 18; $i++) {
            Start-Sleep -Milliseconds 100
            $box = Get-Options $view.selector
            if ($box) { break }
        }
        if (!$box) { throw 'picker' }
        Start-Sleep -Milliseconds 170
        $rows = @(Get-SiteRows $box)
        $names = @($rows | ForEach-Object { $_.name })
        if ($req.action -ceq 'connect') {
            if ($names.Count -ne $req.previous.sites.Count) { throw 'changed' }
            for ($j=0; $j -lt $names.Count; $j++) {
                if (![string]::Equals($names[$j],$req.previous.sites[$j],[StringComparison]::Ordinal)) { throw 'changed' }
            }
            $match = @($rows | Where-Object { [string]::Equals($_.name,$req.target,[StringComparison]::Ordinal) })
            if ($match.Count -ne 1) { throw 'ambiguous' }
            if (![string]::Equals($view.selected,$req.target,[StringComparison]::Ordinal)) {
                $openView = Get-TeleportView
                if ($openView.state -eq 'connected' -or ($openView.selected -and
                    ![string]::Equals($view.selected,$openView.selected,[StringComparison]::Ordinal))) { throw 'changed' }
                Invoke-Control $match[0].node
                $selecting = $true
                # The WebView may destroy the old picker during selection.
                # Let the live view close and settle before inspecting it.
                return
            }
        }
        $names
    } finally {
        if (!$selecting -and (Get-Options $view.selector)) {
            $doc.SetFocus()
            Start-Sleep -Milliseconds 280
        }
    }
}

function Wait-Selection($before) {
    # Invoking a row can return before the WebView has applied its value.
    # Never repeat the selection or invoke Connect while waiting.
    $end = [DateTime]::UtcNow.AddSeconds(3)
    $dismissed = $false
    do {
        Start-Sleep -Milliseconds 100
        try {
            $current = Get-TeleportView
            $open = Get-Options $current.selector
        } catch [Windows.Automation.ElementNotAvailableException] { continue }
        if ($current.state -eq 'connected') { throw 'changed' }
        if ($current.selected -and
            ![string]::Equals($current.selected,$before.selected,[StringComparison]::Ordinal) -and
            ![string]::Equals($current.selected,$req.target,[StringComparison]::Ordinal)) { throw 'changed' }
        if ($open -and !$dismissed) {
            $doc.SetFocus()
            $dismissed = $true
        } elseif (!$open -and $current.state -eq 'disconnected' -and
            [string]::Equals($current.selected,$req.target,[StringComparison]::Ordinal)) {
            return
        }
    } while ([DateTime]::UtcNow -lt $end)
    throw 'selection'
}

function Get-Result($view, $sites) {
    [ordered]@{instance=$instance; state=$view.state; selected=$view.selected; sites=$sites}
}

function Invoke-Teleport {
    $view = Get-TeleportView
    if ($req.action -ceq 'status') { return Get-Result $view $null }
    if ($req.action -ceq 'list') {
        if ($view.state -ne 'disconnected') { return Get-Result $view $null }
        $sites = @(Read-SiteList $view)
        $now = Get-TeleportView
        if ($now.state -cne $view.state -or $now.selected -cne $view.selected -or (Get-Options $now.selector)) { throw 'changed' }
        return Get-Result $now $sites
    }
    if ($req.action -cnotin @('connect','disconnect') -or $instance -cne $req.previous.instance -or
        [string]::IsNullOrWhiteSpace($req.target) -or $view.state -cne $req.previous.state -or
        ![string]::Equals($view.selected,$req.previous.selected,[StringComparison]::Ordinal)) { throw 'changed' }
    if ($req.action -ceq 'connect') {
        if ($view.state -cne 'disconnected') { throw 'changed' }
        $null = Read-SiteList $view
        Wait-Selection $view
        $wanted = 'connected'
    } else {
        if ($view.state -cne 'connected') { throw 'changed' }
        $wanted = 'disconnected'
    }
    # Re-read the exact target and button immediately before the only VPN action.
    $now = Get-TeleportView
    if ($now.state -cne $view.state -or (Get-Options $now.selector) -or
        ![string]::Equals($now.selected,$req.target,[StringComparison]::Ordinal)) { throw 'changed' }
    $script:submitted = $true
    Invoke-Control $now.button
    $end = [DateTime]::UtcNow.AddSeconds(17)
    while ([DateTime]::UtcNow -lt $end) {
        Start-Sleep -Milliseconds 350
        try { $after = Get-TeleportView } catch { continue }
        if ($after.state -ceq $wanted -and ($wanted -eq 'disconnected' -or $after.selected -ceq $req.target)) {
            return Get-Result $after $null
        }
    }
    throw 'unconfirmed'
}

$submitted = $false
try {
    $req = ConvertFrom-Json -InputObject ([Console]::In.ReadToEnd())
    Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
    $name = [IO.Path]::GetFileNameWithoutExtension($req.path)
    if ($name -notin @('wifiman-desktop','WiFiman Desktop','WiFiman')) { throw 'controls' }
    $apps = @(Get-Process -Name $name -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -eq $req.path -and $_.MainWindowHandle -ne [IntPtr]::Zero })
    if ($apps.Count -ne 1) { throw 'closed' }
    $app = $apps[0]
    $instance = '{0}-{1}' -f $app.Id,$app.StartTime.ToUniversalTime().Ticks
    $win = [Windows.Automation.AutomationElement]::FromHandle($app.MainWindowHandle)
    if ($win.Current.ProcessId -ne $app.Id) { throw 'controls' }
    if ($win.GetCurrentPropertyValue([Windows.Automation.WindowPattern]::WindowVisualStateProperty) -eq [Windows.Automation.WindowVisualState]::Minimized) {
        if ($req.action -cne 'list') { throw 'closed' }
        $win.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).SetWindowVisualState([Windows.Automation.WindowVisualState]::Normal)
        Start-Sleep -Milliseconds 350
    }
    $walker = [Windows.Automation.TreeWalker]::ControlViewWalker
    $doc = Get-TeleportDocument $win
    $roots = @(Find-Visible $doc ([Windows.Automation.ControlType]::Group) | Where-Object { $_.Current.AutomationId -ceq 'root' })
    if ($roots.Count -gt 1) { throw 'document' }
    $root = $doc
    if ($roots.Count -eq 1) { $root = $roots[0] }
    if ($req.action -ceq 'list') {
        $tabs = @(Find-Visible $root ([Windows.Automation.ControlType]::Text) | Where-Object { $_.Current.Name -ceq 'Teleport' })
        if ($tabs.Count -ne 1) { throw 'setup' }
        $buttons = @(Find-Visible $root ([Windows.Automation.ControlType]::Button) | Where-Object { $_.Current.Name -cin @('Connect','Disconnect') })
        if ($buttons.Count -eq 0) {
            $tab = $walker.GetParent($tabs[0])
            if ($tab.Current.ControlType -ne [Windows.Automation.ControlType]::Group) { throw 'controls' }
            Invoke-Control $tab
            Start-Sleep -Milliseconds 450
        }
    }
    $reply = Invoke-Teleport
} catch {
    $code = $_.Exception.Message
    if ($submitted) { $code = 'unconfirmed' }
    if ($code -notin @('closed','setup','controls','document','picker','rows','busy','ambiguous','changed','selection','unconfirmed')) { $code = 'controls' }
    $reply = @{error=$code}
}
[Console]::WriteLine((ConvertTo-Json -InputObject $reply -Compress -Depth 5))

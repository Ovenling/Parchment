# Run in a fresh Windows account. This really installs and removes Parchment.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Installer,
    [Parameter(Mandatory)][string]$Version,
    [switch]$CheckGui
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (![Environment]::Is64BitProcess -or $env:OS -ne 'Windows_NT') {
    throw 'Use 64-bit PowerShell on Windows.'
}

$Installer = (Resolve-Path -LiteralPath $Installer).ProviderPath
$local = [Environment]::GetFolderPath('LocalApplicationData')
$install = Join-Path $local 'Programs\Parchment'
$editor = Join-Path $install 'parchment.exe'
$helper = Join-Path $install 'parchmentd.exe'
$uninstall = Join-Path $install 'Uninstall.exe'
$menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'Parchment'
$desktop = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'Parchment.lnk'
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Ovenling.Parchment'
$appId = 'HKCU:\Software\Classes\AppUserModelId\ing.ovenl.parchment'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$sync = 'Ovenling.Parchment.Sync'
$data = Join-Path $local 'ing.ovenl.parchment'
$roaming = [Environment]::GetFolderPath('ApplicationData')
$config = Join-Path $roaming 'ing.ovenl.parchment'
$settings = Join-Path $config 'config.toml'
$guard = Join-Path $data 'sync\daemon.lock'

function Get-SyncCommand {
    if (Test-Path -LiteralPath $run) { (Get-Item -LiteralPath $run).GetValue($sync) }
}

function Get-SyncProcess {
    Get-Process -Name parchmentd -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -eq $helper }
}

function Wait-Until([scriptblock]$Condition, [string]$Failure) {
    $limit = [DateTime]::UtcNow.AddSeconds(40)
    do {
        if (& $Condition) { return }
        Start-Sleep -Milliseconds 250
    } while ([DateTime]::UtcNow -lt $limit)
    throw $Failure
}

function Start-Binary([string]$File, [string]$Arguments) {
    $info = [Diagnostics.ProcessStartInfo]::new($File, $Arguments)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = Split-Path -Parent $File
    [Diagnostics.Process]::Start($info)
}

function Invoke-Binary([string]$File, [string]$Arguments, [int]$Expected = 0) {
    # Wait for setup itself. Waiting for its descendants would include parchmentd.
    $proc = Start-Binary $File $Arguments
    if (!$proc.WaitForExit(90000)) { throw "Timed out running $File $Arguments" }
    if ($proc.ExitCode -ne $Expected) {
        throw "$File $Arguments exited with $($proc.ExitCode), expected $Expected."
    }
}

function Test-BinaryVersion([string]$File) {
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($File)
    $fixed = "$($info.FileMajorPart).$($info.FileMinorPart).$($info.FileBuildPart).$($info.FilePrivatePart)"
    if ($info.FileVersion -cne $Version -or $info.ProductVersion -cne $Version -or
        $fixed -ne "$Version.0" -or $info.ProductName -cne 'Parchment') {
        throw "Unexpected version metadata in $File ($fixed, $($info.ProductVersion))."
    }
}

function Test-Installation {
    Test-BinaryVersion $editor
    Test-BinaryVersion $helper
    $registration = Get-ItemProperty -LiteralPath $entry
    if ($registration.InstallLocation -ne $install -or $registration.DisplayVersion -ne $Version -or
        $registration.QuietUninstallString -ne ('"' + $uninstall + '" /S')) {
        throw 'Incorrect per-user installation registration.'
    }
    $icon = Join-Path $install 'icon.png'
    if ((Get-ItemProperty -LiteralPath $appId).IconUri -ne $icon) { throw 'Wrong registered icon.' }
    foreach ($file in @($icon, $uninstall, (Join-Path $install 'LICENSE'))) {
        if ((Get-Item -LiteralPath $file).Length -eq 0) { throw "Empty file $file" }
    }
    $shell = New-Object -ComObject WScript.Shell
    foreach ($name in @('Parchment', 'Quick capture')) {
        $link = $shell.CreateShortcut((Join-Path $menu "$name.lnk"))
        $expected = if ($name -eq 'Parchment') { '' } else { '--capture' }
        if ($link.TargetPath -ne $editor -or $link.Arguments -ne $expected) {
            throw "Wrong Start menu shortcut for $name."
        }
    }
    if ($shell.CreateShortcut($desktop).TargetPath -ne $editor) { throw 'Invalid desktop shortcut.' }
    if (Get-Service -Name 'parchment*' -ErrorAction SilentlyContinue) {
        throw 'Background sync must stay in the user session.'
    }
}

function Test-LoginSync {
    if ((Get-SyncCommand) -ne ('"' + $helper + '"')) { throw 'Missing login command.' }
    Wait-Until { (Test-Path -LiteralPath $guard) -and @(Get-SyncProcess).Count -eq 1 } 'Sync did not start.'
    $process = Get-SyncProcess
    if ($process.SessionId -ne (Get-Process -Id $PID).SessionId) { throw 'Wrong sync session.' }
    Invoke-Binary $helper ''
    if ($process.HasExited -or @(Get-SyncProcess).Count -ne 1) { throw 'Duplicate sync process.' }
}

function Test-Editor([string]$Workspace) {
    $open = '--workspace "' + $Workspace + '"'
    $window = Start-Binary $editor ("--capture " + $open)
    try {
        Wait-Until {
            $window.Refresh()
            if ($window.HasExited) { throw 'Quick capture exited unexpectedly.' }
            $window.MainWindowTitle -like 'Quick capture*Parchment' -and $window.Responding
        } 'No responsive Quick capture window.'
        Write-Host 'Quick capture opened.'
        # Setup must refuse to overwrite a running editor.
        Invoke-Binary $Installer '/S' 2
        Invoke-Binary $editor $open
        Wait-Until {
            $window.Refresh()
            $window.MainWindowTitle -eq 'Parchment' -and $window.Responding
        } 'The editor did not take over the Quick capture window.'
        if ((Get-Item -LiteralPath $Workspace).Length -eq 0) { throw 'Empty workspace.' }
        Write-Host 'Editor opened the same workspace in the original process.'
    } finally {
        if (!$window.HasExited) {
            [void]$window.CloseMainWindow()
            if (!$window.WaitForExit(15000)) { throw 'The test editor did not close.' }
        }
    }
}

Test-BinaryVersion $Installer
# Never upgrade or remove an existing user's copy, shortcuts, or data.
foreach ($path in @($install, $menu, $desktop, $entry, $appId, $data, $config)) {
    if (Test-Path -LiteralPath $path) { throw "Use a clean test account. Found $path" }
}
if ($env:LOCALAPPDATA -ne $local -or $env:APPDATA -ne $roaming -or (Get-SyncCommand)) { throw 'Use a fresh Windows user profile.' }
try {
    New-Item -ItemType Directory -Path $config | Out-Null
    Set-Content -LiteralPath $settings -Value "[preferences.appearance]`nzoom = 110" -Encoding ascii
    $configHash = (Get-FileHash -LiteralPath $settings).Hash
    Invoke-Binary $Installer '/S'
    Test-Installation
    Invoke-Binary $editor '--help'
    Invoke-Binary $helper '--help'
    Test-LoginSync
    Write-Host 'Setup, shortcuts, executable metadata and session sync passed.'

    $marker = Join-Path $data 'installer-check.txt'
    Set-Content -LiteralPath $marker -Value 'Keep user data' -Encoding ascii
    if ($CheckGui) {
        $workspace = Join-Path $data 'Test notebook.sqlite3'
        Test-Editor $workspace
        if (!(Test-Path -LiteralPath (Join-Path $data 'workspaces'))) { throw 'Missing local workspace catalog.' }
        $hash = (Get-FileHash -LiteralPath $workspace).Hash
    }

    # Reinstall while the helper is live, then verify startup recovery.
    $previous = Get-SyncProcess
    Invoke-Binary $Installer '/S'
    Test-Installation
    Test-LoginSync
    if (!$previous.HasExited) { throw 'Upgrade left the old daemon running.' }
    Invoke-Binary $helper '--stop'
    Invoke-Binary $helper '--stop'
    Wait-Until { !(Get-SyncProcess) } 'Sync did not stop.'
    Remove-ItemProperty -LiteralPath $run -Name $sync
    Invoke-Binary $Installer '/S'
    Test-Installation
    Test-LoginSync
    Write-Host 'Reinstallation and sync startup recovery passed.'
    $daemon = Get-SyncProcess
    Invoke-Binary $uninstall '/S'
    Wait-Until {
        $daemon.HasExited -and !(Test-Path -LiteralPath $install) -and !(Test-Path -LiteralPath $entry)
    } 'Uninstaller did not finish.'
    foreach ($path in @($menu, $appId, $desktop)) {
        if (Test-Path -LiteralPath $path) { throw "Uninstaller left $path" }
    }
    if ((Get-SyncCommand) -or (Get-SyncProcess)) { throw 'Uninstaller left sync enabled.' }
    if ((Get-Content -LiteralPath $marker) -ne 'Keep user data') { throw 'User data changed.' }
    if ($CheckGui -and (Get-FileHash -LiteralPath $workspace).Hash -ne $hash) {
        throw 'Workspace changed on removal.'
    }
    if ((Get-FileHash -LiteralPath $settings).Hash -ne $configHash) { throw 'Roaming preferences changed.' }
    Write-Host "Parchment $Version uninstalled. User data and preferences preserved."
} finally {
    if (Test-Path -LiteralPath $uninstall) { Invoke-Binary $uninstall '/S' }
}

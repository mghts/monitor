# Installs monitor-agent for the current Windows login.
param(
    [Parameter(Mandatory)][string]$Server,
    [Parameter(Mandatory)][ValidatePattern('\A[a-zA-Z0-9_-]+\z')][string]$Token,
    [ValidateRange(1, 3600)][int]$Interval = 1
)

$ErrorActionPreference = 'Stop'
$Server = $Server.TrimEnd('/')
if ($Server -notmatch '\A(?:https://[a-z0-9.-]+(?::[0-9]+)?|http://(?:127\.0\.0\.1|\[::1\]|localhost)(?::[0-9]+)?)\z') {
    throw 'Use an HTTPS Hub address (HTTP is allowed only on loopback).'
}
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT -or -not [Environment]::Is64BitOperatingSystem) {
    throw 'This installer requires 64-bit Windows.'
}
$processor = Get-CimInstance Win32_Processor | Select-Object -First 1
$target = switch ($processor.Architecture) {
    9 { 'x86_64-pc-windows-msvc' }
    12 { 'aarch64-pc-windows-msvc' }
    default { throw 'Unsupported Windows architecture.' }
}

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$taskName = "Monitor Agent-$($identity.User.Value)"
$root = Join-Path $env:LOCALAPPDATA 'Monitor Agent'
$binary = Join-Path $root 'monitor-agent.exe'
$config = Join-Path $root 'config.json'
$null = New-Item -ItemType Directory -Path $root -Force
$lock = [IO.File]::Open((Join-Path $root 'install.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
$id = [Guid]::NewGuid().ToString('N')
$candidate = Join-Path $root ".agent-$id.exe"
$settingsFile = Join-Path $root ".config-$id.json"

function Install-File($Source, $Destination, $Existing) {
    if ($Existing) {
        [IO.File]::Replace($Source, $Destination, "$Destination.previous", $true)
    } else {
        [IO.File]::Move($Source, $Destination)
    }
}

function Restore-File($Destination, $Existing) {
    if ($Existing) {
        [IO.File]::Copy("$Destination.previous", $Destination, $true)
    } else {
        Remove-Item -LiteralPath $Destination
    }
}

try {
    $hadBinary = Test-Path -LiteralPath $binary -PathType Leaf
    $hadConfig = Test-Path -LiteralPath $config -PathType Leaf
    if ($hadConfig -and -not $PSBoundParameters.ContainsKey('Interval')) {
        $Interval = [int](Get-Content -LiteralPath $config -Raw | ConvertFrom-Json).Interval
        if ($Interval -lt 1 -or $Interval -gt 3600) { throw 'The saved interval must be between 1 and 3600.' }
    }

    for ($attempt = 1; $attempt -le 3; $attempt++) {
        try {
            $response = Invoke-WebRequest -UseBasicParsing -MaximumRedirection 0 -TimeoutSec 120 -Uri "$Server/agent/$target"
            break
        } catch {
            $httpResponse = $_.Exception.PSObject.Properties['Response']
            $status = if ($httpResponse -and $httpResponse.Value) { [int]$httpResponse.Value.StatusCode } else { 0 }
            if ($attempt -eq 3 -or ($status -ge 400 -and $status -lt 500 -and $status -notin 408, 429)) { throw }
            Start-Sleep -Seconds $attempt
        }
    }
    $expected = [string](@($response.Headers['X-Checksum-Sha256'])[0])
    if ($expected -notmatch '\A[0-9a-f]{64}\z') { throw 'The Hub did not return a SHA-256 checksum.' }
    $file = [IO.File]::Create($candidate)
    try {
        $response.RawContentStream.Position = 0
        $response.RawContentStream.CopyTo($file)
    } finally {
        $file.Dispose()
    }
    if ((Get-FileHash -LiteralPath $candidate -Algorithm SHA256).Hash -ne $expected) {
        throw 'The Agent download failed its SHA-256 check.'
    }
    $version = & $candidate --version
    if ($LASTEXITCODE -ne 0 -or -not $version) { throw 'The downloaded Agent cannot run on this computer.' }
    $capability = try { & $candidate --managed-upgrade-capability 2>$null } catch { $null }
    $managed = ($LASTEXITCODE -eq 0 -and $capability -eq 'desktop-supervisor-v1')
    @{ Server = $Server; Token = $Token; Interval = $Interval; ManagedUpgrades = $managed } |
        ConvertTo-Json -Compress | Set-Content -LiteralPath $settingsFile -Encoding UTF8

    # Keep credentials in the current user's local profile.
    # The task action and the Agent command line carry no token.
    $runner = @'
$ErrorActionPreference = 'Stop'
$root = Join-Path $env:LOCALAPPDATA 'Monitor Agent'
$config = Get-Content -LiteralPath (Join-Path $root 'config.json') -Raw | ConvertFrom-Json
$env:MONITOR_SERVER = [string]$config.Server
$env:MONITOR_TOKEN = [string]$config.Token
$ErrorActionPreference = 'Continue'
$agentArguments = @()
if ($config.ManagedUpgrades) { $agentArguments += '--supervise-agent-updates' }
$agentArguments += @('--interval', [string]$config.Interval)
& (Join-Path $root 'monitor-agent.exe') @agentArguments *>> (Join-Path $root 'agent.log')
exit $LASTEXITCODE
'@
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($runner))
    $powershell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $task = Get-ScheduledTask -TaskName $taskName -TaskPath '\' -ErrorAction SilentlyContinue
    $activeStates = @('Queued', 'Running')
    $wasActive = $null -ne $task -and $task.State -in $activeStates
    $restartPrevious = $wasActive
    $binaryChanged = $false
    $configChanged = $false
    $createdTask = $false
    $actionChanged = $false
    try {
        if ($wasActive) {
            Stop-ScheduledTask -TaskName $taskName -TaskPath '\'
            for ($attempt = 0; $attempt -lt 40; $attempt++) {
                if ((Get-ScheduledTask -TaskName $taskName -TaskPath '\').State -notin $activeStates) { break }
                Start-Sleep -Milliseconds 250
            }
            if ($attempt -eq 40) { throw 'The previous Agent task did not stop.' }
        }
        # Stopping the PowerShell task can leave its native child running.
        # Only stop processes from this user's exact managed executable path.
        if ($hadBinary) {
            $previousAgents = Get-CimInstance Win32_Process -Filter "Name='monitor-agent.exe'" |
                Where-Object { $_.ExecutablePath -eq $binary } |
                Sort-Object { if ($_.CommandLine -match '--supervise-agent-updates') { 0 } else { 1 } }
            foreach ($process in $previousAgents) {
                $agent = Get-Process -Id $process.ProcessId -ErrorAction SilentlyContinue
                if (-not $agent) { continue }
                try {
                    # A PID from the CIM snapshot might already have been reused.
                    if ($agent.HasExited -or $agent.Path -ne $binary) { continue }
                    $restartPrevious = $null -ne $task
                    Stop-Process -InputObject $agent -ErrorAction Stop
                    if (-not $agent.WaitForExit(10000)) { throw 'The previous Agent process did not stop.' }
                } catch {
                    # Stopping the supervisor can also end its child between
                    # Get-Process and Stop-Process. Only accept a confirmed exit.
                    if (-not $agent.HasExited) { throw }
                }
            }
        }
        Install-File $candidate $binary $hadBinary
        $binaryChanged = $true
        Install-File $settingsFile $config $hadConfig
        $configChanged = $true
        $action = New-ScheduledTaskAction -Execute $powershell -Argument "-NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand $encoded"
        if ($null -eq $task) {
            $trigger = New-ScheduledTaskTrigger -AtLogOn -User $identity.Name
            $principal = New-ScheduledTaskPrincipal -UserId $identity.Name -LogonType Interactive -RunLevel Limited
            $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
                -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew `
                -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)
            $null = Register-ScheduledTask -TaskName $taskName -TaskPath '\' -Action $action `
                -Trigger $trigger -Principal $principal -Settings $settings
            $createdTask = $true
        } elseif ($task.Actions.Count -ne 1 -or $task.Actions[0].Execute -ne $action.Execute -or
                  $task.Actions[0].Arguments -ne $action.Arguments) {
            $null = Set-ScheduledTask -TaskName $taskName -TaskPath '\' -Action $action
            $actionChanged = $true
        }
        Start-ScheduledTask -TaskName $taskName -TaskPath '\'
    } catch {
        if ($createdTask) { Unregister-ScheduledTask -TaskName $taskName -TaskPath '\' -Confirm:$false }
        if ($actionChanged) { $null = Set-ScheduledTask -TaskName $taskName -TaskPath '\' -Action $task.Actions }
        if ($configChanged) { Restore-File $config $hadConfig }
        if ($binaryChanged) { Restore-File $binary $hadBinary }
        if ($restartPrevious) { Start-ScheduledTask -TaskName $taskName -TaskPath '\' }
        throw
    }
    Write-Output "monitor-agent $version installed for the current user"
} finally {
    try {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) { Remove-Item -LiteralPath $candidate }
        if (Test-Path -LiteralPath $settingsFile -PathType Leaf) { Remove-Item -LiteralPath $settingsFile }
    } finally {
        $lock.Dispose()
    }
}

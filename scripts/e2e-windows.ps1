# Runs the installer against a disposable Hub on a fresh Windows runner.
param([Parameter(Mandatory)][string]$Hub)
$ErrorActionPreference = 'Stop'

function Wait-For([string]$Description, [scriptblock]$Ready) {
    $until = [DateTime]::UtcNow.AddSeconds(45)
    do {
        if (& $Ready) { return }
        Start-Sleep -Milliseconds 500
    } while ([DateTime]::UtcNow -lt $until)
    throw "Timed out waiting for $Description."
}

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$taskName = "Monitor Agent-$($identity.User.Value)"
$agentRoot = Join-Path $env:LOCALAPPDATA 'Monitor Agent'
if ((Test-Path -LiteralPath $agentRoot) -or (Get-ScheduledTask -TaskName $taskName -TaskPath '\' -ErrorAction SilentlyContinue)) {
    throw 'The installer test requires a fresh user profile.'
}
$path = (Resolve-Path -LiteralPath $Hub).Path
$work = Join-Path ([IO.Path]::GetTempPath()) "monitor-installer-$([Guid]::NewGuid().ToString('N'))"
$null = New-Item -ItemType Directory -Path $work
$listen = '127.0.0.1:9951'
$url = "http://$listen"
$hubLog = Join-Path $work 'hub.log'
$hubProcess = Start-Process -FilePath $path -ArgumentList "--listen $listen" -WorkingDirectory $work `
    -RedirectStandardOutput $hubLog -RedirectStandardError (Join-Path $work 'hub.err') -PassThru

function Agent-Processes {
    Get-CimInstance Win32_Process -Filter "Name='monitor-agent.exe'" |
        Where-Object { $_.ExecutablePath -eq (Join-Path $agentRoot 'monitor-agent.exe') -and
                       $_.CommandLine -notmatch '--supervise-agent-updates' }
}

try {
    Wait-For 'Hub startup' {
        try { (Invoke-WebRequest -UseBasicParsing -TimeoutSec 2 -Uri "$url/api/me").StatusCode -eq 200 }
        catch { $false }
    }
    $password = [regex]::Match((Get-Content -LiteralPath $hubLog -Raw), 'Emergency password: (\w+)').Groups[1].Value
    if (-not $password) { throw 'Hub printed no emergency password.' }
    $null = Invoke-WebRequest -UseBasicParsing -Uri "$url/api/auth/login" -Method Post -ContentType 'application/json' `
        -SessionVariable adminSession -Body (@{ password = $password } | ConvertTo-Json -Compress)
    if (-not $adminSession.Cookies.GetCookies([uri]$url)['monitor_session']) {
        throw 'The login response did not give PowerShell a session cookie.'
    }
    $headers = @{ Origin = 'https://hub.example.com'; 'Sec-Fetch-Site' = 'same-origin' }
    $null = Invoke-RestMethod -UseBasicParsing -Uri "$url/api/nodes" -Method Post -Headers $headers -WebSession $adminSession `
        -ContentType 'application/json' -Body '{"name":"Windows installer test"}'
    $nodeId = (Invoke-RestMethod -UseBasicParsing -Uri "$url/api/nodes" -WebSession $adminSession).nodes[0].id
    $token = (Invoke-RestMethod -UseBasicParsing -Uri "$url/api/nodes/$nodeId/token" -WebSession $adminSession).token
    if (-not $token) { throw 'The new node has no token.' }

    $installer = [ScriptBlock]::Create((Invoke-WebRequest -UseBasicParsing -Uri "$url/install.ps1").Content)
    & $installer -Server $url -Token $token -Interval 2
    Wait-For 'the task to report node metrics' {
        $node = (Invoke-RestMethod -UseBasicParsing -Uri "$url/api/nodes").nodes[0]
        $node.online -and $null -ne $node.metrics -and @(Agent-Processes).Count -eq 1
    }
    $version = [version](Invoke-RestMethod -UseBasicParsing -Uri "$url/api/nodes" -WebSession $adminSession).nodes[0].agent_version
    if ($version -ge [version]'1.5.0') {
        $nextVersion = "$($version.Major).$($version.Minor).$($version.Build + 1)"
        Wait-For 'the Windows supervisor to register for managed upgrades' {
            $status = Invoke-RestMethod -UseBasicParsing -Uri "$url/api/agent-upgrades?version=$nextVersion" -WebSession $adminSession
            $status.eligible -eq 1
        }
    }
    $previous = (Agent-Processes).ProcessId
    & $installer -Server $url -Token $token
    Wait-For 'the replacement Agent process' {
        $running = @(Agent-Processes)
        $running.Count -eq 1 -and $running[0].ProcessId -ne $previous
    }
    $saved = Get-Content -LiteralPath (Join-Path $agentRoot 'config.json') -Raw | ConvertFrom-Json
    if ($saved.Interval -ne 2) { throw 'Reinstall changed the reporting interval.' }
    Write-Output 'Windows installer: scheduled task started, reported metrics and restarted with the saved interval.'
} catch {
    $currentTask = Get-ScheduledTask -TaskName $taskName -TaskPath '\' -ErrorAction SilentlyContinue
    $info = Get-ScheduledTaskInfo -TaskName $taskName -TaskPath '\' -ErrorAction SilentlyContinue
    if ($info) { Write-Output "Task state: $($currentTask.State); last result: $($info.LastTaskResult)" }
    $processIds = @(Agent-Processes | Select-Object -ExpandProperty ProcessId)
    Write-Output "Previous Agent process: $previous; running Agent processes: $($processIds -join ', ')"
    $agentLog = Join-Path $agentRoot 'agent.log'
    if (Test-Path -LiteralPath $agentLog) { Get-Content -LiteralPath $agentLog -Tail 25 }
    throw
} finally {
    Stop-ScheduledTask -TaskName $taskName -TaskPath '\' -ErrorAction SilentlyContinue
    Unregister-ScheduledTask -TaskName $taskName -TaskPath '\' -Confirm:$false -ErrorAction SilentlyContinue
    Stop-Process -Id $hubProcess.Id -ErrorAction SilentlyContinue
}

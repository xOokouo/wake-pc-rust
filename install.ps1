$ErrorActionPreference = 'Stop'
$taskName = 'Wake PC - launch apps'
$agentRoot = $PSScriptRoot
$agent = Join-Path $agentRoot 'pc-agent.exe'
if (!(Test-Path -LiteralPath $agent)) { throw 'Rust agent executable is missing' }
if (!(Test-Path -LiteralPath (Join-Path $agentRoot 'agent.json'))) { throw 'Agent configuration is missing' }
$account = [Security.Principal.WindowsIdentity]::GetCurrent().Name
if ($account -notmatch '\\ppap$') { throw 'Run this installer as ppap, not the sandbox user' }
$codex = Join-Path $env:LOCALAPPDATA 'Programs\OpenAI\Codex\bin\codex.exe'
if (!(Test-Path -LiteralPath $codex)) { throw 'Install the official standalone Codex CLI first' }
$hostRoot = Join-Path $env:USERPROFILE '.wake-codex'
New-Item -ItemType Directory -Path $hostRoot -Force | Out-Null
icacls $hostRoot /inheritance:r /grant:r 'ppap:(OI)(CI)F' 'SYSTEM:(OI)(CI)F' | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'Cannot protect the Codex host credentials' }
if (!(Test-Path -LiteralPath (Join-Path $hostRoot 'auth.json'))) {
    Copy-Item -LiteralPath (Join-Path $env:USERPROFILE '.codex\auth.json') -Destination (Join-Path $hostRoot 'auth.json')
    Set-Content -LiteralPath (Join-Path $hostRoot 'config.toml') -Value 'cli_auth_credentials_store = "file"' -Encoding utf8
}
$action = New-ScheduledTaskAction -Execute $agent -WorkingDirectory $agentRoot
$trigger = New-ScheduledTaskTrigger -AtStartup
# S4U runs as ppap before sign-in without storing the Windows password.
$principal = New-ScheduledTaskPrincipal -UserId $account -LogonType S4U -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1) -Priority 4
Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
Start-ScheduledTask -TaskName $taskName
Get-ScheduledTask -TaskName $taskName | Select-Object TaskName,State

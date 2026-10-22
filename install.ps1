$ErrorActionPreference = 'Stop'
$taskName = 'Wake PC - launch apps'
$agentRoot = $PSScriptRoot
$agent = Join-Path $agentRoot 'pc-agent.exe'
if (!(Test-Path -LiteralPath $agent)) { throw 'Rust agent executable is missing' }
if (!(Test-Path -LiteralPath (Join-Path $agentRoot 'agent.json'))) { throw 'Agent configuration is missing' }
$account = [Security.Principal.WindowsIdentity]::GetCurrent().Name
if ($account -notmatch '\\ppap$') { throw 'Run this installer as ppap, not the sandbox user' }
$action = New-ScheduledTaskAction -Execute $agent -WorkingDirectory $agentRoot
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $account
$principal = New-ScheduledTaskPrincipal -UserId $account -LogonType Interactive -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1) -Priority 4
Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
Start-ScheduledTask -TaskName $taskName
Get-ScheduledTask -TaskName $taskName | Select-Object TaskName,State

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
if (!(Get-Service -Name MihomoChatGPT -ErrorAction SilentlyContinue)) { throw 'Install the automatic standalone MihomoChatGPT service first; Verge is no longer used.' }
$hostRoot = Join-Path $env:USERPROFILE '.codex'
if (!(Test-Path -LiteralPath (Join-Path $hostRoot 'auth.json'))) { throw 'Sign in to the normal Codex profile first; its existing paired host identity is required.' }
$action = New-ScheduledTaskAction -Execute $agent -WorkingDirectory $agentRoot
$trigger = New-ScheduledTaskTrigger -AtStartup
# S4U runs as ppap before sign-in without storing the Windows password.
$principal = New-ScheduledTaskPrincipal -UserId $account -LogonType S4U -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1) -Priority 4
Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
Start-ScheduledTask -TaskName $taskName
$installed=Get-ScheduledTask -TaskName $taskName
if ($installed.Principal.LogonType.ToString() -ne 'S4U' -or !($installed.Triggers | Where-Object {$_.CimClass.CimClassName -eq 'MSFT_TaskBootTrigger'})) {throw 'Wake task must be AtStartup/S4U, never a login-only task.'}
Get-ScheduledTask -TaskName $taskName | Select-Object TaskName,State

# Install cloudflared as a Windows service for SBOT.
# Run from an elevated PowerShell prompt.
#
# The tunnel token is NEVER written to this script, the service command line,
# or the registry. cloudflared reads TUNNEL_TOKEN from the machine environment,
# and services inherit the machine environment when the SCM starts them:
#
#   [Environment]::SetEnvironmentVariable('TUNNEL_TOKEN', '<token>', 'Machine')
#
# Set that variable in an elevated shell, then run this script from a NEW
# shell (or restart the machine) so the service manager sees it.

param(
    [string]$Cloudflared = "C:\Program Files\SBOT\cloudflared.exe",
    [string]$ServiceName = "SBOTCloudflared",
    [string]$DisplayName = "SBOT Cloudflare Tunnel"
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path -LiteralPath $Cloudflared)) {
    throw "cloudflared.exe not found: $Cloudflared. Install it or pass -Cloudflared <path>."
}

$machineToken = [Environment]::GetEnvironmentVariable("TUNNEL_TOKEN", "Machine")
if ([string]::IsNullOrWhiteSpace($machineToken)) {
    $message = @"
TUNNEL_TOKEN is not set at machine scope. Run this in an elevated PowerShell,
then open a new shell and re-run the script:

  [Environment]::SetEnvironmentVariable('TUNNEL_TOKEN', '<token>', 'Machine')

Never pass the token on the command line or put it in this script.
"@
    throw $message
}

$existing = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if ($existing) {
    Write-Host "Removing existing service $ServiceName"
    Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
    sc.exe delete $ServiceName | Out-Null
    Start-Sleep -Seconds 2
}

# No token here: cloudflared picks it up from the machine environment.
$binPath = "`"$Cloudflared`" tunnel --no-autoupdate run"

sc.exe create $ServiceName binPath= $binPath start= auto DisplayName= $DisplayName | Out-Null
if ($LASTEXITCODE -ne 0) { throw "sc.exe create failed with exit code $LASTEXITCODE" }

sc.exe description $ServiceName "SBOT Cloudflare Tunnel supervisor (token via TUNNEL_TOKEN)" | Out-Null
# Restart after 5s, 10s, then every 30s; reset the failure counter daily.
sc.exe failure $ServiceName reset= 86400 actions= restart/5000/restart/10000/restart/30000 | Out-Null
if ($LASTEXITCODE -ne 0) { throw "sc.exe failure failed with exit code $LASTEXITCODE" }

Start-Service -Name $ServiceName
Write-Host "Installed $ServiceName. Check: Get-Service $ServiceName"
Write-Host "Logs: Event Viewer > Windows Logs > Application, or run cloudflared manually."

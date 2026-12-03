# Install sbotd as a Windows service. Run from an elevated PowerShell prompt.
# Provider API keys must be set as machine/user environment variables or passed
# via a protected service environment; never put them in this script.
param(
    [string]$Sbotd = "C:\Program Files\SBOT\sbotd.exe",
    [string]$DataDir = "$env:USERPROFILE\.sbot",
    [string]$WorkspaceRoot = "$env:USERPROFILE\sbot-workspace",
    [string]$ServiceName = "SBOTD"
)

$ErrorActionPreference = "Stop"
if (-not (Test-Path $Sbotd)) { throw "sbotd.exe not found: $Sbotd" }
New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
New-Item -ItemType Directory -Force -Path $WorkspaceRoot | Out-Null

$arguments = @(
    "--data-dir", "`"$DataDir`"",
    "--workspace-root", "`"$WorkspaceRoot`"",
    "--bind", "127.0.0.1:8787"
) -join " "

$existing = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if ($existing) {
    Stop-Service -Name $ServiceName -Force
    sc.exe delete $ServiceName | Out-Null
}

sc.exe create $ServiceName binPath= "`"$Sbotd`" $arguments" start= auto DisplayName= "SBOT resident agent" | Out-Null
sc.exe description $ServiceName "SBOT resident agent daemon (local control plane)" | Out-Null
sc.exe failure $ServiceName reset= 86400 actions= restart/2000/restart/5000/restart/10000 | Out-Null
Start-Service -Name $ServiceName
Write-Host "Installed $ServiceName. Local console: http://127.0.0.1:8787"

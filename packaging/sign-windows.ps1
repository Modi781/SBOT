# Sign SBOT Windows binaries with signtool.
#
# Required environment variables (never commit these):
#   SBOT_WINDOWS_CERT_PATH      Path to the .pfx code-signing certificate
#   SBOT_WINDOWS_CERT_PASSWORD  Password for the .pfx
#
# Optional:
#   SBOT_WINDOWS_SIGNTOOL       Full path to signtool.exe (otherwise PATH)
#   SBOT_WINDOWS_TIMESTAMP_URL  RFC 3161 timestamp URL
#
# The password is passed to signtool on its command line, so run this on a
# trusted, single-user machine. Both binaries are signed with SHA-256 and an
# RFC 3161 timestamp, then verified.

[CmdletBinding()]
param(
    [string[]]$Path = @("target\release\sbot.exe", "target\release\sbotd.exe"),
    [string]$TimestampUrl = ""
)

$ErrorActionPreference = "Stop"

if ([string]::IsNullOrWhiteSpace($TimestampUrl)) {
    if ($env:SBOT_WINDOWS_TIMESTAMP_URL) {
        $TimestampUrl = $env:SBOT_WINDOWS_TIMESTAMP_URL
    } else {
        $TimestampUrl = "http://timestamp.digicert.com"
    }
}

$certPath = $env:SBOT_WINDOWS_CERT_PATH
$certPassword = $env:SBOT_WINDOWS_CERT_PASSWORD

if ([string]::IsNullOrWhiteSpace($certPath)) {
    throw "SBOT_WINDOWS_CERT_PATH is required (path to a .pfx code-signing certificate)."
}
if ([string]::IsNullOrWhiteSpace($certPassword)) {
    throw "SBOT_WINDOWS_CERT_PASSWORD is required. Set it in the environment, never in a file committed to the repo."
}
if (-not (Test-Path -LiteralPath $certPath)) {
    throw "Certificate not found: $certPath"
}

$signtool = $env:SBOT_WINDOWS_SIGNTOOL
if ([string]::IsNullOrWhiteSpace($signtool)) {
    $cmd = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if (-not $cmd) {
        throw "signtool.exe not found. Install the Windows SDK and add it to PATH, or set SBOT_WINDOWS_SIGNTOOL."
    }
    $signtool = $cmd.Source
}

if ([string]::IsNullOrWhiteSpace($TimestampUrl)) {
    throw "Timestamp URL is empty."
}

foreach ($file in $Path) {
    if (-not (Test-Path -LiteralPath $file)) {
        throw "Binary not found: $file (run 'cargo build --release' first)"
    }
}

try {
    foreach ($file in $Path) {
        Write-Host "Signing $file"
        & $signtool sign /fd SHA256 /f $certPath /p $certPassword /tr $TimestampUrl /td SHA256 $file
        if ($LASTEXITCODE -ne 0) {
            throw "signtool sign failed for ${file} with exit code $LASTEXITCODE"
        }

        Write-Host "Verifying $file"
        & $signtool verify /pa /v $file
        if ($LASTEXITCODE -ne 0) {
            throw "signtool verify failed for ${file} with exit code $LASTEXITCODE"
        }
    }
} finally {
    # Do not leave the password in this process' environment longer than needed.
    Remove-Item Env:\SBOT_WINDOWS_CERT_PASSWORD -ErrorAction SilentlyContinue
}

Write-Host "Signed and verified: $($Path -join ', ')"

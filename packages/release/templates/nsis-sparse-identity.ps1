# Run the identity operations outside NSIS's fixed-length command buffer. The caller
# passes data as environment variables so paths are never interpreted as script.
param([Parameter(Mandatory = $true)][ValidateSet('register', 'remove')][string]$Action)
$ErrorActionPreference = 'Stop'
$name = $env:RK_IDENTITY_NAME
if ($name -notmatch '^[A-Za-z0-9.-]+$') { exit 2 }

if ($Action -eq 'remove') {
    Get-AppxPackage -Name $name -ErrorAction SilentlyContinue | Remove-AppxPackage
    exit 0
}
if ([Environment]::OSVersion.Version.Build -lt 19041) {
    Write-Output identity_skipped_pre_19041
    exit 0
}

$inst = $env:RK_IDENTITY_ROOT
$msix = Join-Path -Path $inst -ChildPath $env:RK_IDENTITY_FILE
$processes = $env:RK_IDENTITY_PROCESSES -split ','
$deadline = (Get-Date).AddSeconds(10)
do {
    $live = @(Get-Process -Name $processes -ErrorAction SilentlyContinue | Where-Object {
        $_.Path -and $_.Path.StartsWith($inst, [StringComparison]::OrdinalIgnoreCase)
    })
    if ($live.Count -eq 0) { break }
    Start-Sleep -Milliseconds 250
} while ((Get-Date) -lt $deadline)

for ($i = 0; $i -lt 6; $i++) {
    try {
        Add-AppxPackage -Path $msix -ExternalLocation $inst -ForceUpdateFromAnyVersion -ErrorAction Stop
        Write-Output identity_updated_in_place
        exit 0
    } catch {
        $code = [int]$_.Exception.HResult
        $busy = ($_.Exception.Message -match '0x80073D02') -or (('{0:X8}' -f $code) -eq '80073D02')
        if (!$busy -or $i -eq 5) { break }
        if ($i -eq 0) { Write-Output identity_update_retried }
        Start-Sleep -Seconds 1
    }
}

# Removing a healthy registration would also delete its microphone consent.
$existing = @(Get-AppxPackage -Name $name -ErrorAction Stop)
if (@($existing | Where-Object { $_.Status -eq 'Ok' }).Count -gt 0) {
    Write-Output "identity_failed_0x$code"
    exit $code
}
try {
    $existing | Remove-AppxPackage -ErrorAction SilentlyContinue | Out-Null
    Add-AppxPackage -Path $msix -ExternalLocation $inst -ErrorAction Stop
    Write-Output identity_reregistered
    exit 0
} catch {
    $code = [int]$_.Exception.HResult
    Write-Output "identity_failed_0x$code"
    exit $code
}

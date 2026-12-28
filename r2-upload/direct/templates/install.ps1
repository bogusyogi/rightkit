# rightkit-direct-bootstrap:v1
# generated contract: generator=rightkit-direct-bootstrap contractSha256-bound
[CmdletBinding()] param([string]$Version, [switch]$AllowDowngrade)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$Contract = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('@@CONTRACT@@')) | ConvertFrom-Json
$AcceptedSigners = @{}; $Contract.acceptedManifestSigners.PSObject.Properties | ForEach-Object { $AcceptedSigners[$_.Name] = $_.Value }
$InstallRoot = Join-Path $env:LOCALAPPDATA '@@ROOT@@'
$Current = Join-Path $InstallRoot 'current'
$Staging = Join-Path $InstallRoot 'current.staging'
$Previous = Join-Path $InstallRoot 'current.previous'
$Journal = Join-Path $InstallRoot 'integration-journal.json'
function Expand-BootstrapArgs($Values, $ActiveVersionRoot, $ActiveVersion) { foreach ($Value in $Values) { ([string]$Value).Replace('{current}', $Current).Replace('{installRoot}', $InstallRoot).Replace('{versionRoot}', $ActiveVersionRoot).Replace('{version}', $ActiveVersion) } }
function Remove-Retired([string]$Path) { $Item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue; if ($null -eq $Item) { return }; if ($Item.LinkType -eq 'Junction') { [IO.Directory]::Delete($Path) } else { Remove-Item -LiteralPath $Path -Recurse -Force } }
function Resolve-HealthPath($Value, [string]$JsonPath) { $CurrentValue = $Value; foreach ($Segment in $JsonPath.Split('.')) { if ($Segment -match '^\d+$') { $Index = [int]$Segment; if ($null -eq $CurrentValue -or $Index -ge @($CurrentValue).Count) { throw ('Health path is missing: ' + $JsonPath) }; $CurrentValue = @($CurrentValue)[$Index] } else { $Property = $CurrentValue.PSObject.Properties[$Segment]; if ($null -eq $Property) { throw ('Health path is missing: ' + $JsonPath) }; $CurrentValue = $Property.Value } }; return $CurrentValue }
function Assert-Health($Health, [string]$ActiveVersion) { foreach ($Assertion in $Contract.healthAssertions) { $Actual = Resolve-HealthPath $Health ([string]$Assertion.path); if ($Assertion.PSObject.Properties.Name -contains 'equals') { $Expected = $Assertion.equals; if ($Expected -is [string]) { $Expected = $Expected.Replace('{version}', $ActiveVersion).Replace('{current}', $Current).Replace('{installRoot}', $InstallRoot) }; if ($Actual -ne $Expected) { throw ('Health assertion failed: ' + $Assertion.path) } } elseif ($Assertion.nonempty -eq $true) { if ($null -eq $Actual -or ([string]$Actual).Trim().Length -eq 0) { throw ('Health assertion failed: ' + $Assertion.path) } } elseif (@($Actual).Count -lt [int]$Assertion.minCount) { throw ('Health assertion failed: ' + $Assertion.path) } } }
function Resolve-PriorVersion($PriorExePath, $PriorLeaf) { if ($PriorExePath -and (Test-Path -LiteralPath $PriorExePath -PathType Leaf)) { $Info = (Get-Item -LiteralPath $PriorExePath).VersionInfo; $Candidate = [string]$Info.ProductVersion; if ([string]::IsNullOrWhiteSpace($Candidate)) { $Candidate = [string]$Info.FileVersion }; $Match = [regex]::Match($Candidate, '(\d+\.\d+\.\d+)'); if ($Match.Success) { return $Match.Groups[1].Value } }; if ($PriorLeaf) { $LeafMatch = [regex]::Match([string]$PriorLeaf, '^(\d+\.\d+\.\d+)(?:-|$)'); if ($LeafMatch.Success) { return $LeafMatch.Groups[1].Value } }; return $null }
function ConvertTo-NativeArgument([AllowEmptyString()][string]$Value) {
  # Start-Process joins ArgumentList with spaces; quote each argv element for
  # the Windows native command-line parser, including empty/trailing-slash args.
  return ('"' + [regex]::Replace([regex]::Replace($Value, '(\\*)"', '$1$1\"'), '(\\+)$', '$1$1') + '"')
}
function Invoke-BoundedExe($Path, [string[]]$Arguments, [int]$TimeoutSeconds) {
  $Out = Join-Path ([IO.Path]::GetTempPath()) ('rkexe-' + [guid]::NewGuid() + '.out'); $Err = "$Out.err"
  $Proc = $null; $ExitCode = $null; $Failure = $null; $TimedOut = $false; $Stdout = ''; $Stderr = ''
  try {
    $StartOptions = @{ FilePath=$Path; NoNewWindow=$true; PassThru=$true; RedirectStandardOutput=$Out; RedirectStandardError=$Err }
    if ($Arguments.Count) { $StartOptions.ArgumentList = (($Arguments | ForEach-Object { ConvertTo-NativeArgument $_ }) -join ' ') }
    $Proc = Start-Process @StartOptions
    # Windows PowerShell 5.1 must acquire the handle before waiting; otherwise
    # ExitCode can remain null even after a successful native process exits.
    $NativeProcessHandle = $Proc.Handle
    if (-not $Proc.WaitForExit($TimeoutSeconds * 1000)) {
      $TimedOut = $true
      try { Stop-Process -Id $Proc.Id -Force -ErrorAction Stop; $null = $Proc.WaitForExit(2000) } catch {}
      $Failure = 'Timed out after ' + $TimeoutSeconds + 's: ' + $Path
    } else {
      $ExitCode = $Proc.ExitCode
      if ($null -eq $ExitCode) { $Failure = 'Native exit code unavailable: ' + $Path }
      elseif ($ExitCode -ne 0) { $Failure = 'Command failed (exit ' + $ExitCode + '): ' + $Path }
    }
  } catch { $Failure = $_.Exception.Message }
  finally {
    try {
      if (Test-Path -LiteralPath $Out) { $Stdout = [IO.File]::ReadAllText($Out) }
      if (Test-Path -LiteralPath $Err) { $Stderr = [IO.File]::ReadAllText($Err) }
    } finally {
      if ($null -ne $Proc) { $Proc.Dispose() }
      Remove-Item -LiteralPath $Out,$Err -Force -ErrorAction SilentlyContinue
    }
  }
  $Global:LASTEXITCODE = $ExitCode
  if ($Failure) {
    $Newline = [Environment]::NewLine
    $Exception = New-Object System.Exception ($Failure + $Newline + 'stdout:' + $Newline + $Stdout + $Newline + 'stderr:' + $Newline + $Stderr)
    $Exception.Data['Path'] = $Path; $Exception.Data['Arguments'] = $Arguments
    $Exception.Data['ExitCode'] = $ExitCode; $Exception.Data['TimedOut'] = $TimedOut
    $Exception.Data['Stdout'] = $Stdout; $Exception.Data['Stderr'] = $Stderr
    throw $Exception
  }
  return $Stdout
}
New-Item -ItemType Directory -Force -Path $InstallRoot | Out-Null
if (-not $Version) { $Version = ((Invoke-RestMethod 'https://api.github.com/repos/@@REPOSITORY@@/releases/latest').tag_name -replace '^v','') }
if ($Version -notmatch '^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)$') { throw 'Invalid stable release version' }
$PriorTarget = $null; if (Test-Path $Current) { $PriorTarget = $Current }
$PriorVersion = if ($PriorTarget) { Resolve-PriorVersion (Join-Path $Current '@@PROGRAM@@') $null } else { $null }
if ($PriorVersion -and -not $AllowDowngrade -and ([version]$Version -lt [version]$PriorVersion)) { throw 'Downgrade requires -AllowDowngrade' }
$ReleaseBase = 'https://github.com/@@REPOSITORY@@/releases/download/v' + $Version
$Work = Join-Path ([IO.Path]::GetTempPath()) ('@@PRODUCT@@-install-' + [guid]::NewGuid())
New-Item -ItemType Directory -Force -Path $Work | Out-Null
trap { try { if ($Work -and (Test-Path -LiteralPath $Work)) { Remove-Item -LiteralPath $Work -Recurse -Force -ErrorAction SilentlyContinue } } catch {}; break }
Get-ChildItem ([IO.Path]::GetTempPath()) -Directory -Filter '@@PRODUCT@@-install-*' -ErrorAction SilentlyContinue | Where-Object { $_.FullName -ne $Work -and $_.LastWriteTime -lt (Get-Date).AddDays(-1) } | ForEach-Object { Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction SilentlyContinue }
$ManifestPath = Join-Path $Work 'release-manifest.json'; $SignaturePath = Join-Path $Work 'release-manifest.cat'; $ChecksumsPath = Join-Path $Work 'checksums.json'
Invoke-WebRequest ($ReleaseBase + '/release-manifest.json') -OutFile $ManifestPath
Invoke-WebRequest ($ReleaseBase + '/release-manifest.cat') -OutFile $SignaturePath
$ManifestBytes = [IO.File]::ReadAllBytes($ManifestPath); Import-Module Microsoft.PowerShell.Security -ErrorAction SilentlyContinue
$Catalog = Test-FileCatalog -CatalogFilePath $SignaturePath -Path $ManifestPath -Detailed; if ([string]$Catalog.Status -ne 'Valid') { throw 'Release manifest catalog binding is invalid' }
$CatalogSignature = Get-AuthenticodeSignature -FilePath $SignaturePath; if ([string]$CatalogSignature.Status -ne 'Valid' -or -not $CatalogSignature.SignerCertificate) { throw 'Release manifest signature is invalid' }; $SignerCertificate = $CatalogSignature.SignerCertificate
$SignerSubject = 'CN=' + $SignerCertificate.GetNameInfo([Security.Cryptography.X509Certificates.X509NameType]::SimpleName, $false)
$Sha256 = [Security.Cryptography.SHA256]::Create(); try { $SignerFingerprint = ([BitConverter]::ToString($Sha256.ComputeHash($SignerCertificate.RawData))).Replace('-','').ToLowerInvariant() } finally { $Sha256.Dispose() }
$VerifiedKeyId = $null; foreach ($KeyId in $AcceptedSigners.Keys) { $Accepted = $AcceptedSigners[$KeyId]; if ($SignerSubject -eq [string]$Accepted.subject -and $SignerFingerprint -eq [string]$Accepted.certificateSha256) { $VerifiedKeyId = $KeyId; break } }
if (-not $VerifiedKeyId) { throw 'Release manifest signer is not accepted' }
$Manifest = [Text.Encoding]::UTF8.GetString($ManifestBytes) | ConvertFrom-Json
if ($Manifest.signingKeyId -ne $VerifiedKeyId -or $Manifest.signatureAlgorithm -ne 'authenticode-catalog-sha256' -or $Manifest.signatureProvider -ne 'windows-authenticode-catalog' -or $Manifest.signatureProviderVersion -ne 1) { throw 'Release manifest signer identity mismatch' }
if ($Manifest.product -ne '@@PRODUCT@@' -or $Manifest.version -ne $Version -or $Manifest.tag -ne ('v' + $Version)) { throw 'Release identity mismatch' }
if ([version]$Contract.bootstrapVersion -lt [version]$Manifest.minimumBootstrapVersion) { throw 'Bootstrap update required' }
$Machine = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString(); $Target = if ($Machine -eq 'Arm64') { 'windows-arm64' } elseif ($Machine -eq 'X64') { 'windows-x86_64' } else { throw ('Unsupported architecture: ' + $Machine) }
$Matches = @($Manifest.assets | Where-Object { $_.target -eq $Target }); if ($Matches.Count -ne 1) { throw 'Release has no unique exact target' }; $Asset = $Matches[0]
if ($Asset.url -ne ($ReleaseBase + '/' + $Asset.name)) { throw 'Asset URL is not exact immutable GitHub release URL' }
Invoke-WebRequest ($ReleaseBase + '/checksums.json') -OutFile $ChecksumsPath
$ChecksumHash = (Get-FileHash -Algorithm SHA256 $ChecksumsPath).Hash.ToLowerInvariant(); if ($ChecksumHash -ne $Manifest.checksumsSha256) { throw 'checksums.json is not manifest-bound' }
$Checksums = Get-Content -Raw $ChecksumsPath | ConvertFrom-Json; if ($Checksums.assets.($Asset.name) -ne $Asset.sha256) { throw 'Asset checksum differs from bound checksums' }
$Archive = Join-Path $Work $Asset.name; Invoke-WebRequest $Asset.url -OutFile $Archive
if ((Get-FileHash -Algorithm SHA256 $Archive).Hash.ToLowerInvariant() -ne $Asset.sha256) { throw 'Archive checksum mismatch' }
if ($Checksums.assets.($Asset.provenanceName) -ne $Asset.provenanceSha256 -or $Checksums.assets.($Asset.sbomName) -ne $Asset.sbomSha256) { throw 'Bound provenance/SBOM checksums are missing' }
$ProvenancePath = Join-Path $Work $Asset.provenanceName; $SbomPath = Join-Path $Work $Asset.sbomName
Invoke-WebRequest $Asset.provenanceUrl -OutFile $ProvenancePath; Invoke-WebRequest $Asset.sbomUrl -OutFile $SbomPath
if ((Get-FileHash -Algorithm SHA256 $ProvenancePath).Hash.ToLowerInvariant() -ne $Asset.provenanceSha256) { throw 'Provenance checksum mismatch' }
if ((Get-FileHash -Algorithm SHA256 $SbomPath).Hash.ToLowerInvariant() -ne $Asset.sbomSha256) { throw 'SBOM checksum mismatch' }
$Stage = Join-Path $Work 'stage'; New-Item -ItemType Directory -Force -Path $Stage | Out-Null
Add-Type -AssemblyName System.IO.Compression.FileSystem; $Zip = [IO.Compression.ZipFile]::OpenRead($Archive); try { foreach ($Entry in $Zip.Entries) { $Dest = [IO.Path]::GetFullPath((Join-Path $Stage $Entry.FullName)); if (-not $Dest.StartsWith(([IO.Path]::GetFullPath($Stage) + [IO.Path]::DirectorySeparatorChar), [StringComparison]::OrdinalIgnoreCase)) { throw 'Archive path escapes staging root' } } } finally { $Zip.Dispose() }
Expand-Archive -Path $Archive -DestinationPath $Stage -Force
Remove-Retired $Staging; Move-Item $Stage $Staging; $VersionRoot = $Current
$VersionExe = Join-Path $Staging ($Asset.executablePath -replace '/', [IO.Path]::DirectorySeparatorChar); if (-not (Test-Path $VersionExe)) { throw 'Release executable missing' }
$Authenticode = Get-AuthenticodeSignature $VersionExe; if ($Asset.nativeSignaturePolicy -eq 'authenticode-valid' -and $Authenticode.Status -ne 'Valid') { throw 'Native signature invalid' }
$ActivationArgsTemplate = @@ACTIVATION_ARGS@@
$StatusArgsTemplate = @@STATUS_ARGS@@
$PreflightArgsTemplate = @()
$PostSwapArgsTemplate = @@POST_SWAP_ARGS@@
$PreflightArgs = @(Expand-BootstrapArgs $PreflightArgsTemplate $VersionRoot $Version)
$PriorCliCapable = $true; if ($Contract.priorExecutableMinVersion) { $PriorCliCapable = ($null -ne $PriorVersion -and ([version]$PriorVersion -ge [version]$Contract.priorExecutableMinVersion)) }
$PriorStatus = $null; if ($PriorTarget -and $PriorCliCapable) { $PriorExe = Join-Path $Current '@@PROGRAM@@'; $PriorStatusArgs = @(Expand-BootstrapArgs $StatusArgsTemplate ([string]$PriorTarget) $PriorVersion); try { $PriorStatus = ((Invoke-BoundedExe $PriorExe $PriorStatusArgs 60) | Out-String).Trim() } catch {} }
@{ schemaVersion=1; priorTarget=$PriorTarget; priorVersion=$PriorVersion; targetVersion=$Version; priorStatus=$PriorStatus } | ConvertTo-Json -Depth 8 | Set-Content -Encoding UTF8 $Journal
Remove-Retired $Previous
$Switched = $false; $PriorDetached = $false
try {
  $InUse = [IO.Path]::GetFullPath($Current) + [IO.Path]::DirectorySeparatorChar; $WaitEnds = (Get-Date).AddSeconds(@@WAIT@@); $Told = $false
  while ($Running = @(Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith($InUse, [StringComparison]::OrdinalIgnoreCase) })) { if ((Get-Date) -gt $WaitEnds) { throw ('The installed program is still running (' + (($Running | ForEach-Object { $_.ProcessName + ' ' + $_.Id }) -join ', ') + '): nothing was changed') }; if (-not $Told) { Write-Output ('downloaded and verified; waiting for ' + (($Running | ForEach-Object { $_.ProcessName + ' ' + $_.Id }) -join ', ') + ' to end'); $Told = $true }; Start-Sleep -Milliseconds 500 }
  if (Test-Path $Current) { Rename-Item -LiteralPath $Current -NewName (Split-Path -Leaf $Previous); $PriorDetached = $true }; Rename-Item -LiteralPath $Staging -NewName (Split-Path -Leaf $Current); $Switched = $true
  $StableExe = Join-Path $Current '@@PROGRAM@@'
  if ($PreflightArgs.Count) { Invoke-BoundedExe $StableExe $PreflightArgs 120 | Out-Null; if ($LASTEXITCODE -ne 0) { throw 'Activation preflight failed' } }
  $ActivationArgs = @(Expand-BootstrapArgs $ActivationArgsTemplate $VersionRoot $Version); $StatusArgs = @(Expand-BootstrapArgs $StatusArgsTemplate $VersionRoot $Version)
  Invoke-BoundedExe $StableExe $ActivationArgs 240 | Out-Null; if ($LASTEXITCODE -ne 0) { throw 'Activation failed' }
  $HealthText = ((Invoke-BoundedExe $StableExe $StatusArgs 120) | Out-String).Trim(); if ($LASTEXITCODE -ne 0) { throw 'Health command failed' }; $Health = $HealthText | ConvertFrom-Json
  Assert-Health $Health $Version
  $PostSwapArgs = @(Expand-BootstrapArgs $PostSwapArgsTemplate $VersionRoot $Version)
  Invoke-BoundedExe $StableExe $PostSwapArgs 240 | Out-Null; if ($LASTEXITCODE -ne 0) { throw 'Post-swap hook failed' }
  $StableBin = Split-Path $StableExe -Parent; $InstallRootResolved = [IO.Path]::GetFullPath($InstallRoot).TrimEnd([IO.Path]::DirectorySeparatorChar); $UserPath = [Environment]::GetEnvironmentVariable('Path','User'); $Kept = @($UserPath -split ';' | Where-Object { $Entry = $_.Trim(); $Entry -ne '' -and -not ($Entry.TrimEnd([IO.Path]::DirectorySeparatorChar).StartsWith(($InstallRootResolved + [IO.Path]::DirectorySeparatorChar), [StringComparison]::OrdinalIgnoreCase) -and -not $Entry.TrimEnd([IO.Path]::DirectorySeparatorChar).Equals($StableBin.TrimEnd([IO.Path]::DirectorySeparatorChar), [StringComparison]::OrdinalIgnoreCase)) }); $NewPath = ((@($StableBin) + $Kept) -join ';'); if ($NewPath -ne $UserPath) { [Environment]::SetEnvironmentVariable('Path', $NewPath, 'User') }
} catch {
  $InstallError = $_; $RollbackErrors = New-Object 'System.Collections.Generic.List[string]'
  try { if ($Switched) { Remove-Retired $Current }; if ($PriorDetached -and (Test-Path -LiteralPath $Previous)) { Rename-Item -LiteralPath $Previous -NewName (Split-Path -Leaf $Current) } } catch { $RollbackErrors.Add($_.Exception.Message) }
  try { if ($PriorTarget -and $PriorDetached -and (Test-Path -LiteralPath $Current) -and -not (Test-Path -LiteralPath $Previous) -and $PriorCliCapable) { $PriorExe = Join-Path $Current '@@PROGRAM@@'; $PriorActivationArgs = @(Expand-BootstrapArgs $ActivationArgsTemplate ([string]$PriorTarget) $PriorVersion); $PriorStatusArgs = @(Expand-BootstrapArgs $StatusArgsTemplate ([string]$PriorTarget) $PriorVersion); Invoke-BoundedExe $PriorExe $PriorActivationArgs 240 | Out-Null; if ($LASTEXITCODE -ne 0) { throw 'Rollback activation failed' }; $PriorHealthText = ((Invoke-BoundedExe $PriorExe $PriorStatusArgs 120) | Out-String).Trim(); if ($LASTEXITCODE -ne 0) { throw 'Rollback health failed' }; $PriorHealth = $PriorHealthText | ConvertFrom-Json; try { Assert-Health $PriorHealth $PriorVersion } catch { throw ('Prior health was not restored: ' + $_.Exception.Message) } } } catch { $RollbackErrors.Add($_.Exception.Message) }
  try { if (Test-Path -LiteralPath $Staging) { Remove-Retired $Staging } } catch { $RollbackErrors.Add($_.Exception.Message) }
  if ($RollbackErrors.Count) {
    $InstallError.Exception.Data['RollbackErrors'] = $RollbackErrors.ToArray()
    Write-Warning ('Rollback/cleanup also failed: ' + ($RollbackErrors -join '; '))
  }
  throw $InstallError
} finally { try { if (Test-Path -LiteralPath $Work) { Remove-Item -LiteralPath $Work -Recurse -Force } } catch { Write-Warning ('Installer work cleanup failed: ' + $_.Exception.Message) } }
# The new version is active and healthy. A file that cannot be removed now is left for the next install, and undoes nothing.
foreach ($Leftover in $Previous, $Journal) { try { Remove-Retired $Leftover } catch { Write-Warning ('Could not remove ' + $Leftover + ': ' + $_.Exception.Message) } }
Write-Output ('@@PRODUCT@@ ' + $Version + ' installed')

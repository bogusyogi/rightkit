# make: a Windows catalog of the manifest. read: what Windows says about that catalog once it is signed.
param([string]$What, [string]$Manifest, [string]$Catalog)
$ErrorActionPreference = 'Stop'
Import-Module Microsoft.PowerShell.Security
if ($What -eq 'make') {
  New-FileCatalog -Path $Manifest -CatalogFilePath $Catalog -CatalogVersion 2.0 | Out-Null
  exit 0
}
$Binding = Test-FileCatalog -CatalogFilePath $Catalog -Path $Manifest -Detailed
$Signature = Get-AuthenticodeSignature -FilePath $Catalog
$Certificate = $Signature.SignerCertificate
if (-not $Certificate) { throw 'the catalog has no signer' }
$Sha256 = [Security.Cryptography.SHA256]::Create()
@{
  catalog = [string]$Binding.Status
  signature = [string]$Signature.Status
  subject = 'CN=' + $Certificate.GetNameInfo([Security.Cryptography.X509Certificates.X509NameType]::SimpleName, $false)
  fingerprint = ([BitConverter]::ToString($Sha256.ComputeHash($Certificate.RawData))).Replace('-', '').ToLowerInvariant()
} | ConvertTo-Json -Compress

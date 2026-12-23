import { readVerifiedArtifact } from "./publication-artifacts.mjs";
import { createHash, createPublicKey, sign as cryptoSign, verify as cryptoVerify } from "node:crypto";
import { lstatSync, mkdirSync, readdirSync, readFileSync, rmSync, realpathSync, statSync, writeFileSync } from "node:fs";
import { basename, dirname, isAbsolute, join, relative, resolve } from "node:path";
import { gzipSync } from "node:zlib";
import { spawnSync } from "./background-process.mjs";
import { RIGHTRELEASE_MANIFEST_SIGNER, signReleaseManifestWithAzure } from "./sign-release-manifest.mjs";
import { validateCycloneDxSbom, validateInTotoSlsaProvenance } from "./supply-chain-evidence.mjs";

const SHA256 = /^[a-f0-9]{64}$/;
const VERSION = /^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)$/;
const MAX_BOOTSTRAP_BYTES = 256 * 1024;
const TARGETS = new Set(["windows-x86_64", "windows-arm64", "macos-x86_64", "macos-arm64", "linux-x86_64", "linux-arm64"]);

export function canonicalJson(value) {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`;
  if (value && typeof value === "object") {
    return `{${Object.keys(value).sort().map((key) => `${JSON.stringify(key)}:${canonicalJson(value[key])}`).join(",")}}`;
  }
  return JSON.stringify(value);
}

export function sha256File(path) {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

export function assertBootstrapNotEmbeddedInNsis(product, resourceNames) {
  if (product !== "membrane") return;
  const embedded = [...(resourceNames ?? [])].filter((name) => /(^|[\\/])install\.ps1$/i.test(String(name)));
  if (embedded.length) {
    throw new Error(
      `RightRelease bootstrap install.ps1 must not be embedded into the Membrane NSIS installer (${embedded.join(", ")}); ` +
        "Section Install activates the release directly. See MEMBRANE-INSTALLER-SIMPLIFICATION-CONTRACT-2026-09-02.",
    );
  }
}

export function collectReleaseAsset({
  target,
  name,
  url,
  archivePath,
  executablePath,
  nativeSignaturePolicy,
  provenancePath,
  sbomPath,
}) {
  const archive = statSync(archivePath);
  if (!archive.isFile()) throw new Error("release archive is missing");
  if (!statSync(provenancePath).isFile() || !statSync(sbomPath).isFile()) throw new Error("provenance/SBOM evidence is missing");
  const archiveSha256 = sha256File(archivePath);
  validateInTotoSlsaProvenance(provenancePath, { expectedSubject: { name, sha256: archiveSha256 } });
  validateCycloneDxSbom(sbomPath, { expectedFile: { name, sha256: archiveSha256 } });
  const releaseBase = url.slice(0, url.lastIndexOf("/") + 1);
  const provenanceName = provenancePath.split(/[\\/]/).at(-1);
  const sbomName = sbomPath.split(/[\\/]/).at(-1);
  return {
    target,
    name,
    url,
    size: archive.size,
    sha256: archiveSha256,
    executablePath,
    nativeSignaturePolicy,
    provenanceName,
    provenanceUrl: releaseBase + provenanceName,
    provenanceSha256: sha256File(provenancePath),
    sbomName,
    sbomUrl: releaseBase + sbomName,
    sbomSha256: sha256File(sbomPath),
  };
}

function assertRelativeFile(path, label) {
  if (typeof path !== "string" || !path || isAbsolute(path) || path.split(/[\\/]/).some((part) => !part || part === "." || part === "..")) {
    throw new Error(`${label} must be a contained relative file path`);
  }
}

function assertGitHubAssetUrl(url) {
  const parsed = new URL(url);
  if (parsed.protocol !== "https:" || parsed.hostname !== "github.com" || !/\/releases\/download\//.test(parsed.pathname)) {
    throw new Error(`release payload must use immutable GitHub Release URL: ${url}`);
  }
}

function ustarHeader({ name, mode, size, typeflag, linkname = "", prefix = "" }) {
  const header = Buffer.alloc(512, 0);
  const writeAscii = (offset, length, value) => {
    const bytes = Buffer.from(String(value), "utf8");
    if (bytes.length > length) throw new Error(`tar header field overflow at ${offset}: ${value}`);
    bytes.copy(header, offset);
  };
  const writeOctal = (offset, length, value) => {
    const octal = Math.trunc(value).toString(8).padStart(length - 1, "0");
    if (octal.length > length - 1) throw new Error(`tar octal overflow at ${offset}: ${value}`);
    header.write(`${octal}\0`, offset, length, "ascii");
  };
  writeAscii(0, 100, name);
  writeOctal(100, 8, mode);
  writeOctal(108, 8, 0);
  writeOctal(116, 8, 0);
  writeOctal(124, 12, size);
  writeOctal(136, 12, 0);
  header.fill(0x20, 148, 156);
  header.write(typeflag, 156, 1, "ascii");
  writeAscii(157, 100, linkname);
  header.write("ustar\0", 257, 6, "ascii");
  header.write("00", 263, 2, "ascii");
  writeOctal(329, 8, 0);
  writeOctal(337, 8, 0);
  writeAscii(345, 155, prefix);
  let sum = 0;
  for (let i = 0; i < 512; i += 1) sum += header[i];
  header.write(`${sum.toString(8).padStart(6, "0")}\0 `, 148, 8, "ascii");
  return header;
}

function asciiByteFallback(value, maxBytes) {
  const ascii = String(value).replace(/[^\x20-\x7e]/g, "_");
  return ascii.length <= maxBytes ? ascii : ascii.slice(ascii.length - maxBytes);
}

function splitUstarPath(posixPath) {
  const asciiOnly = !/[^\x20-\x7e]/.test(posixPath);
  if (asciiOnly && Buffer.byteLength(posixPath, "utf8") <= 100) return { prefix: "", name: posixPath, needsPax: false };
  if (asciiOnly) {
    for (let idx = posixPath.lastIndexOf("/"); idx > 0; idx = posixPath.lastIndexOf("/", idx - 1)) {
      const prefix = posixPath.slice(0, idx);
      const name = posixPath.slice(idx + 1);
      if (Buffer.byteLength(prefix, "utf8") <= 155 && Buffer.byteLength(name, "utf8") <= 100) {
        return { prefix, name, needsPax: false };
      }
    }
  }
  return { prefix: "", name: asciiByteFallback(posixPath, 100), needsPax: true };
}

function paxRecord(key, value) {
  const body = ` ${key}=${value}\n`;
  let total = Buffer.byteLength(body, "utf8") + 1;
  while (true) {
    const line = `${total}${body}`;
    const len = Buffer.byteLength(line, "utf8");
    if (len === total) return line;
    total = len;
  }
}

function padTarData(buffer) {
  const rem = buffer.length % 512;
  return rem === 0 ? buffer : Buffer.concat([buffer, Buffer.alloc(512 - rem, 0)]);
}

function writePortableTarGz({ sourceDir, outputPath, executablePaths = [] }) {
  const source = realpathSync(sourceDir);
  const execSet = new Set(
    (executablePaths ?? [])
      .map((entry) => String(entry).replaceAll("\\", "/").replace(/^\.\//, ""))
      .filter(Boolean),
  );
  const entries = [];
  const walk = (dir) => {
    const children = readdirSync(dir).sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
    for (const child of children) {
      const full = join(dir, child);
      const rel = relative(source, full).replaceAll("\\", "/");
      if (!rel || rel.startsWith("..") || isAbsolute(rel)) throw new Error(`portable archive path escapes sourceDir: ${full}`);
      const st = lstatSync(full);
      if (st.isDirectory()) {
        entries.push({ kind: "dir", rel: `${rel}/`, mode: 0o755 });
        walk(full);
      } else if (st.isSymbolicLink()) {
        throw new Error(`portable archive refuses symlink entry: ${rel}`);
      } else if (st.isFile()) {
        const isExec = execSet.has(rel) || rel.startsWith("bin/") || (process.platform !== "win32" && (st.mode & 0o111) !== 0);
        entries.push({ kind: "file", rel, full, mode: isExec ? 0o755 : 0o644 });
      } else {
        throw new Error(`portable archive refuses non-regular entry: ${rel}`);
      }
    }
  };
  walk(source);
  const chunks = [];
  for (let index = 0; index < entries.length; index += 1) {
    const entry = entries[index];
    const split = splitUstarPath(entry.rel);
    if (split.needsPax) {
      const paxPayload = Buffer.from(paxRecord("path", entry.rel), "utf8");
      const paxName = `PaxHeaders/${index}-${asciiByteFallback(basename(entry.rel), 70)}`;
      chunks.push(ustarHeader({ name: paxName, mode: 0o644, size: paxPayload.length, typeflag: "x" }));
      chunks.push(padTarData(paxPayload));
    }
    if (entry.kind === "dir") {
      chunks.push(ustarHeader({ name: split.name, prefix: split.prefix, mode: entry.mode, size: 0, typeflag: "5" }));
    } else {
      const data = readFileSync(entry.full);
      chunks.push(ustarHeader({ name: split.name, prefix: split.prefix, mode: entry.mode, size: data.length, typeflag: "0" }));
      if (data.length > 0) chunks.push(padTarData(data));
    }
  }
  chunks.push(Buffer.alloc(1024, 0));
  const gz = gzipSync(Buffer.concat(chunks), { level: 9 });
  if (gz.length >= 10) gz[9] = 0x03;
  mkdirSync(resolve(dirname(outputPath)), { recursive: true });
  writeFileSync(outputPath, gz);
  return { path: resolve(outputPath), size: statSync(outputPath).size, sha256: sha256File(outputPath) };
}

export function createPortableArchive({ sourceDir, outputPath, executablePaths = [], commandRunner = spawnSync }) {
  const source = realpathSync(sourceDir);
  const outputDir = resolve(dirname(outputPath));
  mkdirSync(outputDir, { recursive: true });
  const isTarGz = /\.(?:tar\.gz|tgz)$/i.test(outputPath);
  if (isTarGz && commandRunner === spawnSync) {
    return writePortableTarGz({ sourceDir: source, outputPath, executablePaths });
  }
  const tarProgram = process.platform === "win32"
    ? join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe")
    : "tar";
  const tarArgs = isTarGz
    ? ["-c", "-z", "-f", basename(outputPath), "-C", source, "."]
    : ["-a", "-c", "-f", basename(outputPath), "-C", source, "."];
  const result = commandRunner(tarProgram, tarArgs, {
    cwd: outputDir,
    encoding: "utf8",
    windowsHide: true,
  });
  if (result?.status !== 0) throw new Error(`portable archive failed: ${String(result?.stderr ?? "").trim()}`);
  if (!statSync(outputPath).isFile()) throw new Error(`portable archive missing: ${outputPath}`);
  return { path: resolve(outputPath), size: statSync(outputPath).size, sha256: sha256File(outputPath) };
}

export function buildChecksums(assets) {
  const checksums = {};
  for (const asset of assets) {
    const files = [
      { name: asset.name, sha256: asset.sha256 },
      ...(asset.provenanceName ? [{ name: asset.provenanceName, sha256: asset.provenanceSha256 }] : []),
      ...(asset.sbomName ? [{ name: asset.sbomName, sha256: asset.sbomSha256 }] : []),
    ];
    for (const file of files) {
      assertRelativeFile(file.name, "asset name");
      if (!SHA256.test(file.sha256)) throw new Error(`invalid SHA-256 for ${file.name}`);
      if (checksums[file.name]) throw new Error(`duplicate release asset: ${file.name}`);
      checksums[file.name] = file.sha256;
    }
  }
  return { schemaVersion: 1, algorithm: "sha256", assets: checksums };
}

export function buildReleaseManifest({
  product,
  version,
  tag = `v${version}`,
  sourceCommit,
  minimumBootstrapVersion,
  assets,
  checksumsDigest,
}) {
  if (!/^[a-z][a-z0-9-]+$/.test(product)) throw new Error("invalid product");
  if (!VERSION.test(version) || tag !== `v${version}`) throw new Error("version/tag mismatch");
  if (!/^[a-f0-9]{40,64}$/.test(sourceCommit)) throw new Error("invalid source commit");
  if (!VERSION.test(minimumBootstrapVersion)) throw new Error("invalid minimum bootstrap version");
  if (!SHA256.test(checksumsDigest)) throw new Error("invalid checksums digest");
  const seen = new Set();
  const normalizedAssets = assets.map((asset) => {
    if (!TARGETS.has(asset.target)) throw new Error(`unsupported release target: ${asset.target}`);
    if (seen.has(asset.target)) throw new Error(`duplicate release target: ${asset.target}`);
    seen.add(asset.target);
    assertRelativeFile(asset.name, "asset name");
    assertGitHubAssetUrl(asset.url);
    if (!Number.isSafeInteger(asset.size) || asset.size < 1 || !SHA256.test(asset.sha256)) throw new Error(`invalid asset evidence: ${asset.name}`);
    if (!SHA256.test(asset.provenanceSha256) || !SHA256.test(asset.sbomSha256)) throw new Error(`invalid bound evidence: ${asset.name}`);
    assertRelativeFile(asset.provenanceName, "provenance name");
    assertRelativeFile(asset.sbomName, "SBOM name");
    assertGitHubAssetUrl(asset.provenanceUrl);
    assertGitHubAssetUrl(asset.sbomUrl);
    const releaseBase = asset.url.slice(0, asset.url.lastIndexOf("/") + 1);
    if (asset.provenanceUrl !== releaseBase + asset.provenanceName || asset.sbomUrl !== releaseBase + asset.sbomName) throw new Error(`bound evidence URL mismatch: ${asset.name}`);
    if (asset.target.startsWith("windows-") && asset.nativeSignaturePolicy !== "authenticode-valid") throw new Error(`Windows asset must require Authenticode: ${asset.name}`);
    if (asset.target.startsWith("macos-") && asset.nativeSignaturePolicy !== "developer-id-notarized") throw new Error(`macOS asset must require Developer ID notarization: ${asset.name}`);
    if (asset.target.startsWith("linux-") && asset.nativeSignaturePolicy !== "manifest-sha256-only") throw new Error(`Linux asset must require manifest-sha256-only policy: ${asset.name}`);
    assertRelativeFile(asset.executablePath, "executable path");
    return { ...asset };
  }).sort((left, right) => left.target.localeCompare(right.target));
  return {
    schemaVersion: 1,
    kind: "rightkit-direct-release-manifest",
    product,
    version,
    tag,
    sourceCommit,
    minimumBootstrapVersion,
    signingKeyId: RIGHTRELEASE_MANIFEST_SIGNER.id,
    signatureAlgorithm: RIGHTRELEASE_MANIFEST_SIGNER.algorithm,
    signatureProvider: RIGHTRELEASE_MANIFEST_SIGNER.provider,
    signatureProviderVersion: RIGHTRELEASE_MANIFEST_SIGNER.providerVersion,
    checksumsSha256: checksumsDigest,
    assets: normalizedAssets,
  };
}

export function materializeDirectRelease({ outputDir, manifestInput }) {
  mkdirSync(outputDir, { recursive: true });
  const checksums = buildChecksums(manifestInput.assets);
  const checksumsText = `${canonicalJson(checksums)}\n`;
  const checksumsPath = join(outputDir, "checksums.json");
  writeFileSync(checksumsPath, checksumsText);
  const manifest = buildReleaseManifest({
    ...manifestInput,
    checksumsDigest: createHash("sha256").update(checksumsText).digest("hex"),
  });
  const manifestText = `${canonicalJson(manifest)}\n`;
  const manifestPath = join(outputDir, "release-manifest.json");
  const signaturePath = join(outputDir, "release-manifest.cat");
  writeFileSync(manifestPath, manifestText);
  const signing = signReleaseManifestWithAzure({ manifestPath, signaturePath });
  if (!statSync(signaturePath).isFile() || statSync(signaturePath).size < 1) throw new Error("detached release manifest signature is missing");
  if (signing?.signer?.id !== RIGHTRELEASE_MANIFEST_SIGNER.id || signing.signer.subject !== RIGHTRELEASE_MANIFEST_SIGNER.subject || !/^[a-f0-9]{64}$/.test(signing.signer.certificateSha256 ?? "")) {
    throw new Error("detached release manifest signer is not RightRelease Azure authority");
  }
  return { manifest, manifestPath, signaturePath, signing, checksums };
}

function psQuote(value) {
  return "'" + String(value).replaceAll("'", "''") + "'";
}

function psArray(values) {
  return "@(" + values.map(psQuote).join(",") + ")";
}

export function renderPowerShellBootstrap({
  product,
  repository,
  bootstrapVersion,
  acceptedManifestSigners,
  installRootSubdir,
  executablePath,
  activationArgs,
  statusArgs,
  expectedStatusKind,
  expectedStatus = "complete",
  healthAssertions = null,
  preflightArgs = [],
  postSwapArgs = [],
  windowsSwitchWaitSeconds = 0,
  priorExecutableMinVersion = null,
  allowLocalReleaseRoot = false,
}) {
  if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repository)) throw new Error("invalid GitHub repository");
  if (!VERSION.test(bootstrapVersion)) throw new Error("invalid bootstrap version");
  if (typeof allowLocalReleaseRoot !== "boolean") throw new Error("allowLocalReleaseRoot must be boolean");
  if (!Array.isArray(postSwapArgs) || postSwapArgs.some((arg) => typeof arg !== "string")) throw new Error("postSwapArgs must be an array of strings");
  if (!Number.isInteger(windowsSwitchWaitSeconds) || windowsSwitchWaitSeconds < 0 || windowsSwitchWaitSeconds > 86400) throw new Error("windowsSwitchWaitSeconds must be a whole number from 0 to 86400");
  if (priorExecutableMinVersion !== null && !VERSION.test(priorExecutableMinVersion)) throw new Error("priorExecutableMinVersion must be a semantic version");
  assertRelativeFile(executablePath, "executable path");
  if (!Array.isArray(acceptedManifestSigners) || !acceptedManifestSigners.length) throw new Error("accepted manifest signers are required");
  const signers = {};
  for (const signer of acceptedManifestSigners) {
    if (typeof signer.id !== "string" || !signer.id || typeof signer.subject !== "string" || !/^CN=/.test(signer.subject) || !/^[a-f0-9]{64}$/.test(signer.certificateSha256 ?? "")) {
      throw new Error("accepted manifest signer requires id, certificate subject, and SHA-256 fingerprint");
    }
    signers[signer.id] = { subject: signer.subject, certificateSha256: signer.certificateSha256 };
  }
  if (healthAssertions === null && (typeof expectedStatusKind !== "string" || !expectedStatusKind)) {
    throw new Error("expectedStatusKind or product-specific healthAssertions is required");
  }
  const assertions = healthAssertions ?? [
    { path: "kind", equals: expectedStatusKind },
    { path: "status", equals: expectedStatus },
  ];
  if (!Array.isArray(assertions) || !assertions.length) throw new Error("health assertions are required");
  for (const assertion of assertions) {
    if (!assertion || typeof assertion.path !== "string" || !/^[A-Za-z_][A-Za-z0-9_-]*(?:\.(?:[A-Za-z_][A-Za-z0-9_-]*|\d+))*$/.test(assertion.path)) {
      throw new Error("health assertion requires safe JSON path");
    }
    const predicates = [Object.hasOwn(assertion, "equals"), assertion.nonempty === true, Object.hasOwn(assertion, "minCount")].filter(Boolean).length;
    if (predicates !== 1) throw new Error("health assertion requires exactly one equals, nonempty, or minCount predicate");
    if (Object.hasOwn(assertion, "minCount") && (!Number.isSafeInteger(assertion.minCount) || assertion.minCount < 0)) throw new Error("health minCount must be a nonnegative integer");
  }
  const contract = {
    schemaVersion: 1,
    generator: "rightkit-direct-bootstrap",
    product,
    repository,
    bootstrapVersion,
    installRootSubdir,
    acceptedManifestSigners: signers,
    executablePath: executablePath.replaceAll("\\", "/"),
    activationArgs,
    statusArgs,
    healthAssertions: assertions,
    preflightArgs,
    ...(postSwapArgs.length ? { postSwapArgs } : {}),
    ...(windowsSwitchWaitSeconds ? { windowsSwitchWaitSeconds } : {}),
    ...(priorExecutableMinVersion ? { priorExecutableMinVersion } : {}),
    ...(allowLocalReleaseRoot ? { allowLocalReleaseRoot: true } : {}),
  };
  contract.contractSha256 = createHash("sha256").update(canonicalJson(contract)).digest("hex");
  const contractB64 = Buffer.from(JSON.stringify(contract)).toString("base64");
  const lines = [
    "# rightkit-direct-bootstrap:v1",
    "# generated contract: generator=rightkit-direct-bootstrap contractSha256-bound",
    allowLocalReleaseRoot
      ? "[CmdletBinding()] param([string]$Version, [switch]$AllowDowngrade, [string]$ReleaseRoot)"
      : "[CmdletBinding()] param([string]$Version, [switch]$AllowDowngrade)",
    "$ErrorActionPreference = 'Stop'",
    "$ProgressPreference = 'SilentlyContinue'",
    "$Contract = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String(" + psQuote(contractB64) + ")) | ConvertFrom-Json",
    "$AcceptedSigners = @{}; $Contract.acceptedManifestSigners.PSObject.Properties | ForEach-Object { $AcceptedSigners[$_.Name] = $_.Value }",
    "$InstallRoot = Join-Path $env:LOCALAPPDATA " + psQuote(installRootSubdir),
    "$Current = Join-Path $InstallRoot 'current'",
    "$Staging = Join-Path $InstallRoot 'current.staging'",
    "$Previous = Join-Path $InstallRoot 'current.previous'",
    "$Journal = Join-Path $InstallRoot 'integration-journal.json'",
    "function Expand-BootstrapArgs($Values, $ActiveVersionRoot, $ActiveVersion) { foreach ($Value in $Values) { ([string]$Value).Replace('{current}', $Current).Replace('{installRoot}', $InstallRoot).Replace('{versionRoot}', $ActiveVersionRoot).Replace('{version}', $ActiveVersion) } }",
    "function Remove-Retired([string]$Path) { $Item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue; if ($null -eq $Item) { return }; if ($Item.LinkType -eq 'Junction') { [IO.Directory]::Delete($Path) } else { Remove-Item -LiteralPath $Path -Recurse -Force } }",
    "function Resolve-HealthPath($Value, [string]$JsonPath) { $CurrentValue = $Value; foreach ($Segment in $JsonPath.Split('.')) { if ($Segment -match '^\\d+$') { $Index = [int]$Segment; if ($null -eq $CurrentValue -or $Index -ge @($CurrentValue).Count) { throw ('Health path is missing: ' + $JsonPath) }; $CurrentValue = @($CurrentValue)[$Index] } else { $Property = $CurrentValue.PSObject.Properties[$Segment]; if ($null -eq $Property) { throw ('Health path is missing: ' + $JsonPath) }; $CurrentValue = $Property.Value } }; return $CurrentValue }",
    "function Assert-Health($Health, [string]$ActiveVersion) { foreach ($Assertion in $Contract.healthAssertions) { $Actual = Resolve-HealthPath $Health ([string]$Assertion.path); if ($Assertion.PSObject.Properties.Name -contains 'equals') { $Expected = $Assertion.equals; if ($Expected -is [string]) { $Expected = $Expected.Replace('{version}', $ActiveVersion).Replace('{current}', $Current).Replace('{installRoot}', $InstallRoot) }; if ($Actual -ne $Expected) { throw ('Health assertion failed: ' + $Assertion.path) } } elseif ($Assertion.nonempty -eq $true) { if ($null -eq $Actual -or ([string]$Actual).Trim().Length -eq 0) { throw ('Health assertion failed: ' + $Assertion.path) } } elseif (@($Actual).Count -lt [int]$Assertion.minCount) { throw ('Health assertion failed: ' + $Assertion.path) } } }",
    "function Resolve-PriorVersion($PriorExePath, $PriorLeaf) { if ($PriorExePath -and (Test-Path -LiteralPath $PriorExePath -PathType Leaf)) { $Info = (Get-Item -LiteralPath $PriorExePath).VersionInfo; $Candidate = [string]$Info.ProductVersion; if ([string]::IsNullOrWhiteSpace($Candidate)) { $Candidate = [string]$Info.FileVersion }; $Match = [regex]::Match($Candidate, '(\\d+\\.\\d+\\.\\d+)'); if ($Match.Success) { return $Match.Groups[1].Value } }; if ($PriorLeaf) { $LeafMatch = [regex]::Match([string]$PriorLeaf, '^(\\d+\\.\\d+\\.\\d+)(?:-|$)'); if ($LeafMatch.Success) { return $LeafMatch.Groups[1].Value } }; return $null }",
    String.raw`function ConvertTo-NativeArgument([AllowEmptyString()][string]$Value) {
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
}`,
    ...(allowLocalReleaseRoot ? [
      "New-Item -ItemType Directory -Force -Path $InstallRoot | Out-Null",
      "$LocalReleaseRoot = $null; if ($ReleaseRoot) { $LocalReleaseRoot = [IO.Path]::GetFullPath($ReleaseRoot); if (-not (Test-Path -LiteralPath $LocalReleaseRoot -PathType Container)) { throw 'Local release root is missing' } }",
      "if (-not $Version -and -not $LocalReleaseRoot) { $Version = ((Invoke-RestMethod " + psQuote("https://api.github.com/repos/" + repository + "/releases/latest") + ").tag_name -replace '^v','') }",
      "if ($Version -and $Version -notmatch '^(?:0|[1-9]\\d*)\\.(?:0|[1-9]\\d*)\\.(?:0|[1-9]\\d*)$') { throw 'Invalid stable release version' }",
      "$ReleaseBase = if ($Version) { " + psQuote("https://github.com/" + repository + "/releases/download/v") + " + $Version } else { $null }",
      "$Work = Join-Path ([IO.Path]::GetTempPath()) (" + psQuote(product + "-install-") + " + [guid]::NewGuid())",
      "New-Item -ItemType Directory -Force -Path $Work | Out-Null",
      "trap { try { if ($Work -and (Test-Path -LiteralPath $Work)) { Remove-Item -LiteralPath $Work -Recurse -Force -ErrorAction SilentlyContinue } } catch {}; break }",
      "Get-ChildItem ([IO.Path]::GetTempPath()) -Directory -Filter " + psQuote(product + "-install-*") + " -ErrorAction SilentlyContinue | Where-Object { $_.FullName -ne $Work -and $_.LastWriteTime -lt (Get-Date).AddDays(-1) } | ForEach-Object { Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction SilentlyContinue }",
      "$ManifestPath = Join-Path $Work 'release-manifest.json'; $SignaturePath = Join-Path $Work 'release-manifest.cat'; $ChecksumsPath = Join-Path $Work 'checksums.json'",
      "function Receive-ReleaseFile([string]$Name, [string]$Destination) { if ($LocalReleaseRoot) { $RootPrefix = $LocalReleaseRoot.TrimEnd([IO.Path]::DirectorySeparatorChar, [IO.Path]::AltDirectorySeparatorChar) + [IO.Path]::DirectorySeparatorChar; $Source = [IO.Path]::GetFullPath((Join-Path $LocalReleaseRoot $Name)); if (-not $Source.StartsWith($RootPrefix, [StringComparison]::OrdinalIgnoreCase) -or -not (Test-Path -LiteralPath $Source -PathType Leaf)) { throw ('Local release asset is missing or escapes root: ' + $Name) }; Copy-Item -LiteralPath $Source -Destination $Destination } else { Invoke-WebRequest ($ReleaseBase + '/' + $Name) -OutFile $Destination } }",
      "Receive-ReleaseFile 'release-manifest.json' $ManifestPath",
      "Receive-ReleaseFile 'release-manifest.cat' $SignaturePath",
    ] : [
      "New-Item -ItemType Directory -Force -Path $InstallRoot | Out-Null",
      "if (-not $Version) { $Version = ((Invoke-RestMethod " + psQuote("https://api.github.com/repos/" + repository + "/releases/latest") + ").tag_name -replace '^v','') }",
      "if ($Version -notmatch '^(?:0|[1-9]\\d*)\\.(?:0|[1-9]\\d*)\\.(?:0|[1-9]\\d*)$') { throw 'Invalid stable release version' }",
      "$PriorTarget = $null; if (Test-Path $Current) { $PriorTarget = $Current }",
      "$PriorVersion = if ($PriorTarget) { Resolve-PriorVersion (Join-Path $Current " + psQuote(executablePath.replaceAll("/", "\\")) + ") $null } else { $null }",
      "if ($PriorVersion -and -not $AllowDowngrade -and ([version]$Version -lt [version]$PriorVersion)) { throw 'Downgrade requires -AllowDowngrade' }",
      "$ReleaseBase = " + psQuote("https://github.com/" + repository + "/releases/download/v") + " + $Version",
      "$Work = Join-Path ([IO.Path]::GetTempPath()) (" + psQuote(product + "-install-") + " + [guid]::NewGuid())",
      "New-Item -ItemType Directory -Force -Path $Work | Out-Null",
      "trap { try { if ($Work -and (Test-Path -LiteralPath $Work)) { Remove-Item -LiteralPath $Work -Recurse -Force -ErrorAction SilentlyContinue } } catch {}; break }",
      "Get-ChildItem ([IO.Path]::GetTempPath()) -Directory -Filter " + psQuote(product + "-install-*") + " -ErrorAction SilentlyContinue | Where-Object { $_.FullName -ne $Work -and $_.LastWriteTime -lt (Get-Date).AddDays(-1) } | ForEach-Object { Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction SilentlyContinue }",
      "$ManifestPath = Join-Path $Work 'release-manifest.json'; $SignaturePath = Join-Path $Work 'release-manifest.cat'; $ChecksumsPath = Join-Path $Work 'checksums.json'",
      "Invoke-WebRequest ($ReleaseBase + '/release-manifest.json') -OutFile $ManifestPath",
      "Invoke-WebRequest ($ReleaseBase + '/release-manifest.cat') -OutFile $SignaturePath",
    ]),
    "$ManifestBytes = [IO.File]::ReadAllBytes($ManifestPath); Import-Module Microsoft.PowerShell.Security -ErrorAction SilentlyContinue",
    "$Catalog = Test-FileCatalog -CatalogFilePath $SignaturePath -Path $ManifestPath -Detailed; if ([string]$Catalog.Status -ne 'Valid') { throw 'Release manifest catalog binding is invalid' }",
    "$CatalogSignature = Get-AuthenticodeSignature -FilePath $SignaturePath; if ([string]$CatalogSignature.Status -ne 'Valid' -or -not $CatalogSignature.SignerCertificate) { throw 'Release manifest signature is invalid' }; $SignerCertificate = $CatalogSignature.SignerCertificate",
    "$SignerSubject = 'CN=' + $SignerCertificate.GetNameInfo([Security.Cryptography.X509Certificates.X509NameType]::SimpleName, $false)",
    "$Sha256 = [Security.Cryptography.SHA256]::Create(); try { $SignerFingerprint = ([BitConverter]::ToString($Sha256.ComputeHash($SignerCertificate.RawData))).Replace('-','').ToLowerInvariant() } finally { $Sha256.Dispose() }",
    "$VerifiedKeyId = $null; foreach ($KeyId in $AcceptedSigners.Keys) { $Accepted = $AcceptedSigners[$KeyId]; if ($SignerSubject -eq [string]$Accepted.subject -and $SignerFingerprint -eq [string]$Accepted.certificateSha256) { $VerifiedKeyId = $KeyId; break } }",
    "if (-not $VerifiedKeyId) { throw 'Release manifest signer is not accepted' }",
    "$Manifest = [Text.Encoding]::UTF8.GetString($ManifestBytes) | ConvertFrom-Json",
    ...(allowLocalReleaseRoot ? [
      "if (-not $Version) { $Version = [string]$Manifest.version }",
      "if ($Version -notmatch '^(?:0|[1-9]\\d*)\\.(?:0|[1-9]\\d*)\\.(?:0|[1-9]\\d*)$') { throw 'Invalid stable release version' }",
      "$ReleaseBase = " + psQuote("https://github.com/" + repository + "/releases/download/v") + " + $Version",
      "$PriorTarget = $null; if (Test-Path $Current) { $PriorTarget = $Current }",
      "$PriorVersion = if ($PriorTarget) { Resolve-PriorVersion (Join-Path $Current " + psQuote(executablePath.replaceAll("/", "\\")) + ") $null } else { $null }",
      "if ($PriorVersion -and -not $AllowDowngrade -and ([version]$Version -lt [version]$PriorVersion)) { throw 'Downgrade requires -AllowDowngrade' }",
    ] : []),
    "if ($Manifest.signingKeyId -ne $VerifiedKeyId -or $Manifest.signatureAlgorithm -ne 'authenticode-catalog-sha256' -or $Manifest.signatureProvider -ne 'windows-authenticode-catalog' -or $Manifest.signatureProviderVersion -ne 1) { throw 'Release manifest signer identity mismatch' }",
    "if ($Manifest.product -ne " + psQuote(product) + " -or $Manifest.version -ne $Version -or $Manifest.tag -ne ('v' + $Version)) { throw 'Release identity mismatch' }",
    "if ([version]$Contract.bootstrapVersion -lt [version]$Manifest.minimumBootstrapVersion) { throw 'Bootstrap update required' }",
    "$Machine = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString(); $Target = if ($Machine -eq 'Arm64') { 'windows-arm64' } elseif ($Machine -eq 'X64') { 'windows-x86_64' } else { throw ('Unsupported architecture: ' + $Machine) }",
    "$Matches = @($Manifest.assets | Where-Object { $_.target -eq $Target }); if ($Matches.Count -ne 1) { throw 'Release has no unique exact target' }; $Asset = $Matches[0]",
    "if ($Asset.url -ne ($ReleaseBase + '/' + $Asset.name)) { throw 'Asset URL is not exact immutable GitHub release URL' }",
    allowLocalReleaseRoot
      ? "Receive-ReleaseFile 'checksums.json' $ChecksumsPath"
      : "Invoke-WebRequest ($ReleaseBase + '/checksums.json') -OutFile $ChecksumsPath",
    "$ChecksumHash = (Get-FileHash -Algorithm SHA256 $ChecksumsPath).Hash.ToLowerInvariant(); if ($ChecksumHash -ne $Manifest.checksumsSha256) { throw 'checksums.json is not manifest-bound' }",
    "$Checksums = Get-Content -Raw $ChecksumsPath | ConvertFrom-Json; if ($Checksums.assets.($Asset.name) -ne $Asset.sha256) { throw 'Asset checksum differs from bound checksums' }",
    allowLocalReleaseRoot
      ? "$Archive = Join-Path $Work $Asset.name; Receive-ReleaseFile ([string]$Asset.name) $Archive"
      : "$Archive = Join-Path $Work $Asset.name; Invoke-WebRequest $Asset.url -OutFile $Archive",
    "if ((Get-FileHash -Algorithm SHA256 $Archive).Hash.ToLowerInvariant() -ne $Asset.sha256) { throw 'Archive checksum mismatch' }",
    "if ($Checksums.assets.($Asset.provenanceName) -ne $Asset.provenanceSha256 -or $Checksums.assets.($Asset.sbomName) -ne $Asset.sbomSha256) { throw 'Bound provenance/SBOM checksums are missing' }",
    "$ProvenancePath = Join-Path $Work $Asset.provenanceName; $SbomPath = Join-Path $Work $Asset.sbomName",
    allowLocalReleaseRoot
      ? "Receive-ReleaseFile ([string]$Asset.provenanceName) $ProvenancePath; Receive-ReleaseFile ([string]$Asset.sbomName) $SbomPath"
      : "Invoke-WebRequest $Asset.provenanceUrl -OutFile $ProvenancePath; Invoke-WebRequest $Asset.sbomUrl -OutFile $SbomPath",
    "if ((Get-FileHash -Algorithm SHA256 $ProvenancePath).Hash.ToLowerInvariant() -ne $Asset.provenanceSha256) { throw 'Provenance checksum mismatch' }",
    "if ((Get-FileHash -Algorithm SHA256 $SbomPath).Hash.ToLowerInvariant() -ne $Asset.sbomSha256) { throw 'SBOM checksum mismatch' }",
    "$Stage = Join-Path $Work 'stage'; New-Item -ItemType Directory -Force -Path $Stage | Out-Null",
    "Add-Type -AssemblyName System.IO.Compression.FileSystem; $Zip = [IO.Compression.ZipFile]::OpenRead($Archive); try { foreach ($Entry in $Zip.Entries) { $Dest = [IO.Path]::GetFullPath((Join-Path $Stage $Entry.FullName)); if (-not $Dest.StartsWith(([IO.Path]::GetFullPath($Stage) + [IO.Path]::DirectorySeparatorChar), [StringComparison]::OrdinalIgnoreCase)) { throw 'Archive path escapes staging root' } } } finally { $Zip.Dispose() }",
    "Expand-Archive -Path $Archive -DestinationPath $Stage -Force",
    "Remove-Retired $Staging; Move-Item $Stage $Staging; $VersionRoot = $Current",
    "$VersionExe = Join-Path $Staging ($Asset.executablePath -replace '/', [IO.Path]::DirectorySeparatorChar); if (-not (Test-Path $VersionExe)) { throw 'Release executable missing' }",
    "$Authenticode = Get-AuthenticodeSignature $VersionExe; if ($Asset.nativeSignaturePolicy -eq 'authenticode-valid' -and $Authenticode.Status -ne 'Valid') { throw 'Native signature invalid' }",
    "$ActivationArgsTemplate = " + psArray(activationArgs),
    "$StatusArgsTemplate = " + psArray(statusArgs),
    "$PreflightArgsTemplate = " + psArray(preflightArgs),
    ...(postSwapArgs.length ? ["$PostSwapArgsTemplate = " + psArray(postSwapArgs)] : []),
    "$PreflightArgs = @(Expand-BootstrapArgs $PreflightArgsTemplate $VersionRoot $Version)",
    "$PriorCliCapable = $true; if ($Contract.priorExecutableMinVersion) { $PriorCliCapable = ($null -ne $PriorVersion -and ([version]$PriorVersion -ge [version]$Contract.priorExecutableMinVersion)) }",
    "$PriorStatus = $null; if ($PriorTarget -and $PriorCliCapable) { $PriorExe = Join-Path $Current " + psQuote(executablePath.replaceAll("/", "\\")) + "; $PriorStatusArgs = @(Expand-BootstrapArgs $StatusArgsTemplate ([string]$PriorTarget) $PriorVersion); try { $PriorStatus = ((Invoke-BoundedExe $PriorExe $PriorStatusArgs 60) | Out-String).Trim() } catch {} }",
    "@{ schemaVersion=1; priorTarget=$PriorTarget; priorVersion=$PriorVersion; targetVersion=$Version; priorStatus=$PriorStatus } | ConvertTo-Json -Depth 8 | Set-Content -Encoding UTF8 $Journal",
    "Remove-Retired $Previous",
    "$Switched = $false; $PriorDetached = $false",
    "try {",
    // Windows deletes no program that runs: a build begun during the download made the install fail and roll back, twice (Gate on the Dell, 23 December 2026).
    ...(windowsSwitchWaitSeconds ? [
      "  $InUse = [IO.Path]::GetFullPath($Current) + [IO.Path]::DirectorySeparatorChar; $WaitEnds = (Get-Date).AddSeconds(" + windowsSwitchWaitSeconds + "); $Told = $false",
      "  while ($Running = @(Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith($InUse, [StringComparison]::OrdinalIgnoreCase) })) { if ((Get-Date) -gt $WaitEnds) { throw ('The installed program is still running (' + (($Running | ForEach-Object { $_.ProcessName + ' ' + $_.Id }) -join ', ') + '): nothing was changed') }; if (-not $Told) { Write-Output ('downloaded and verified; waiting for ' + (($Running | ForEach-Object { $_.ProcessName + ' ' + $_.Id }) -join ', ') + ' to end'); $Told = $true }; Start-Sleep -Milliseconds 500 }",
    ] : []),
    "  if (Test-Path $Current) { Rename-Item -LiteralPath $Current -NewName (Split-Path -Leaf $Previous); $PriorDetached = $true }; Rename-Item -LiteralPath $Staging -NewName (Split-Path -Leaf $Current); $Switched = $true",
    "  $StableExe = Join-Path $Current " + psQuote(executablePath.replaceAll("/", "\\")),
    "  if ($PreflightArgs.Count) { Invoke-BoundedExe $StableExe $PreflightArgs 120 | Out-Null; if ($LASTEXITCODE -ne 0) { throw 'Activation preflight failed' } }",
    "  $ActivationArgs = @(Expand-BootstrapArgs $ActivationArgsTemplate $VersionRoot $Version); $StatusArgs = @(Expand-BootstrapArgs $StatusArgsTemplate $VersionRoot $Version)",
    "  Invoke-BoundedExe $StableExe $ActivationArgs 240 | Out-Null; if ($LASTEXITCODE -ne 0) { throw 'Activation failed' }",
    "  $HealthText = ((Invoke-BoundedExe $StableExe $StatusArgs 120) | Out-String).Trim(); if ($LASTEXITCODE -ne 0) { throw 'Health command failed' }; $Health = $HealthText | ConvertFrom-Json",
    "  Assert-Health $Health $Version",
    ...(postSwapArgs.length ? [
      "  $PostSwapArgs = @(Expand-BootstrapArgs $PostSwapArgsTemplate $VersionRoot $Version)",
      "  Invoke-BoundedExe $StableExe $PostSwapArgs 240 | Out-Null; if ($LASTEXITCODE -ne 0) { throw 'Post-swap hook failed' }",
    ] : []),
    "  $StableBin = Split-Path $StableExe -Parent; $InstallRootResolved = [IO.Path]::GetFullPath($InstallRoot).TrimEnd([IO.Path]::DirectorySeparatorChar); $UserPath = [Environment]::GetEnvironmentVariable('Path','User'); $Kept = @($UserPath -split ';' | Where-Object { $Entry = $_.Trim(); $Entry -ne '' -and -not ($Entry.TrimEnd([IO.Path]::DirectorySeparatorChar).StartsWith(($InstallRootResolved + [IO.Path]::DirectorySeparatorChar), [StringComparison]::OrdinalIgnoreCase) -and -not $Entry.TrimEnd([IO.Path]::DirectorySeparatorChar).Equals($StableBin.TrimEnd([IO.Path]::DirectorySeparatorChar), [StringComparison]::OrdinalIgnoreCase)) }); $NewPath = ((@($StableBin) + $Kept) -join ';'); if ($NewPath -ne $UserPath) { [Environment]::SetEnvironmentVariable('Path', $NewPath, 'User') }",
    "  Remove-Retired $Previous; Remove-Item -Force $Journal; Write-Output (" + psQuote(product + " ") + " + $Version + ' installed')",
    "} catch {",
    "  $InstallError = $_; $RollbackErrors = New-Object 'System.Collections.Generic.List[string]'",
    "  try { if ($Switched) { Remove-Retired $Current }; if ($PriorDetached -and (Test-Path -LiteralPath $Previous)) { Rename-Item -LiteralPath $Previous -NewName (Split-Path -Leaf $Current) } } catch { $RollbackErrors.Add($_.Exception.Message) }",
    "  try { if ($PriorTarget -and $PriorDetached -and (Test-Path -LiteralPath $Current) -and -not (Test-Path -LiteralPath $Previous) -and $PriorCliCapable) { $PriorExe = Join-Path $Current " + psQuote(executablePath.replaceAll("/", "\\")) + "; $PriorActivationArgs = @(Expand-BootstrapArgs $ActivationArgsTemplate ([string]$PriorTarget) $PriorVersion); $PriorStatusArgs = @(Expand-BootstrapArgs $StatusArgsTemplate ([string]$PriorTarget) $PriorVersion); Invoke-BoundedExe $PriorExe $PriorActivationArgs 240 | Out-Null; if ($LASTEXITCODE -ne 0) { throw 'Rollback activation failed' }; $PriorHealthText = ((Invoke-BoundedExe $PriorExe $PriorStatusArgs 120) | Out-String).Trim(); if ($LASTEXITCODE -ne 0) { throw 'Rollback health failed' }; $PriorHealth = $PriorHealthText | ConvertFrom-Json; try { Assert-Health $PriorHealth $PriorVersion } catch { throw ('Prior health was not restored: ' + $_.Exception.Message) } } } catch { $RollbackErrors.Add($_.Exception.Message) }",
    String.raw`  try { if (Test-Path -LiteralPath $Staging) { Remove-Retired $Staging } } catch { $RollbackErrors.Add($_.Exception.Message) }
  if ($RollbackErrors.Count) {
    $InstallError.Exception.Data['RollbackErrors'] = $RollbackErrors.ToArray()
    Write-Warning ('Rollback/cleanup also failed: ' + ($RollbackErrors -join '; '))
  }
  throw $InstallError
} finally { try { if (Test-Path -LiteralPath $Work) { Remove-Item -LiteralPath $Work -Recurse -Force } } catch { Write-Warning ('Installer work cleanup failed: ' + $_.Exception.Message) } }`,
  ];
  const body = lines.join("\r\n") + "\r\n";
  const sourceSha256 = createHash("sha256").update(body).digest("hex");
  return `${body}# source-sha256:${sourceSha256}\r\n`;
}

export function validatePowerShellBootstrap(script, expected = {}) {
  const required = [
    "# rightkit-direct-bootstrap:v1",
    "Release manifest signature is invalid",
    "certificateSha256",
    "Test-FileCatalog",
    "Get-AuthenticodeSignature",
    "checksums.json is not manifest-bound",
    "Provenance checksum mismatch",
    "SBOM checksum mismatch",
    "current.previous",
    "integration-journal.json",
    "Rollback activation failed",
    "Prior health was not restored",
    "Downgrade requires -AllowDowngrade",
    "Get-AuthenticodeSignature",
    "generator",
    "contractSha256",
    "source-sha256:",
  ];
  const errors = required.filter((marker) => !script.includes(marker)).map((marker) => "missing bootstrap contract marker: " + marker);
  const encoded = script.match(/FromBase64String\('([^']+)'\)/)?.[1];
  let contract = {};
  try { contract = encoded ? JSON.parse(Buffer.from(encoded, "base64").toString()) : {}; } catch { errors.push("bootstrap contract is not valid encoded JSON"); }
  const { contractSha256, ...unsignedContract } = contract;
  if (contract.schemaVersion !== 1 || contract.generator !== "rightkit-direct-bootstrap" || contract.bootstrapVersion == null || contract.repository == null || !/^[a-f0-9]{64}$/.test(contractSha256 ?? "") || contractSha256 !== createHash("sha256").update(canonicalJson(unsignedContract)).digest("hex")) errors.push("bootstrap encoded contract is incomplete or tampered");
  try {
    const acceptedManifestSigners = Object.entries(contract.acceptedManifestSigners ?? {}).map(([id, signer]) => ({ id, ...signer }));
    const regenerated = renderPowerShellBootstrap({
      product: contract.product,
      repository: contract.repository,
      bootstrapVersion: contract.bootstrapVersion,
      acceptedManifestSigners,
      installRootSubdir: contract.installRootSubdir,
      executablePath: contract.executablePath,
      activationArgs: contract.activationArgs,
      statusArgs: contract.statusArgs,
      healthAssertions: contract.healthAssertions,
      preflightArgs: contract.preflightArgs,
      postSwapArgs: contract.postSwapArgs ?? [],
      windowsSwitchWaitSeconds: contract.windowsSwitchWaitSeconds ?? 0,
      priorExecutableMinVersion: contract.priorExecutableMinVersion ?? null,
      allowLocalReleaseRoot: contract.allowLocalReleaseRoot === true,
    });
    if (regenerated !== script) errors.push("bootstrap source does not match canonical generated output");
  } catch {
    errors.push("bootstrap contract cannot be regenerated");
  }
  const sourceMarker = script.match(/# source-sha256:([a-f0-9]{64})\r?\n?$/);
  const markerOffset = script.lastIndexOf("# source-sha256:");
  if (!sourceMarker || markerOffset < 0 || createHash("sha256").update(script.slice(0, markerOffset)).digest("hex") !== sourceMarker[1]) errors.push("bootstrap source digest is missing or tampered");
  if (expected.product && contract.product !== expected.product) errors.push("bootstrap product identity missing");
  if (expected.allowLocalReleaseRoot === true && contract.allowLocalReleaseRoot !== true) errors.push("local release root support missing");
  if (expected.acceptedSignerIds) for (const id of expected.acceptedSignerIds) if (!Object.hasOwn(contract.acceptedManifestSigners ?? {}, id)) errors.push("accepted manifest signer missing: " + id);
  return { valid: errors.length === 0, errors };
}

export function planBootstrapPublication({ product, bootstrapVersion, scriptPath, stableKey = `${product}/install.ps1` }) {
  if (!/^[a-z][a-z0-9-]+$/.test(product ?? "")) throw new Error("invalid bootstrap product");
  if (!VERSION.test(bootstrapVersion)) throw new Error("invalid bootstrap version");
  if (stableKey !== `${product}/install.ps1`) throw new Error("bootstrap stable key must be product/install.ps1");
  const script = statSync(scriptPath);
  if (!script.isFile() || script.size < 1 || script.size > MAX_BOOTSTRAP_BYTES || scriptPath.split(/[\\/]/).at(-1) !== "install.ps1") throw new Error("bootstrap must be one small install.ps1 file");
  const scriptBytes = readFileSync(scriptPath);
  const validation = validatePowerShellBootstrap(scriptBytes.toString("utf8"), { product });
  if (!validation.valid) throw new Error("bootstrap script violates generated RightRelease contract: " + validation.errors.join("; "));
  const versionedKey = `${product}/versions/${bootstrapVersion}/install.ps1`;
  return {
    product,
    bootstrapVersion,
    bucket: "rightapps-downloads",
    stableKey,
    versionedKey,
    scriptPath: resolve(scriptPath),
    sha256: createHash("sha256").update(scriptBytes).digest("hex"),
  };
}

export function createWranglerR2Client({ commandRunner = spawnSync, wranglerRunner = ["pnpm", ["dlx", "wrangler@4"]] } = {}) {
  const run = (args) => {
    const [command, prefix] = wranglerRunner;
    const result = commandRunner(command, [...prefix, "r2", "object", ...args, "--remote"], { encoding: "utf8", windowsHide: true });
    if (result?.status !== 0) throw new Error(`R2 operation failed: ${String(result?.stderr ?? "").trim()}`);
  };
  return {
    put(bucket, key, path) { run(["put", `${bucket}/${key}`, "--file", path]); },
    get(bucket, key, path) { run(["get", `${bucket}/${key}`, "--file", path]); },
  };
}

export function publishBootstrapPlan(plan, r2, { verificationPath }) {
  if (String(plan?.stableKey ?? "").endsWith("/install.sh")) validatePosixBootstrapPublicationPlan(plan);
  else validateBootstrapPublicationPlan(plan);
  readVerifiedArtifact(plan.scriptPath, { sha256: plan.sha256 });
  for (const [label, key] of [["immutable", plan.versionedKey], ["stable", plan.stableKey]]) {
    try { r2.put(plan.bucket, key, plan.scriptPath); }
    catch { throw new Error(`bootstrap upload failed; inspect remote key ${plan.bucket}/${key}`); }
    rmSync(verificationPath, { force: true });
    try {
      r2.get(plan.bucket, key, verificationPath);
      readVerifiedArtifact(verificationPath, { sha256: plan.sha256 });
    } catch {
      throw new Error(`${label} bootstrap remote verification failed; remove remote key ${plan.bucket}/${key}`);
    }
  }
  return { ...plan, verified: true };
}

export function validateBootstrapPublicationPlan(plan) {
  if (!/^[a-f0-9]{64}$/.test(plan?.sha256 ?? "")) throw new Error("bootstrap publication hash evidence is required");
  if (!plan || !/^[a-z][a-z0-9-]+$/.test(plan.product ?? "")) throw new Error("bootstrap publication product is invalid");
  if (!VERSION.test(plan.bootstrapVersion ?? "")) throw new Error("bootstrap publication version is invalid");
  if (plan.bucket !== "rightapps-downloads") throw new Error("bootstrap publication bucket is not branded public R2");
  if (plan.stableKey !== `${plan.product}/install.ps1`) throw new Error("bootstrap stable key is outside product boundary");
  if (plan.versionedKey !== `${plan.product}/versions/${plan.bootstrapVersion}/install.ps1`) throw new Error("bootstrap versioned key is outside product boundary");
  if (String(plan.stableKey).includes("..") || String(plan.versionedKey).includes("..")) throw new Error("bootstrap key traversal is forbidden");
  return plan;
}

function shQuote(value) {
  return "'" + String(value).replaceAll("'", "'\\''") + "'";
}

function assertSafeSubdir(subdir, label) {
  if (typeof subdir !== "string" || !subdir.trim() || /[\0\r\n]/.test(subdir)) throw new Error(`${label} must be a non-empty single-line relative path`);
  if (isAbsolute(subdir) || /^[A-Za-z]:/.test(subdir) || subdir.split(/[\\/]/).some((part) => !part || part === "." || part === "..")) {
    throw new Error(`${label} must be a contained relative directory path`);
  }
}

function assertStringArgs(values, label) {
  if (!Array.isArray(values) || values.some((value) => typeof value !== "string" || /[\0\r\n]/.test(value))) {
    throw new Error(`${label} must be an array of single-line strings`);
  }
}

function renderPosixArgRunner(fnName, values) {
  if (!values.length) return `${fnName}() { return 0; }`;
  const adds = values.map((value) => `  set -- "$@" "$(rk_expand_arg ${shQuote(value)})"`);
  return [
    `${fnName}() {`,
    '  _rk_exe="$1"',
    "  set --",
    ...adds,
    '  "$_rk_exe" "$@"',
    "}",
  ].join("\n");
}

export function signReleaseManifestPosix({ manifestPath, signaturePath, privateKeyPem, keyId }) {
  if (typeof keyId !== "string" || !keyId.trim()) throw new Error("POSIX manifest signer requires keyId");
  const manifest = readFileSync(manifestPath);
  const sig = cryptoSign("sha256", manifest, privateKeyPem);
  mkdirSync(resolve(dirname(signaturePath)), { recursive: true });
  writeFileSync(signaturePath, sig);
  return { signaturePath: resolve(signaturePath), keyId, signatureSha256: createHash("sha256").update(sig).digest("hex") };
}

export function verifyReleaseManifestPosix({ manifestPath, signaturePath, publicKeyPem }) {
  const manifest = readFileSync(manifestPath);
  const sig = readFileSync(signaturePath);
  const key = createPublicKey(publicKeyPem);
  return cryptoVerify("sha256", manifest, key, sig);
}

function normalizePosixManifestSigners(signers = []) {
  if (!Array.isArray(signers)) throw new Error("acceptedPosixManifestSigners must be an array");
  const seen = new Set();
  return signers.map((signer, index) => {
    if (!signer || typeof signer.id !== "string" || !signer.id.trim() || /[\0\r\n]/.test(signer.id)) {
      throw new Error(`acceptedPosixManifestSigners[${index}].id must be a non-empty single-line string`);
    }
    if (seen.has(signer.id)) throw new Error(`duplicate POSIX manifest signer id: ${signer.id}`);
    seen.add(signer.id);
    if (typeof signer.publicKeyPem !== "string" || !signer.publicKeyPem.includes("-----BEGIN PUBLIC KEY-----") || !signer.publicKeyPem.includes("-----END PUBLIC KEY-----")) {
      throw new Error(`acceptedPosixManifestSigners[${index}].publicKeyPem must be a SPKI PEM public key`);
    }
    const parsedKey = createPublicKey(signer.publicKeyPem);
    if (parsedKey.asymmetricKeyType !== "ec" && parsedKey.asymmetricKeyType !== "rsa") {
      throw new Error(`acceptedPosixManifestSigners[${index}] must use an EC or RSA key compatible with openssl dgst -sha256 (got ${parsedKey.asymmetricKeyType})`);
    }
    const normalizedPem = parsedKey.export({ type: "spki", format: "pem" }).toString().replace(/\r\n/g, "\n").trimEnd() + "\n";
    return { id: signer.id.trim(), publicKeyPem: normalizedPem };
  });
}

function normalizeHealthAssertions({ healthAssertions = null, expectedStatusKind = undefined, expectedStatus = "complete", required = false } = {}) {
  if (healthAssertions === null && (typeof expectedStatusKind !== "string" || !expectedStatusKind)) {
    if (required) throw new Error("expectedStatusKind or product-specific healthAssertions is required");
    return [];
  }
  const assertions = healthAssertions ?? [
    { path: "kind", equals: expectedStatusKind },
    { path: "status", equals: expectedStatus },
  ];
  if (!Array.isArray(assertions) || (!assertions.length && required)) throw new Error("health assertions are required");
  for (const assertion of assertions) {
    if (!assertion || typeof assertion.path !== "string" || !/^[A-Za-z_][A-Za-z0-9_-]*(?:\.(?:[A-Za-z_][A-Za-z0-9_-]*|\d+))*$/.test(assertion.path)) {
      throw new Error("health assertion requires safe JSON path");
    }
    const predicates = [Object.hasOwn(assertion, "equals"), assertion.nonempty === true, Object.hasOwn(assertion, "minCount")].filter(Boolean).length;
    if (predicates !== 1) throw new Error("health assertion requires exactly one equals, nonempty, or minCount predicate");
    if (Object.hasOwn(assertion, "minCount") && (!Number.isSafeInteger(assertion.minCount) || assertion.minCount < 0)) {
      throw new Error("health minCount must be a nonnegative integer");
    }
    if (Object.hasOwn(assertion, "equals") && typeof assertion.equals === "string" && /[\0\r\n]/.test(assertion.equals)) {
      throw new Error("health assertion equals string must be single-line");
    }
  }
  return assertions;
}

function renderPosixHealthValidator(assertions) {
  if (!assertions.length) return "rk_assert_health() { return 0; }";
  const checks = assertions.map((assertion) => {
    if (Object.hasOwn(assertion, "equals")) {
      if (typeof assertion.equals === "string") {
        return `  rk_health_check "$1" ${shQuote(assertion.path)} equals "$(rk_expand_arg ${shQuote(assertion.equals)})" || return 1`;
      }
      return `  rk_health_check "$1" ${shQuote(assertion.path)} equals_raw ${shQuote(String(assertion.equals))} || return 1`;
    }
    if (assertion.nonempty === true) {
      return `  rk_health_check "$1" ${shQuote(assertion.path)} nonempty "" || return 1`;
    }
    return `  rk_health_check "$1" ${shQuote(assertion.path)} minCount ${shQuote(String(assertion.minCount))} || return 1`;
  });
  return ["rk_assert_health() {", ...checks, "}"].join("\n");
}

function renderPosixManifestVerifier(signers) {
  if (!signers.length) {
    return [
      "rk_verify_manifest_trust() {",
      '  [ -n "$MANIFEST_SHA256" ] || rk_die "Release manifest signature or --manifest-sha256 is required"',
      '  _pin="$(printf "%s" "$MANIFEST_SHA256" | tr \'A-F\' \'a-f\')"',
      '  printf "%s" "$_pin" | awk \'/^[a-f0-9]{64}$/ { ok=1 } END { exit ok ? 0 : 1 }\' || rk_die "Invalid --manifest-sha256 digest"',
      '  [ "$(rk_sha256 "$MANIFEST_PATH")" = "$_pin" ] || rk_die "Release manifest checksum mismatch"',
      "}",
    ].join("\n");
  }
  const verifySteps = signers.map((signer, index) => {
    const pemB64 = Buffer.from(signer.publicKeyPem, "utf8").toString("base64");
    return [
      `  _pem="$WORK/manifest-signer-${index}.pem"`,
      `  printf '%s' ${shQuote(pemB64)} | openssl base64 -d -A > "$_pem" 2>/dev/null || rk_die "Could not decode pinned manifest signer key"`,
      `  if openssl dgst -sha256 -verify "$_pem" -signature "$MANIFEST_SIG_PATH" "$MANIFEST_PATH" >/dev/null 2>&1; then _verified=1; fi`,
    ].join("\n");
  });
  return [
    "rk_verify_manifest_trust() {",
    '  command -v openssl >/dev/null 2>&1 || rk_die "openssl is required to verify release manifest signature"',
    '  MANIFEST_SIG_PATH="$WORK/release-manifest.sig"',
    '  rk_receive "release-manifest.sig" "$MANIFEST_SIG_PATH"',
    "  _verified=0",
    ...verifySteps,
    '  [ "$_verified" -eq 1 ] || rk_die "Release manifest signature is invalid"',
    '  if [ -n "$MANIFEST_SHA256" ]; then',
    '    _pin="$(printf "%s" "$MANIFEST_SHA256" | tr \'A-F\' \'a-f\')"',
    '    printf "%s" "$_pin" | awk \'/^[a-f0-9]{64}$/ { ok=1 } END { exit ok ? 0 : 1 }\' || rk_die "Invalid --manifest-sha256 digest"',
    '    [ "$(rk_sha256 "$MANIFEST_PATH")" = "$_pin" ] || rk_die "Release manifest checksum mismatch"',
    "  fi",
    "}",
  ].join("\n");
}

const POSIX_JSON_AWK = String.raw`
function skip_ws() {
  while (pos <= n) {
    c = substr(doc, pos, 1)
    if (c == " " || c == "\t" || c == "\r" || c == "\n") pos++
    else break
  }
}
function read_str(    out, ch, esc) {
  if (substr(doc, pos, 1) != "\"") { err = 1; return "" }
  pos++
  out = ""
  while (pos <= n) {
    ch = substr(doc, pos, 1)
    if (ch == "\"") { pos++; return out }
    if (ch == "\\") {
      pos++
      if (pos > n) { err = 1; return "" }
      esc = substr(doc, pos, 1)
      if (esc == "\"" || esc == "\\" || esc == "/") out = out esc
      else if (esc == "n") out = out "\n"
      else if (esc == "r") out = out "\r"
      else if (esc == "t") out = out "\t"
      else out = out esc
      pos++
    } else {
      out = out ch
      pos++
    }
  }
  err = 1
  return ""
}
function read_bare(    start, ch) {
  skip_ws()
  start = pos
  while (pos <= n) {
    ch = substr(doc, pos, 1)
    if (ch == "," || ch == "}" || ch == "]" || ch == " " || ch == "\t" || ch == "\r" || ch == "\n") break
    pos++
  }
  return substr(doc, start, pos - start)
}
function skip_val(    ch) {
  skip_ws()
  ch = substr(doc, pos, 1)
  if (ch == "\"") { read_str(); return }
  if (ch == "{") {
    pos++; skip_ws()
    if (substr(doc, pos, 1) == "}") { pos++; return }
    while (pos <= n && !err) {
      skip_ws(); read_str(); skip_ws()
      if (substr(doc, pos, 1) != ":") { err = 1; return }
      pos++; skip_val(); skip_ws()
      ch = substr(doc, pos, 1)
      if (ch == ",") { pos++; continue }
      if (ch == "}") { pos++; return }
      err = 1; return
    }
    return
  }
  if (ch == "[") {
    pos++; skip_ws()
    if (substr(doc, pos, 1) == "]") { pos++; return }
    while (pos <= n && !err) {
      skip_val(); skip_ws()
      ch = substr(doc, pos, 1)
      if (ch == ",") { pos++; continue }
      if (ch == "]") { pos++; return }
      err = 1; return
    }
    return
  }
  read_bare()
}
function nav_path(jpath,    nseg, segs, si, seg, ch, k, idx, ai, found) {
  nseg = split(jpath, segs, ".")
  for (si = 1; si <= nseg; si++) {
    seg = segs[si]
    skip_ws()
    ch = substr(doc, pos, 1)
    if (ch == "{") {
      pos++; skip_ws(); found = 0
      while (pos <= n && !err) {
        skip_ws()
        if (substr(doc, pos, 1) == "}") break
        k = read_str(); skip_ws()
        if (substr(doc, pos, 1) != ":") { err = 1; return 0 }
        pos++; skip_ws()
        if (k == seg) { found = 1; break }
        skip_val(); skip_ws()
        if (substr(doc, pos, 1) == ",") pos++
      }
      if (!found || err) return 0
    } else if (ch == "[" && seg ~ /^[0-9]+$/) {
      idx = seg + 0
      pos++; skip_ws(); ai = 0; found = 0
      if (substr(doc, pos, 1) == "]") return 0
      while (pos <= n && !err) {
        skip_ws()
        if (ai == idx) { found = 1; break }
        skip_val(); skip_ws()
        ai++
        if (substr(doc, pos, 1) == ",") { pos++; continue }
        break
      }
      if (!found || err) return 0
    } else {
      return 0
    }
  }
  return 1
}
{ doc = doc $0 "\n" }
END {
  n = length(doc); pos = 1; err = 0
  skip_ws()
  if (mode == "health") {
    expect = ENVIRON["RK_EXPECT"]
    if (!nav_path(key)) exit 1
    skip_ws()
    ch = substr(doc, pos, 1)
    if (pred == "equals") {
      if (ch != "\"") exit 1
      v = read_str(); if (err) exit 1
      exit (v == expect) ? 0 : 1
    }
    if (pred == "equals_raw") {
      if (ch == "\"") exit 1
      v = read_bare(); if (err) exit 1
      exit (v == expect) ? 0 : 1
    }
    if (pred == "nonempty") {
      if (ch == "\"") {
        v = read_str(); if (err) exit 1
        gsub(/^[ \t\r\n]+|[ \t\r\n]+$/, "", v)
        exit (length(v) > 0) ? 0 : 1
      }
      if (ch == "{" || ch == "[") exit 0
      v = read_bare(); if (err) exit 1
      exit (v != "" && v != "null") ? 0 : 1
    }
    if (pred == "minCount") {
      if (ch != "[") exit 1
      pos++; skip_ws(); cnt = 0
      if (substr(doc, pos, 1) != "]") {
        while (pos <= n && !err) {
          skip_val(); skip_ws(); cnt++
          if (substr(doc, pos, 1) == ",") { pos++; continue }
          if (substr(doc, pos, 1) == "]") { pos++; break }
          exit 1
        }
      }
      if (err) exit 1
      exit (cnt >= (expect + 0)) ? 0 : 1
    }
    exit 1
  }
  if (substr(doc, pos, 1) != "{") exit 1
  pos++; skip_ws()
  if (mode == "top") {
    while (pos <= n && !err) {
      skip_ws()
      if (substr(doc, pos, 1) == "}") break
      k = read_str(); skip_ws()
      if (substr(doc, pos, 1) != ":") exit 1
      pos++; skip_ws()
      if (k == key && substr(doc, pos, 1) == "\"") {
        v = read_str(); if (err) exit 1
        printf "%s\n", v; exit 0
      }
      skip_val(); skip_ws()
      if (substr(doc, pos, 1) == ",") pos++
    }
    exit 1
  }
  if (mode == "map") {
    while (pos <= n && !err) {
      skip_ws()
      if (substr(doc, pos, 1) == "}") break
      k = read_str(); skip_ws()
      if (substr(doc, pos, 1) != ":") exit 1
      pos++; skip_ws()
      if (k == parent && substr(doc, pos, 1) == "{") {
        pos++; skip_ws()
        while (pos <= n && !err) {
          skip_ws()
          if (substr(doc, pos, 1) == "}") exit 1
          mk = read_str(); skip_ws()
          if (substr(doc, pos, 1) != ":") exit 1
          pos++; skip_ws()
          if (mk == subkey && substr(doc, pos, 1) == "\"") {
            mv = read_str(); if (err) exit 1
            printf "%s\n", mv; exit 0
          }
          skip_val(); skip_ws()
          if (substr(doc, pos, 1) == ",") pos++
        }
        exit 1
      }
      skip_val(); skip_ws()
      if (substr(doc, pos, 1) == ",") pos++
    }
    exit 1
  }
  if (mode == "asset") {
    matches = 0; found_val = ""; found_has = 0
    while (pos <= n && !err) {
      skip_ws()
      if (substr(doc, pos, 1) == "}") break
      k = read_str(); skip_ws()
      if (substr(doc, pos, 1) != ":") exit 1
      pos++; skip_ws()
      if (k == "assets" && substr(doc, pos, 1) == "[") {
        pos++; skip_ws()
        while (pos <= n && !err) {
          skip_ws()
          if (substr(doc, pos, 1) == "]") break
          if (substr(doc, pos, 1) != "{") exit 1
          pos++; skip_ws()
          delete obj
          while (pos <= n && !err) {
            skip_ws()
            if (substr(doc, pos, 1) == "}") { pos++; break }
            fk = read_str(); skip_ws()
            if (substr(doc, pos, 1) != ":") exit 1
            pos++; skip_ws()
            if (substr(doc, pos, 1) == "\"") obj[fk] = read_str()
            else skip_val()
            skip_ws()
            if (substr(doc, pos, 1) == ",") pos++
          }
          if (obj["target"] == target) {
            matches++
            if (subkey in obj) { found_val = obj[subkey]; found_has = 1 }
          }
          skip_ws()
          if (substr(doc, pos, 1) == ",") pos++
        }
        if (matches == 0) exit 1
        if (matches > 1) exit 2
        if (!found_has) exit 1
        printf "%s\n", found_val; exit 0
      }
      skip_val(); skip_ws()
      if (substr(doc, pos, 1) == ",") pos++
    }
    exit 1
  }
  exit 1
}
`.trim();

export function renderPosixBootstrap({
  product,
  repository,
  bootstrapVersion,
  installRootSubdir,
  executablePath,
  acceptedPosixManifestSigners = [],
  macosTeamId = null,
  preflightArgs = [],
  postSwapArgs = [],
  statusArgs = [],
  expectedStatusKind = undefined,
  expectedStatus = "complete",
  healthAssertions = null,
  allowLocalReleaseRoot = false,
}) {
  if (!/^[a-z][a-z0-9-]+$/.test(product ?? "")) throw new Error("invalid product");
  if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repository ?? "")) throw new Error("invalid GitHub repository");
  if (!VERSION.test(bootstrapVersion ?? "")) throw new Error("invalid bootstrap version");
  if (typeof allowLocalReleaseRoot !== "boolean") throw new Error("allowLocalReleaseRoot must be boolean");
  if (macosTeamId !== null && (typeof macosTeamId !== "string" || !/^[A-Z0-9]{10}$/.test(macosTeamId))) {
    throw new Error("macosTeamId must be a 10-character Apple TeamIdentifier");
  }
  assertSafeSubdir(installRootSubdir, "installRootSubdir");
  assertRelativeFile(executablePath, "executable path");
  assertStringArgs(preflightArgs, "preflightArgs");
  assertStringArgs(postSwapArgs, "postSwapArgs");
  assertStringArgs(statusArgs, "statusArgs");
  const normalizedSigners = normalizePosixManifestSigners(acceptedPosixManifestSigners);
  const assertions = normalizeHealthAssertions({ healthAssertions, expectedStatusKind, expectedStatus, required: statusArgs.length > 0 });
  if (assertions.length && !statusArgs.length) throw new Error("healthAssertions/expectedStatusKind on POSIX bootstrap requires statusArgs");
  const normalizedSubdir = installRootSubdir.replaceAll("\\", "/");
  const normalizedExe = executablePath.replaceAll("\\", "/");
  const productEnvPrefix = product.toUpperCase().replace(/[^A-Z0-9]/g, "_");
  const contract = {
    schemaVersion: 1,
    generator: "rightkit-direct-bootstrap-posix",
    product,
    repository,
    bootstrapVersion,
    installRootSubdir: normalizedSubdir,
    executablePath: normalizedExe,
    ...(normalizedSigners.length ? { acceptedPosixManifestSigners: normalizedSigners } : {}),
    ...(macosTeamId ? { macosTeamId } : {}),
    preflightArgs,
    ...(postSwapArgs.length ? { postSwapArgs } : {}),
    statusArgs,
    ...(assertions.length ? { healthAssertions: assertions } : {}),
    ...(allowLocalReleaseRoot ? { allowLocalReleaseRoot: true } : {}),
  };
  contract.contractSha256 = createHash("sha256").update(canonicalJson(contract)).digest("hex");
  const contractB64 = Buffer.from(JSON.stringify(contract)).toString("base64");
  const lines = [
    "#!/bin/sh",
    "# rightkit-direct-bootstrap-posix:v1",
    "# generated contract: generator=rightkit-direct-bootstrap-posix contractSha256-bound",
    "set -eu",
    `CONTRACT_B64=${shQuote(contractB64)}`,
    `PRODUCT=${shQuote(product)}`,
    `REPOSITORY=${shQuote(repository)}`,
    `BOOTSTRAP_VERSION=${shQuote(bootstrapVersion)}`,
    `INSTALL_SUBDIR=${shQuote(normalizedSubdir)}`,
    `DEFAULT_EXEC_PATH=${shQuote(normalizedExe)}`,
    `MACOS_TEAM_ID=${shQuote(macosTeamId ?? "")}`,
    `VERSION="\${${productEnvPrefix}_VERSION:-}"`,
    'ROOT_ARG=""',
    'ALLOW_DOWNGRADE=0',
    'NON_INTERACTIVE=0',
    'NO_POST_SWAP=0',
    'MANIFEST_SHA256="${RIGHTKIT_MANIFEST_SHA256:-}"',
    ...(allowLocalReleaseRoot ? ['RELEASE_ROOT=""'] : []),
    'rk_die() { printf "%s: %s\\n" "$PRODUCT" "$1" >&2; exit 1; }',
    "while [ $# -gt 0 ]; do",
    '  case "$1" in',
    '    --version) [ $# -ge 2 ] || rk_die "--version requires a value"; VERSION="$2"; shift 2 ;;',
    '    --root) [ $# -ge 2 ] || rk_die "--root requires a value"; ROOT_ARG="$2"; shift 2 ;;',
    '    --manifest-sha256) [ $# -ge 2 ] || rk_die "--manifest-sha256 requires a value"; MANIFEST_SHA256="$2"; shift 2 ;;',
    '    --allow-downgrade) ALLOW_DOWNGRADE=1; shift ;;',
    '    --non-interactive) NON_INTERACTIVE=1; shift ;;',
    '    --no-post-swap) NO_POST_SWAP=1; shift ;;',
    ...(allowLocalReleaseRoot ? ['    --release-root) [ $# -ge 2 ] || rk_die "--release-root requires a value"; RELEASE_ROOT="$2"; shift 2 ;;'] : []),
    '    -h|--help) printf "Usage: install.sh [--version X.Y.Z] [--root DIR] [--allow-downgrade] [--non-interactive] [--no-post-swap] [--manifest-sha256 HEX]%s\\n" ' + shQuote(allowLocalReleaseRoot ? " [--release-root DIR]" : "") + "; exit 0 ;;",
    '    *) rk_die "Unknown argument: $1" ;;',
    "  esac",
    "done",
    'if [ "$NON_INTERACTIVE" -eq 1 ]; then export RIGHTKIT_NON_INTERACTIVE=1; fi',
    'rk_sha256() {',
    '  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk \'{print tolower($1)}\'',
    '  elif command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1" | awk \'{print tolower($1)}\'',
    '  else rk_die "sha256sum or shasum is required"; fi',
    "}",
    'rk_semver_valid() { printf "%s" "$1" | awk \'/^(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)$/ { ok=1 } END { exit ok ? 0 : 1 }\'; }',
    'rk_semver_lt() { awk -v a="$1" -v b="$2" \'BEGIN { split(a,pa,"."); split(b,pb,"."); for (i=1;i<=3;i++) { va=pa[i]+0; vb=pb[i]+0; if (va<vb) exit 0; if (va>vb) exit 1 } exit 1 }\'; }',
    'rk_json() { _m="$1"; _f="$2"; _a="$3"; _b="${4:-}"; _p="${5:-}"; awk -v mode="$_m" -v key="$_a" -v parent="$_a" -v target="$_a" -v subkey="$_b" -v pred="$_p" ' + shQuote(POSIX_JSON_AWK) + ' "$_f"; }',
    'rk_health_check() { RK_EXPECT="$4" rk_json health "$1" "$2" "" "$3"; }',
    'rk_expand_arg() {',
    '  RK_VAL="$1" RK_CUR="$CURRENT" RK_ROOT="$INSTALL_ROOT" RK_VROOT="$ACTIVE_VERSION_ROOT" RK_VER="$ACTIVE_VERSION" \\',
    '  awk \'BEGIN { s=ENVIRON["RK_VAL"]; out=""; while (length(s)>0) { if (substr(s,1,9)=="{current}") { out=out ENVIRON["RK_CUR"]; s=substr(s,10) } else if (substr(s,1,13)=="{installRoot}") { out=out ENVIRON["RK_ROOT"]; s=substr(s,14) } else if (substr(s,1,13)=="{versionRoot}") { out=out ENVIRON["RK_VROOT"]; s=substr(s,14) } else if (substr(s,1,9)=="{version}") { out=out ENVIRON["RK_VER"]; s=substr(s,10) } else { out=out substr(s,1,1); s=substr(s,2) } } printf "%s", out }\'',
    "}",
    'rk_fetch_url() {',
    '  _url="$1"; _dest="$2"',
    '  if [ -n "${GITHUB_TOKEN:-}" ]; then',
    '    case "$GITHUB_TOKEN" in *"$NL"*) rk_die "Invalid GITHUB_TOKEN" ;; esac',
    "  fi",
    '  if command -v curl >/dev/null 2>&1; then',
    '    if [ -n "${GITHUB_TOKEN:-}" ]; then',
    '      _cfg="$WORK/curl-auth.cfg"',
    '      (umask 077; _esc="$(printf "%s" "$GITHUB_TOKEN" | sed \'s/\\\\/\\\\\\\\/g; s/"/\\\\"/g\')"; printf \'header = "Authorization: Bearer %s"\\n\' "$_esc" > "$_cfg")',
    '      curl -fsSL --connect-timeout 10 -K "$_cfg" -o "$_dest" "$_url"',
    '    else curl -fsSL --connect-timeout 10 -o "$_dest" "$_url"; fi',
    '  elif command -v wget >/dev/null 2>&1; then',
    '    if [ -n "${GITHUB_TOKEN:-}" ]; then',
    '      _cfg="$WORK/wget-auth.rc"',
    '      (umask 077; printf \'header = Authorization: Bearer %s\\n\' "$GITHUB_TOKEN" > "$_cfg")',
    '      WGETRC="$_cfg" wget -q -T 20 -O "$_dest" "$_url"',
    '    else wget -q -T 20 -O "$_dest" "$_url"; fi',
    '  else rk_die "curl or wget is required"; fi',
    "}",
    "NL='\n'",
    renderPosixManifestVerifier(normalizedSigners),
    renderPosixArgRunner("rk_run_preflight", preflightArgs),
    renderPosixArgRunner("rk_run_post_swap", postSwapArgs),
    renderPosixArgRunner("rk_run_status", statusArgs),
    renderPosixHealthValidator(assertions),
    'OS_NAME="$(uname -s)"',
    'ARCH_NAME="$(uname -m)"',
    'case "$OS_NAME:$ARCH_NAME" in',
    '  Darwin:arm64|Darwin:aarch64) TARGET="macos-arm64" ;;',
    '  Darwin:x86_64) TARGET="macos-x86_64" ;;',
    '  Linux:x86_64|Linux:amd64) TARGET="linux-x86_64" ;;',
    '  Linux:aarch64|Linux:arm64) TARGET="linux-arm64" ;;',
    '  *) rk_die "Unsupported platform/architecture: $OS_NAME/$ARCH_NAME" ;;',
    "esac",
    'if [ -n "$ROOT_ARG" ]; then INSTALL_ROOT="$ROOT_ARG"',
    'elif [ "$OS_NAME" = "Darwin" ]; then INSTALL_ROOT="$HOME/Library/Application Support/$INSTALL_SUBDIR"',
    'else INSTALL_ROOT="${XDG_DATA_HOME:-$HOME/.local/share}/$INSTALL_SUBDIR"; fi',
    'mkdir -p "$INSTALL_ROOT/versions"',
    'INSTALL_ROOT="$(cd "$INSTALL_ROOT" && pwd -P)"',
    'VERSIONS_DIR="$INSTALL_ROOT/versions"',
    'CURRENT="$INSTALL_ROOT/current"',
    'TMP_BASE="${TMPDIR:-/tmp}"',
    'TMP_BASE="${TMP_BASE%/}"',
    'WORK="$(mktemp -d "${TMP_BASE:-/tmp}/${PRODUCT}-install.XXXXXX")"',
    'rk_cleanup() { if [ -n "${WORK:-}" ] && [ -d "$WORK" ]; then rm -rf "$WORK"; fi; }',
    "trap rk_cleanup EXIT",
    "trap 'rk_cleanup; exit 130' INT",
    "trap 'rk_cleanup; exit 143' TERM",
    ...(allowLocalReleaseRoot ? [
      'LOCAL_RELEASE_ROOT=""',
      'if [ -n "$RELEASE_ROOT" ]; then',
      '  [ -d "$RELEASE_ROOT" ] || rk_die "Local release root is missing"',
      '  LOCAL_RELEASE_ROOT="$(cd "$RELEASE_ROOT" && pwd -P)"',
      "fi",
      'rk_receive() {',
      '  _name="$1"; _dest="$2"',
      '  case "$_name" in ""|*/*|..|.) rk_die "Invalid release file name: $_name" ;; esac',
      '  if [ -n "$LOCAL_RELEASE_ROOT" ]; then',
      '    _src="$LOCAL_RELEASE_ROOT/$_name"',
      '    [ -f "$_src" ] || rk_die "Local release asset is missing: $_name"',
      '    _src_real="$(cd "$(dirname "$_src")" && pwd -P)/$(basename "$_src")"',
      '    case "$_src_real" in "$LOCAL_RELEASE_ROOT"/*) ;; *) rk_die "Local release asset escapes root: $_name" ;; esac',
      '    cp "$_src" "$_dest"',
      '  else',
      '    rk_fetch_url "$RELEASE_BASE/$_name" "$_dest"',
      "  fi",
      "}",
      'if [ -z "$VERSION" ] && [ -z "$LOCAL_RELEASE_ROOT" ]; then',
      '  LATEST_JSON="$WORK/latest.json"',
      '  rk_fetch_url "https://api.github.com/repos/$REPOSITORY/releases/latest" "$LATEST_JSON"',
      '  VERSION="$(rk_json top "$LATEST_JSON" tag_name | sed \'s/^v//\')" || rk_die "Could not resolve latest release version"',
      "fi",
      'if [ -n "$VERSION" ]; then rk_semver_valid "$VERSION" || rk_die "Invalid stable release version"; fi',
      'RELEASE_BASE=""',
      'if [ -n "$VERSION" ]; then RELEASE_BASE="https://github.com/$REPOSITORY/releases/download/v$VERSION"; fi',
    ] : [
      'rk_receive() {',
      '  _name="$1"; _dest="$2"',
      '  case "$_name" in ""|*/*|..|.) rk_die "Invalid release file name: $_name" ;; esac',
      '  rk_fetch_url "$RELEASE_BASE/$_name" "$_dest"',
      "}",
      'if [ -z "$VERSION" ]; then',
      '  LATEST_JSON="$WORK/latest.json"',
      '  rk_fetch_url "https://api.github.com/repos/$REPOSITORY/releases/latest" "$LATEST_JSON"',
      '  VERSION="$(rk_json top "$LATEST_JSON" tag_name | sed \'s/^v//\')" || rk_die "Could not resolve latest release version"',
      "fi",
      'rk_semver_valid "$VERSION" || rk_die "Invalid stable release version"',
      'RELEASE_BASE="https://github.com/$REPOSITORY/releases/download/v$VERSION"',
    ]),
    'MANIFEST_PATH="$WORK/release-manifest.json"',
    'CHECKSUMS_PATH="$WORK/checksums.json"',
    'rk_receive "release-manifest.json" "$MANIFEST_PATH"',
    "rk_verify_manifest_trust",
    'M_PRODUCT="$(rk_json top "$MANIFEST_PATH" product)" || rk_die "Release manifest missing product"',
    'M_VERSION="$(rk_json top "$MANIFEST_PATH" version)" || rk_die "Release manifest missing version"',
    'M_TAG="$(rk_json top "$MANIFEST_PATH" tag)" || rk_die "Release manifest missing tag"',
    'M_MIN_BOOT="$(rk_json top "$MANIFEST_PATH" minimumBootstrapVersion)" || rk_die "Release manifest missing minimumBootstrapVersion"',
    'M_CS_SHA="$(rk_json top "$MANIFEST_PATH" checksumsSha256)" || rk_die "Release manifest missing checksumsSha256"',
    ...(allowLocalReleaseRoot ? [
      'if [ -z "$VERSION" ]; then VERSION="$M_VERSION"; fi',
      'rk_semver_valid "$VERSION" || rk_die "Invalid stable release version"',
      'RELEASE_BASE="https://github.com/$REPOSITORY/releases/download/v$VERSION"',
    ] : []),
    '[ "$M_PRODUCT" = "$PRODUCT" ] && [ "$M_VERSION" = "$VERSION" ] && [ "$M_TAG" = "v$VERSION" ] || rk_die "Release identity mismatch"',
    'if rk_semver_lt "$BOOTSTRAP_VERSION" "$M_MIN_BOOT"; then rk_die "Bootstrap update required"; fi',
    'PRIOR_VERSION=""',
    'if [ -f "$CURRENT/.rightkit-release-version" ]; then PRIOR_VERSION="$(tr -d \'\\r\\n\' < "$CURRENT/.rightkit-release-version")"; fi',
    'if [ -n "$PRIOR_VERSION" ] && rk_semver_valid "$PRIOR_VERSION" && [ "$ALLOW_DOWNGRADE" -eq 0 ] && rk_semver_lt "$VERSION" "$PRIOR_VERSION"; then',
    '  rk_die "Downgrade requires --allow-downgrade"',
    "fi",
    'ASSET_NAME="$(rk_json asset "$MANIFEST_PATH" "$TARGET" name)" || rk_die "Release has no unique exact target"',
    'ASSET_URL="$(rk_json asset "$MANIFEST_PATH" "$TARGET" url)" || rk_die "Release asset missing url"',
    'ASSET_SHA="$(rk_json asset "$MANIFEST_PATH" "$TARGET" sha256)" || rk_die "Release asset missing sha256"',
    'ASSET_EXE="$(rk_json asset "$MANIFEST_PATH" "$TARGET" executablePath)" || rk_die "Release asset missing executablePath"',
    'ASSET_SIG_POLICY="$(rk_json asset "$MANIFEST_PATH" "$TARGET" nativeSignaturePolicy)" || rk_die "Release asset missing nativeSignaturePolicy"',
    'PROV_NAME="$(rk_json asset "$MANIFEST_PATH" "$TARGET" provenanceName)" || rk_die "Release asset missing provenanceName"',
    'PROV_URL="$(rk_json asset "$MANIFEST_PATH" "$TARGET" provenanceUrl)" || rk_die "Release asset missing provenanceUrl"',
    'PROV_SHA="$(rk_json asset "$MANIFEST_PATH" "$TARGET" provenanceSha256)" || rk_die "Release asset missing provenanceSha256"',
    'SBOM_NAME="$(rk_json asset "$MANIFEST_PATH" "$TARGET" sbomName)" || rk_die "Release asset missing sbomName"',
    'SBOM_URL="$(rk_json asset "$MANIFEST_PATH" "$TARGET" sbomUrl)" || rk_die "Release asset missing sbomUrl"',
    'SBOM_SHA="$(rk_json asset "$MANIFEST_PATH" "$TARGET" sbomSha256)" || rk_die "Release asset missing sbomSha256"',
    'case "$ASSET_NAME" in *.tar.gz) ;; *) rk_die "POSIX release archive must be .tar.gz" ;; esac',
    'case "$ASSET_EXE" in ""|/*|*../*|*/..|..) rk_die "Invalid executable path in manifest" ;; esac',
    '[ "$ASSET_URL" = "$RELEASE_BASE/$ASSET_NAME" ] || rk_die "Asset URL is not exact immutable GitHub release URL"',
    '[ "$PROV_URL" = "$RELEASE_BASE/$PROV_NAME" ] && [ "$SBOM_URL" = "$RELEASE_BASE/$SBOM_NAME" ] || rk_die "Bound evidence URL mismatch"',
    'case "$TARGET" in',
    '  macos-*) [ "$ASSET_SIG_POLICY" = "developer-id-notarized" ] || rk_die "macOS asset must require developer-id-notarized" ;;',
    '  linux-*) [ "$ASSET_SIG_POLICY" = "manifest-sha256-only" ] || rk_die "Linux asset must require manifest-sha256-only" ;;',
    "esac",
    'rk_receive "checksums.json" "$CHECKSUMS_PATH"',
    '[ "$(rk_sha256 "$CHECKSUMS_PATH")" = "$M_CS_SHA" ] || rk_die "checksums.json is not manifest-bound"',
    '[ "$(rk_json map "$CHECKSUMS_PATH" assets "$ASSET_NAME")" = "$ASSET_SHA" ] || rk_die "Asset checksum differs from bound checksums"',
    '[ "$(rk_json map "$CHECKSUMS_PATH" assets "$PROV_NAME")" = "$PROV_SHA" ] && [ "$(rk_json map "$CHECKSUMS_PATH" assets "$SBOM_NAME")" = "$SBOM_SHA" ] || rk_die "Bound provenance/SBOM checksums are missing"',
    'ARCHIVE_PATH="$WORK/$ASSET_NAME"',
    'PROV_PATH="$WORK/$PROV_NAME"',
    'SBOM_PATH="$WORK/$SBOM_NAME"',
    'rk_receive "$ASSET_NAME" "$ARCHIVE_PATH"',
    '[ "$(rk_sha256 "$ARCHIVE_PATH")" = "$ASSET_SHA" ] || rk_die "Archive checksum mismatch"',
    'rk_receive "$PROV_NAME" "$PROV_PATH"',
    '[ "$(rk_sha256 "$PROV_PATH")" = "$PROV_SHA" ] || rk_die "Provenance checksum mismatch"',
    'rk_receive "$SBOM_NAME" "$SBOM_PATH"',
    '[ "$(rk_sha256 "$SBOM_PATH")" = "$SBOM_SHA" ] || rk_die "SBOM checksum mismatch"',
    'tar -tzf "$ARCHIVE_PATH" | awk \'{ if ($0 == "" || substr($0, 1, 1) == "/") exit 1; n = split($0, p, "/"); for (i = 1; i <= n; i++) if (p[i] == "..") exit 1 }\' || rk_die "Archive path escapes staging root"',
    'tar -tvzf "$ARCHIVE_PATH" | awk \'{ t = substr($1, 1, 1); if (t != "-" && t != "d") exit 1; if (index($0, " link to ") > 0 || index($0, " -> ") > 0) exit 1 }\' || rk_die "Archive link or special entry is refused"',
    'STAGE="$WORK/stage"; mkdir -p "$STAGE"',
    'tar -xzf "$ARCHIVE_PATH" -C "$STAGE"',
    'STAGE_REAL="$(cd "$STAGE" && pwd -P)"',
    'if [ -n "$(find "$STAGE_REAL" -type l)" ]; then rk_die "Archive link or special entry is refused"; fi',
    'STAGE_EXE="$STAGE_REAL/$ASSET_EXE"',
    '[ -f "$STAGE_EXE" ] || rk_die "Release executable missing"',
    '[ -x "$STAGE_EXE" ] || rk_die "Release executable is not executable"',
    'case "$TARGET" in',
    "  macos-*)",
    '    codesign --verify --strict "$STAGE_EXE" >/dev/null 2>&1 || rk_die "Native macOS signature is invalid"',
    '    CS_INFO="$(codesign --display --verbose=2 "$STAGE_EXE" 2>&1)" || rk_die "Native macOS signature inspection failed"',
    '    printf "%s\\n" "$CS_INFO" | grep -q \'Signature=adhoc\' && rk_die "Ad-hoc macOS signature is refused"',
    '    printf "%s\\n" "$CS_INFO" | grep -q \'Authority=Developer ID Application:\' || rk_die "macOS binary lacks Developer ID Application authority"',
    '    printf "%s\\n" "$CS_INFO" | grep -q \'(runtime)\' || rk_die "macOS binary lacks hardened runtime flag"',
    '    printf "%s\\n" "$CS_INFO" | grep -q \'^Timestamp=\' || rk_die "macOS binary lacks secure Apple timestamp"',
    '    if [ -n "$MACOS_TEAM_ID" ]; then printf "%s\\n" "$CS_INFO" | grep -q "^TeamIdentifier=$MACOS_TEAM_ID$" || rk_die "macOS binary TeamIdentifier mismatch"; fi',
    '    SPCTL_INFO="$(spctl -a -vv --type execute "$STAGE_EXE" 2>&1 || true)"',
    '    printf "%s\\n" "$SPCTL_INFO" | grep -q \'source=Unnotarized Developer ID\' && rk_die "macOS binary is not notarized by Apple"',
    '    printf "%s\\n" "$SPCTL_INFO" | grep -qE \'source=Notarized Developer ID|the code is valid but does not seem to be an app\' || rk_die "Native macOS notarization check failed"',
    "    ;;",
    "esac",
    'printf "%s\\n" "$VERSION" > "$STAGE_REAL/.rightkit-release-version"',
    'STAGING_DIR="$VERSIONS_DIR/.$VERSION.staging.$$"',
    'TARGET_DIR="$VERSIONS_DIR/$VERSION"',
    'REPLACED_DIR="$VERSIONS_DIR/.$VERSION.replaced.$$"',
    'PRIOR_LINK=""',
    'PRIOR_DIR=""',
    'if [ -L "$CURRENT" ]; then PRIOR_LINK="$(readlink "$CURRENT")"; fi',
    'rm -rf "$STAGING_DIR" "$REPLACED_DIR"',
    'mv "$STAGE_REAL" "$STAGING_DIR"',
    'if [ -e "$TARGET_DIR" ]; then mv "$TARGET_DIR" "$REPLACED_DIR"; fi',
    'mv "$STAGING_DIR" "$TARGET_DIR"',
    'if [ -d "$CURRENT" ] && [ ! -L "$CURRENT" ]; then',
    '  PRIOR_DIR="$INSTALL_ROOT/current.previous.$$"',
    '  mv "$CURRENT" "$PRIOR_DIR"',
    "fi",
    'ln -sfn "versions/$VERSION" "$CURRENT"',
    'ACTIVE_VERSION="$VERSION"',
    'ACTIVE_VERSION_ROOT="$TARGET_DIR"',
    'STABLE_EXE="$CURRENT/$ASSET_EXE"',
    'rk_rollback() {',
    '  _reason="$1"',
    '  if [ -n "$PRIOR_LINK" ]; then ln -sfn "$PRIOR_LINK" "$CURRENT"',
    '  elif [ -n "$PRIOR_DIR" ] && [ -e "$PRIOR_DIR" ]; then rm -f "$CURRENT"; mv "$PRIOR_DIR" "$CURRENT"',
    '  else rm -f "$CURRENT"; fi',
    '  rm -rf "$TARGET_DIR"',
    '  if [ -e "$REPLACED_DIR" ]; then mv "$REPLACED_DIR" "$TARGET_DIR"; fi',
    '  if [ -n "$PRIOR_VERSION" ] && [ "$NO_POST_SWAP" -eq 0 ] && [ -x "$CURRENT/$DEFAULT_EXEC_PATH" ]; then',
    '    ACTIVE_VERSION="$PRIOR_VERSION"',
    '    ACTIVE_VERSION_ROOT="$(cd "$CURRENT" && pwd -P)"',
    '    rk_run_post_swap "$CURRENT/$DEFAULT_EXEC_PATH" || printf "%s: warning: rollback post-swap failed\\n" "$PRODUCT" >&2',
    "  fi",
    '  rk_die "$_reason"',
    "}",
    'rk_run_preflight "$STABLE_EXE" || rk_rollback "Activation preflight failed"',
    'if [ "$NO_POST_SWAP" -eq 0 ]; then rk_run_post_swap "$STABLE_EXE" || rk_rollback "Post-swap hook failed"; fi',
    ...(statusArgs.length ? [
      'HEALTH_OUT="$WORK/health.json"',
      'rk_run_status "$STABLE_EXE" > "$HEALTH_OUT" || rk_rollback "Health status command failed"',
      'rk_assert_health "$HEALTH_OUT" || rk_rollback "Health assertion failed"',
    ] : []),
    'if [ -e "$REPLACED_DIR" ]; then rm -rf "$REPLACED_DIR"; fi',
    'if [ -n "$PRIOR_DIR" ] && [ -e "$PRIOR_DIR" ]; then rm -rf "$PRIOR_DIR"; fi',
    'printf "%s %s installed at %s\\n" "$PRODUCT" "$VERSION" "$CURRENT"',
  ];
  const body = `${lines.join("\n")}\n`;
  const sourceSha256 = createHash("sha256").update(body).digest("hex");
  return `${body}# source-sha256:${sourceSha256}\n`;
}

export function validatePosixBootstrap(script, expected = {}) {
  const required = [
    "#!/bin/sh",
    "# rightkit-direct-bootstrap-posix:v1",
    "generator=rightkit-direct-bootstrap-posix",
    "rk_verify_manifest_trust",
    "checksums.json is not manifest-bound",
    "Archive checksum mismatch",
    "Provenance checksum mismatch",
    "SBOM checksum mismatch",
    "Archive path escapes staging root",
    "Archive link or special entry is refused",
    "Downgrade requires --allow-downgrade",
    "Native macOS signature is invalid",
    "Authority=Developer ID Application:",
    "source=Notarized Developer ID",
    "rk_rollback",
    "# source-sha256:",
  ];
  const errors = required.filter((marker) => !script.includes(marker)).map((marker) => `missing posix bootstrap contract marker: ${marker}`);
  const encoded = script.match(/^CONTRACT_B64='([^']+)'/m)?.[1];
  let contract = {};
  try { contract = encoded ? JSON.parse(Buffer.from(encoded, "base64").toString()) : {}; } catch { errors.push("posix bootstrap contract is not valid encoded JSON"); }
  const { contractSha256, ...unsignedContract } = contract;
  if (
    contract.schemaVersion !== 1 ||
    contract.generator !== "rightkit-direct-bootstrap-posix" ||
    contract.bootstrapVersion == null ||
    contract.repository == null ||
    !/^[a-f0-9]{64}$/.test(contractSha256 ?? "") ||
    contractSha256 !== createHash("sha256").update(canonicalJson(unsignedContract)).digest("hex")
  ) {
    errors.push("posix bootstrap encoded contract is incomplete or tampered");
  }
  try {
    const regenerated = renderPosixBootstrap({
      product: contract.product,
      repository: contract.repository,
      bootstrapVersion: contract.bootstrapVersion,
      installRootSubdir: contract.installRootSubdir,
      executablePath: contract.executablePath,
      acceptedPosixManifestSigners: contract.acceptedPosixManifestSigners ?? [],
      macosTeamId: contract.macosTeamId ?? null,
      preflightArgs: contract.preflightArgs ?? [],
      postSwapArgs: contract.postSwapArgs ?? [],
      statusArgs: contract.statusArgs ?? [],
      healthAssertions: contract.healthAssertions ?? null,
      allowLocalReleaseRoot: contract.allowLocalReleaseRoot === true,
    });
    if (regenerated !== script) errors.push("posix bootstrap source does not match canonical generated output");
  } catch {
    errors.push("posix bootstrap contract cannot be regenerated");
  }
  const sourceMarker = script.match(/# source-sha256:([a-f0-9]{64})\n?$/);
  const markerOffset = script.lastIndexOf("# source-sha256:");
  if (!sourceMarker || markerOffset < 0 || createHash("sha256").update(script.slice(0, markerOffset)).digest("hex") !== sourceMarker[1]) {
    errors.push("posix bootstrap source digest is missing or tampered");
  }
  if (expected.product && contract.product !== expected.product) errors.push("posix bootstrap product identity missing");
  if (expected.allowLocalReleaseRoot === true && contract.allowLocalReleaseRoot !== true) errors.push("posix local release root support missing");
  if (expected.acceptedPosixSignerIds) {
    const signerIds = new Set((contract.acceptedPosixManifestSigners ?? []).map((s) => s.id));
    for (const id of expected.acceptedPosixSignerIds) if (!signerIds.has(id)) errors.push(`accepted POSIX manifest signer missing: ${id}`);
  }
  return { valid: errors.length === 0, errors };
}

export function planPosixBootstrapPublication({ product, bootstrapVersion, scriptPath, stableKey = `${product}/install.sh` }) {
  if (!/^[a-z][a-z0-9-]+$/.test(product ?? "")) throw new Error("invalid bootstrap product");
  if (!VERSION.test(bootstrapVersion)) throw new Error("invalid bootstrap version");
  if (stableKey !== `${product}/install.sh`) throw new Error("bootstrap stable key must be product/install.sh");
  const script = statSync(scriptPath);
  if (!script.isFile() || script.size < 1 || script.size > MAX_BOOTSTRAP_BYTES || scriptPath.split(/[\\/]/).at(-1) !== "install.sh") {
    throw new Error("posix bootstrap must be one small install.sh file");
  }
  const scriptBytes = readFileSync(scriptPath);
  const validation = validatePosixBootstrap(scriptBytes.toString("utf8"), { product });
  if (!validation.valid) throw new Error(`posix bootstrap script violates generated RightRelease contract: ${validation.errors.join("; ")}`);
  const versionedKey = `${product}/versions/${bootstrapVersion}/install.sh`;
  return {
    product,
    bootstrapVersion,
    bucket: "rightapps-downloads",
    stableKey,
    versionedKey,
    scriptPath: resolve(scriptPath),
    sha256: createHash("sha256").update(scriptBytes).digest("hex"),
  };
}

export function validatePosixBootstrapPublicationPlan(plan) {
  if (!/^[a-f0-9]{64}$/.test(plan?.sha256 ?? "")) throw new Error("bootstrap publication hash evidence is required");
  if (!plan || !/^[a-z][a-z0-9-]+$/.test(plan.product ?? "")) throw new Error("bootstrap publication product is invalid");
  if (!VERSION.test(plan.bootstrapVersion ?? "")) throw new Error("bootstrap publication version is invalid");
  if (plan.bucket !== "rightapps-downloads") throw new Error("bootstrap publication bucket is not branded public R2");
  if (plan.stableKey !== `${plan.product}/install.sh`) throw new Error("bootstrap stable key is outside product boundary");
  if (plan.versionedKey !== `${plan.product}/versions/${plan.bootstrapVersion}/install.sh`) throw new Error("bootstrap versioned key is outside product boundary");
  if (String(plan.stableKey).includes("..") || String(plan.versionedKey).includes("..")) throw new Error("bootstrap key traversal is forbidden");
  return plan;
}

export async function runInstallTransaction({
  targetVersion,
  currentVersion,
  allowDowngrade = false,
  stage,
  verify,
  preflight = async () => {},
  snapshotIntegrations,
  switchCurrent,
  activate,
  verifyHealth,
  restoreCurrent = async () => {},
  restoreIntegrations = async () => {},
  cleanup = async () => {},
}) {
  if (!VERSION.test(targetVersion)) throw new Error("invalid target version");
  if (currentVersion && !allowDowngrade && targetVersion.localeCompare(currentVersion, undefined, { numeric: true }) < 0) {
    throw new Error("downgrade requires explicit allowDowngrade");
  }
  const integrationJournal = await snapshotIntegrations();
  let staged;
  let switched = false;
  try {
    staged = await stage();
    await verify(staged);
    await preflight(staged);
    switched = true;
    await switchCurrent(staged);
    await activate(staged);
    const health = await verifyHealth(staged);
    if (!health || health.status !== "complete") throw new Error("installed product health is incomplete");
    return { status: "complete", targetVersion, health };
  } catch (error) {
    try {
      if (switched) await restoreCurrent();
    } finally {
      await restoreIntegrations(integrationJournal);
    }
    await cleanup(staged);
    throw error;
  }
}

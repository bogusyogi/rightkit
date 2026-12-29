[CmdletBinding()]
param([switch]$Install, [string]$Pfn = '', [string]$Feed = '', [string]$EventRecordID = '')
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$GuardVersion = 3
$Dir = Split-Path -Parent $PSCommandPath
$LogPath = Join-Path $Dir 'repair.log'
$ConfigPath = Join-Path $Dir 'guard.json'
$RetryPath = Join-Path $Dir 'retry.json'
$AttemptPath = Join-Path $Dir 'install-attempt.json'
$ResultPath = Join-Path $Dir $(if ($Install) { 'install-result.json' } else { 'last-result.json' })
$Mode = $(if ($Install) { 'install' } else { 'repair' })
$RetryDelaysMinutes = @(2, 5, 15, 60)
$RetryWindowHours = 24
$DailyWindowHours = 24
$MaxFeedBytes = 1MB
$MaxMsixBytes = 2GB
$MaxManifestBytes = 4MB
$MaxManifestRatio = 100
$MaxRedirects = 3
$script:Launched = $false
$script:LaunchFailure = ''
$PfnPattern = '^[A-Za-z0-9][A-Za-z0-9.\-]*_[a-z0-9]{13}$'
$script:Ctx = ''

function Get-ScriptHashes {
    $h = [ordered]@{ guardSha256 = ''; guardSha256Lf = '' }
    try {
        $bytes = [IO.File]::ReadAllBytes($PSCommandPath)
        $sha = [Security.Cryptography.SHA256]::Create()
        $h.guardSha256 = ([BitConverter]::ToString($sha.ComputeHash($bytes)) -replace '-', '').ToLowerInvariant()
        $lf = (New-Object Text.UTF8Encoding($false)).GetString($bytes).Replace("`r`n", "`n")
        $h.guardSha256Lf = ([BitConverter]::ToString($sha.ComputeHash((New-Object Text.UTF8Encoding($false)).GetBytes($lf))) -replace '-', '').ToLowerInvariant()
    } catch { }
    return $h
}
$ScriptHashes = Get-ScriptHashes

function Log([string]$m) {
    try {
        if ((Test-Path -LiteralPath $LogPath) -and ((Get-Item -LiteralPath $LogPath).Length -gt 262144)) { Move-Item -LiteralPath $LogPath -Destination ($LogPath + '.old') -Force }
        Add-Content -LiteralPath $LogPath -Value ((Get-Date).ToString('yyyy-MM-ddTHH:mm:ss.fffzzz') + ' [' + $Mode + '] ' + $m)
    } catch { }
}
function Write-Json([string]$path, $obj) {
    try {
        $tmp = $path + '.tmp'
        [IO.File]::WriteAllText($tmp, ($obj | ConvertTo-Json), (New-Object Text.UTF8Encoding($false)))
        Move-Item -LiteralPath $tmp -Destination $path -Force
    } catch { Log ('could not write ' + $path + ': ' + $_.Exception.Message) }
}
function Write-Result([string]$status, [int]$code, [string]$detail) {
    $r = [ordered]@{ status = $status; code = $code; mode = $Mode; timeUtc = (Get-Date).ToUniversalTime().ToString('o'); guardVersion = $GuardVersion; guardSha256 = $ScriptHashes.guardSha256; guardSha256Lf = $ScriptHashes.guardSha256Lf; detail = $detail }
    if (-not $Install) { $r.attemptLaunched = [bool]$script:Launched; $r.launchFailure = [string]$script:LaunchFailure }
    $st = Read-Json $RetryPath
    if ($st -and $st.lastLaunchEpoch) { $r.lastLaunchUtc = ([datetime]'1970-01-01T00:00:00Z').ToUniversalTime().AddSeconds([double]$st.lastLaunchEpoch).ToString('o') }
    if ($st -and $st.dailyMode) { $r.retryDailyMode = $true }
    if ($st -and $st.nextEpoch) { $r.nextRetryUtc = ([datetime]'1970-01-01T00:00:00Z').ToUniversalTime().AddSeconds([double]$st.nextEpoch).ToString('o'); $r.retryAttempt = [int]$st.attempt }
    Write-Json $ResultPath $r
}
function Finish([string]$status, [int]$code, [string]$detail) {
    Log ($status.ToUpper() + ' (code ' + $code + '): ' + $detail)
    Write-Result $status $code $detail
    exit $code
}
function Read-Json([string]$path) { try { return (Get-Content -LiteralPath $path -Raw -ErrorAction Stop | ConvertFrom-Json) } catch { return $null } }
function Read-Config { return (Read-Json $ConfigPath) }

function Get-TaskXml([string]$family, $retryLocal) {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    $esc = { param($s) [Security.SecurityElement]::Escape([string]$s) }
    $sub = '<QueryList><Query Id="0" Path="Microsoft-Windows-AppXDeploymentServer/Operational"><Select Path="Microsoft-Windows-AppXDeploymentServer/Operational">*[System[(EventID=751)]]</Select></Query></QueryList>'
    $taskArgs = '--headless powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File "' + $PSCommandPath + '" -EventRecordID $(EventRecordID)'
    $retryXml = ''
    if ($retryLocal) { $retryXml = '<TimeTrigger><StartBoundary>' + ([datetime]$retryLocal).ToString('yyyy-MM-ddTHH:mm:ss') + '</StartBoundary><Enabled>true</Enabled></TimeTrigger>' }
    return @"
<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Repair guard for $(& $esc $family): re-adds the app from its App Installer feed when an interrupted update leaves it NeedsRemediation; retries after a failure. Removes itself when the app is uninstalled.</Description></RegistrationInfo>
  <Triggers>
    <EventTrigger><Enabled>true</Enabled><Subscription>$(& $esc $sub)</Subscription><ValueQueries><Value name="EventRecordID">Event/System/EventRecordID</Value></ValueQueries></EventTrigger>
    <LogonTrigger><Enabled>true</Enabled><UserId>$(& $esc $id.Name)</UserId></LogonTrigger>
    $retryXml
  </Triggers>
  <Principals><Principal id="Author"><UserId>$(& $esc $id.User.Value)</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>true</Hidden>
    <ExecutionTimeLimit>PT30M</ExecutionTimeLimit>
  </Settings>
  <Actions Context="Author"><Exec><Command>%SystemRoot%\System32\conhost.exe</Command><Arguments>$(& $esc $taskArgs)</Arguments></Exec></Actions>
</Task>
"@
}
function Register-GuardTask([string]$family, $retryLocal) {
    [void](Register-ScheduledTask -TaskName ($family + '-Repair') -Xml (Get-TaskXml $family $retryLocal) -Force)
}
function Get-RetryLocal {
    $st = Read-Json $RetryPath
    if ($st -and $st.nextEpoch) { return ([datetime]'1970-01-01T00:00:00Z').ToUniversalTime().AddSeconds([double]$st.nextEpoch).ToLocalTime() }
    return $null
}

function Clear-Retry([string]$family) {
    if (-not (Test-Path -LiteralPath $RetryPath)) { return }
    try { Remove-Item -LiteralPath $RetryPath -Force } catch { }
    try { Register-GuardTask $family $null; Log 'retry cleared (task has no one-shot trigger)' } catch { Log ('could not clear the retry trigger: ' + $_.Exception.Message) }
}
function Set-Retry([string]$family, [string]$why) {
    $epoch0 = [datetime]'1970-01-01T00:00:00Z'
    $now = [datetime]::UtcNow
    $nowEpoch = [math]::Floor(($now - $epoch0.ToUniversalTime()).TotalSeconds)
    $st = Read-Json $RetryPath
    $attempt = 1; $first = $nowEpoch; $daily = $false; $windowStart = $null; $windowAttempts = 0; $lastLaunch = $null
    if ($st -and $st.firstFailureEpoch) {
        $attempt = [int]$st.attempt + 1; $first = [double]$st.firstFailureEpoch
        if ($st.dailyMode) { $daily = $true; if ($st.windowStartEpoch) { $windowStart = [double]$st.windowStartEpoch }; if ($st.windowAttempts) { $windowAttempts = [int]$st.windowAttempts } }
    }
    if ($st -and $st.lastLaunchEpoch) { $lastLaunch = [double]$st.lastLaunchEpoch }
    if ($script:Launched) { $lastLaunch = $nowEpoch }
    if (-not $daily -and (($nowEpoch - $first) -ge ($RetryWindowHours * 3600))) { $daily = $true }
    $delay = $(if ($attempt -le $RetryDelaysMinutes.Count) { $RetryDelaysMinutes[$attempt - 1] } else { 60 })
    $next = $nowEpoch + ($delay * 60)
    if (-not $daily -and (($next - $first) -gt ($RetryWindowHours * 3600))) { $daily = $true }
    if ($daily) {
        $windowStart = $nowEpoch; $windowAttempts += 1
        $delay = $DailyWindowHours * 60
        $next = $nowEpoch + ($delay * 60)
    }
    $o = [ordered]@{ attempt = $attempt; firstFailureEpoch = $first; nextEpoch = $next; delayMinutes = $delay; reason = $why }
    if ($daily) { $o.dailyMode = $true; $o.windowStartEpoch = $windowStart; $o.windowAttempts = $windowAttempts }
    if ($lastLaunch) { $o.lastLaunchEpoch = $lastLaunch }
    Write-Json $RetryPath $o
    $local = $epoch0.ToUniversalTime().AddSeconds($next).ToLocalTime()
    try { Register-GuardTask $family $local; Log ('retry ' + $attempt + ' scheduled in ' + $delay + ' min at ' + $local.ToString('s') + $(if ($daily) { ' (daily window ' + $windowAttempts + ')' } else { '' })) } catch { Log ('could not schedule the retry: ' + $_.Exception.Message) }
}
function Test-ForeignEvent([string]$family, [string]$recordId) {
    if (-not $recordId -or $recordId -notmatch '^\d{1,20}$') { return '' }
    try {
        $e = Get-WinEvent -LogName 'Microsoft-Windows-AppXDeploymentServer/Operational' -FilterXPath ('*[System[EventID=751 and EventRecordID=' + $recordId + ']]') -MaxEvents 1 -ErrorAction Stop
        $text = [string]$e.Message + ' ' + [string]$e.ToXml()
        $name = $family.Substring(0, $family.LastIndexOf('_')); $pub = $family.Substring($family.LastIndexOf('_') + 1)
        if (($text.IndexOf($name + '_', [StringComparison]::OrdinalIgnoreCase) -ge 0) -and ($text.IndexOf($pub, [StringComparison]::OrdinalIgnoreCase) -ge 0)) { return '' }
        return ('event 751 record ' + $recordId + ' does not name ' + $family)
    } catch { Log ('event ' + $recordId + ' unreadable, proceeding: ' + $_.Exception.Message); return '' }
}

function Get-Family([string]$family) {
    $name = $family.Substring(0, $family.LastIndexOf('_'))
    return @(Get-AppxPackage -Name $name -PackageTypeFilter Main -ErrorAction SilentlyContinue | Where-Object { [string]$_.PackageFamilyName -eq $family })
}
function Get-StateText([string]$family) {
    $p = @(Get-Family $family)
    if ($p.Count -eq 0) { return 'absent' }
    return (($p | ForEach-Object { [string]$_.Version + ':' + [string]$_.Status }) -join ',')
}
function Test-Healthy([string]$family) {
    $p = @(Get-Family $family)
    return ($p.Count -gt 0 -and @($p | Where-Object { [string]$_.Status -ne 'Ok' }).Count -eq 0)
}
function Test-PublicIpAddress($address) {
    $ip = $null
    if (-not [Net.IPAddress]::TryParse([string]$address, [ref]$ip)) { return $false }
    if ($ip.IsIPv4MappedToIPv6) { $ip = $ip.MapToIPv4() }
    $b = $ip.GetAddressBytes()
    if ($b.Length -eq 16) {
        # NAT64 (64:ff9b::/96) is the IPv4 address it carries; otherwise only global unicast, without 6to4.
        if ((($b[0..11] | ForEach-Object { $_.ToString('x2') }) -join '') -eq '0064ff9b0000000000000000') { $b = $b[12..15] }
        else { return ((($b[0] -band 0xE0) -eq 0x20) -and -not ($b[0] -eq 0x20 -and $b[1] -eq 0x02)) }
    }
    if ($b[0] -eq 0 -or $b[0] -eq 10 -or $b[0] -eq 127 -or $b[0] -ge 224) { return $false }
    if ($b[0] -eq 100 -and $b[1] -ge 64 -and $b[1] -le 127) { return $false }
    if ($b[0] -eq 169 -and $b[1] -eq 254) { return $false }
    if ($b[0] -eq 172 -and $b[1] -ge 16 -and $b[1] -le 31) { return $false }
    if ($b[0] -eq 192 -and ($b[1] -eq 168 -or ($b[1] -eq 0 -and $b[2] -eq 0))) { return $false }
    if ($b[0] -eq 198 -and ($b[1] -eq 18 -or $b[1] -eq 19)) { return $false }
    return $true
}
# What the address itself says; Assert-Hop also checks where its name leads, before every request.
function Test-AllowedUri([string]$uri) {
    try {
        $u = [Uri]$uri
        if (-not $u.IsAbsoluteUri -or $u.UserInfo) { return $false }
        if ($u.Scheme -eq 'http') { return [bool]$u.IsLoopback }
        if ($u.Scheme -ne 'https') { return $false }
        $name = $u.DnsSafeHost.TrimEnd('.')
        if ($name -eq 'localhost' -or $name -like '*.localhost' -or $name -like '*.local') { return $false }
        $ip = $null
        if ([Net.IPAddress]::TryParse($name, [ref]$ip)) { return (Test-PublicIpAddress $ip) }
        return $true
    } catch { }
    return $false
}
# An https feed never leads to a plain http package.
function Test-MsixUri([string]$uri, [string]$feedUri) {
    if (-not (Test-AllowedUri $uri)) { return $false }
    return -not ($feedUri -and ([Uri]$feedUri).Scheme -eq 'https' -and ([Uri]$uri).Scheme -ne 'https')
}
function Assert-Hop([Uri]$u, [bool]$plainAllowed) {
    if (-not (Test-AllowedUri $u.AbsoluteUri)) { throw ('disallowed uri ' + $u.AbsoluteUri) }
    if ($u.Scheme -eq 'http') {
        if (-not $plainAllowed) { throw ('disallowed uri (plain http after https) ' + $u.AbsoluteUri) }
        return
    }
    $all = @([Net.Dns]::GetHostAddresses($u.DnsSafeHost))
    if ($all.Count -eq 0 -or @($all | Where-Object { -not (Test-PublicIpAddress $_) }).Count -gt 0) { throw ('disallowed uri (not a public address) ' + $u.AbsoluteUri) }
}
# GET with redirects followed by hand, so each address is checked before anything connects to it.
function Open-Guarded([string]$uri, [int]$timeoutSec) {
    $u = [Uri]$uri
    $plain = ($u.Scheme -eq 'http')
    for ($hop = 0; $hop -le $MaxRedirects; $hop++) {
        Assert-Hop $u $plain
        if ($u.Scheme -eq 'https') { $plain = $false }
        $req = [Net.WebRequest]::Create($u)
        $req.AllowAutoRedirect = $false
        $req.Timeout = $timeoutSec * 1000
        $req.ReadWriteTimeout = 60000
        try { $res = $req.GetResponse() }
        catch [Net.WebException] {
            $res = $_.Exception.Response
            if (-not $res) { throw }
        }
        $code = [int]$res.StatusCode
        if ($code -eq 200) { return $res }
        $location = [string]$res.Headers['Location']
        $res.Close()
        if (@(301, 302, 303, 307, 308) -notcontains $code -or -not $location) { throw ('server answered ' + $code + ' for ' + $u.AbsoluteUri) }
        $u = New-Object Uri($u, $location)
    }
    throw ('too many redirects from ' + $uri)
}
function Copy-Capped($from, $to, [long]$cap, [int]$timeoutSec) {
    $buffer = New-Object byte[] 81920
    $total = [long]0
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (($n = $from.Read($buffer, 0, $buffer.Length)) -gt 0) {
        $total += $n
        if ($total -gt $cap) { throw ('more than ' + $cap + ' bytes') }
        if ($clock.Elapsed.TotalSeconds -gt $timeoutSec) { throw ('not finished after ' + $timeoutSec + ' s') }
        $to.Write($buffer, 0, $n)
    }
}
function Read-Xml($stream) {
    $settings = New-Object Xml.XmlReaderSettings
    $settings.DtdProcessing = [Xml.DtdProcessing]::Prohibit
    $settings.XmlResolver = $null
    $reader = [Xml.XmlReader]::Create($stream, $settings)
    try {
        $x = New-Object Xml.XmlDocument
        $x.XmlResolver = $null
        $x.Load($reader)
        return $x
    } finally { $reader.Dispose() }
}
function Same-Text([string]$a, [string]$b) { return ([string]::Equals($a.Trim(), $b.Trim(), [StringComparison]::OrdinalIgnoreCase)) }
function Test-Identity($expected, [string]$name, [string]$publisher) {
    if (-not $expected.name -or -not $expected.publisher) { return 'no expected identity recorded' }
    if (-not (Same-Text $expected.name $name)) { return ('Name ' + $name + ' differs from ' + $expected.name) }
    if (-not (Same-Text $expected.publisher $publisher)) { return ('Publisher ' + $publisher + ' differs from ' + $expected.publisher) }
    return ''
}
function Get-FeedInfo([string]$feedUri) {
    $body = New-Object IO.MemoryStream
    $res = Open-Guarded $feedUri 20
    try { Copy-Capped $res.GetResponseStream() $body $MaxFeedBytes 20 } finally { $res.Close() }
    $body.Position = 0
    $x = Read-Xml $body
    $n = $x.GetElementsByTagName('MainPackage') | Select-Object -First 1
    if (-not $n) { $n = $x.GetElementsByTagName('MainBundle') | Select-Object -First 1 }
    if (-not $n) { throw 'feed has no MainPackage or MainBundle' }
    return [pscustomobject]@{ uri = [string]$n.Uri; name = [string]$n.Name; publisher = [string]$n.Publisher; version = [string]$n.Version }
}
function Save-Msix([string]$uri, [string]$dest) {
    $res = Open-Guarded $uri 900
    try {
        $out = [IO.File]::Create($dest)
        $whole = $false
        try { Copy-Capped $res.GetResponseStream() $out $MaxMsixBytes 900; $whole = $true }
        finally {
            $out.Dispose()
            if (-not $whole) { Remove-Item -LiteralPath $dest -Force -ErrorAction SilentlyContinue }
        }
    } finally { $res.Close() }
}
function Get-MsixIdentity([string]$file) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($file)
    try {
        $entry = $zip.GetEntry('AppxManifest.xml')
        $kind = 'Package'
        if (-not $entry) { $entry = $zip.GetEntry('AppxMetadata/AppxBundleManifest.xml'); $kind = 'Bundle' }
        if (-not $entry) { throw 'no AppxManifest.xml or AppxBundleManifest.xml in the archive' }
        if ($entry.Length -gt $MaxManifestBytes) { throw ('manifest is larger than ' + $MaxManifestBytes + ' bytes') }
        if ($entry.Length -gt $MaxManifestRatio * $entry.CompressedLength) { throw ('manifest expands more than ' + $MaxManifestRatio + ' times') }
        $body = New-Object IO.MemoryStream
        $in = $entry.Open()
        try { Copy-Capped $in $body $MaxManifestBytes 60 } finally { $in.Dispose() }
        $body.Position = 0
        $x = Read-Xml $body
        $idn = $x.GetElementsByTagName('Identity') | Select-Object -First 1
        if (-not $idn) { throw 'manifest has no Identity' }
        return [pscustomobject]@{ name = [string]$idn.Name; publisher = [string]$idn.Publisher; version = [string]$idn.Version; kind = $kind }
    } finally { $zip.Dispose() }
}

if ($Install) {
    trap { Log ('UNHANDLED ERROR: ' + $_.Exception.Message + ' at line ' + $_.InvocationInfo.ScriptLineNumber); Write-Result 'error' 4 $_.Exception.Message; exit 4 }
    if (-not $Pfn) { Finish 'misconfigured' 2 'install refused: no -Pfn' }
    if ($Pfn -notmatch $PfnPattern) { Finish 'refused' 2 ('install refused: -Pfn is not a package family name: ' + $Pfn) }
    $prev = Read-Config
    $feedUri = $Feed
    try {
        [void][Windows.Management.Deployment.PackageManager, Windows.Management.Deployment, ContentType = WindowsRuntime]
        $pm = New-Object Windows.Management.Deployment.PackageManager
        foreach ($x in @($pm.FindPackagesForUser('', $Pfn))) {
            $ai = $x.GetAppInstallerInfo()
            if ($ai -and $ai.Uri) { $feedUri = [string]$ai.Uri; break }
        }
    } catch { Log ('App Installer info unreadable: ' + $_.Exception.Message) }
    if (-not $feedUri -and $prev -and $prev.feed) { $feedUri = [string]$prev.feed; Log 'package has no App Installer association; keeping the recorded feed' }
    $msix = $(if ($prev -and $prev.msix) { [string]$prev.msix } else { '' })
    if ($feedUri -and -not (Test-AllowedUri $feedUri)) { Finish 'refused' 2 ('install refused: feed uri is not https (or http to loopback): ' + $feedUri) }
    if ($feedUri) {
        try {
            $fi = Get-FeedInfo $feedUri
            if ($fi.uri) { if (Test-MsixUri $fi.uri $feedUri) { $msix = $fi.uri } else { Log ('feed msix uri not recorded (not https): ' + $fi.uri) } }
        } catch { Log ('feed not readable at install time (' + $feedUri + '): ' + $_.Exception.Message) }
    } else { Log 'no App Installer feed known: repair can only use a recorded msix uri' }
    if ($msix -and -not (Test-MsixUri $msix $feedUri)) { Finish 'refused' 2 ('install refused: msix uri is not https (or http to loopback): ' + $msix) }

    $name = $(if ($prev -and $prev.name) { [string]$prev.name } else { '' })
    $publisher = $(if ($prev -and $prev.publisher) { [string]$prev.publisher } else { '' })
    $pk = @(Get-Family $Pfn) | Select-Object -First 1
    if ($pk) { $name = [string]$pk.Name; $publisher = [string]$pk.Publisher }
    if (-not $name -or -not $publisher) { Log 'WARNING: package identity (Name, Publisher) unknown; the repair will refuse every source until a launch of the installed app records it' }

    $taskName = $Pfn + '-Repair'
    try { Register-GuardTask $Pfn (Get-RetryLocal) } catch { Finish 'misconfigured' 2 ('task registration failed: ' + $_.Exception.Message) }
    $cfg = [ordered]@{ guardVersion = $GuardVersion; pfn = $Pfn; name = $name; publisher = $publisher; feed = $feedUri; msix = $msix; task = $taskName; dir = $Dir; installedUtc = (Get-Date).ToUniversalTime().ToString('o') }
    [IO.File]::WriteAllText($ConfigPath, ($cfg | ConvertTo-Json), (New-Object Text.UTF8Encoding($false)))
    try { Remove-Item -LiteralPath $AttemptPath -Force -ErrorAction SilentlyContinue } catch { }
    Log ('task ' + $taskName + ' registered; identity=' + $name + ' / ' + $publisher + '; feed=' + $(if ($feedUri) { $feedUri } else { '(none)' }) + ' msix=' + $(if ($msix) { $msix } else { '(none)' }))
    Write-Result 'installed' 0 ('task ' + $taskName + ' registered')
    exit 0
}

trap {
    Log ('UNHANDLED ERROR: ' + $_.Exception.Message + ' at line ' + $_.InvocationInfo.ScriptLineNumber)
    Write-Result 'error' 4 $_.Exception.Message
    if ($script:Ctx) { try { Set-Retry $script:Ctx 'unhandled error' } catch { } }
    exit 4
}
$cfg = Read-Config
if (-not $cfg -or -not $cfg.pfn) { Finish 'misconfigured' 2 'guard.json missing or unreadable; nothing to do' }
$family = [string]$cfg.pfn
$feedUri = [string]$cfg.feed
$msix = [string]$cfg.msix
if ($family -notmatch $PfnPattern) { Finish 'refused' 2 ('guard.json pfn is not a package family name: ' + $family) }
if ([string]$cfg.task -ne ($family + '-Repair')) { Finish 'refused' 2 ('guard.json task ' + [string]$cfg.task + ' is not ' + $family + '-Repair') }
if ((Split-Path -Leaf $Dir) -ne 'repair') { Finish 'refused' 2 ('script folder is not named repair: ' + $Dir) }
if ($feedUri -and -not (Test-AllowedUri $feedUri)) { Finish 'refused' 2 ('guard.json feed uri is not https (or http to loopback): ' + $feedUri) }
if ($msix -and -not (Test-MsixUri $msix $feedUri)) { Finish 'refused' 2 ('guard.json msix uri is not https (or http to loopback): ' + $msix) }
$script:Ctx = $family
$foreign = Test-ForeignEvent $family $EventRecordID
if ($foreign) { Log ('ignored: ' + $foreign); exit 0 }
Log ('guard sha256 ' + $ScriptHashes.guardSha256 + ' (lf ' + $ScriptHashes.guardSha256Lf + ')')
$mutex = [Threading.Mutex]::new($false, ('Local\' + $family + '-Repair'))
if (-not $mutex.WaitOne(0)) { Log 'another repair run is active; exiting (last-result.json left to that run)'; exit 0 }
$tmpMsix = ''
try {
    $state = Get-StateText $family
    if ($state -eq 'absent') {
        Start-Sleep -Seconds 10
        $state = Get-StateText $family
    }
    if ($state -eq 'absent') {
        $note = Join-Path $env:TEMP ($family + '-repair-cleanup.log')
        try { Add-Content -LiteralPath $note -Value ((Get-Date).ToString('o') + ' package ' + $family + ' absent; removing task ' + $cfg.task + ' and ' + $Dir) } catch { }
        try { Remove-Item -LiteralPath $Dir -Recurse -Force -ErrorAction Stop } catch { try { Add-Content -LiteralPath $note -Value ('folder removal failed: ' + $_.Exception.Message) } catch { } }
        try { Unregister-ScheduledTask -TaskName ([string]$cfg.task) -Confirm:$false -ErrorAction Stop; Add-Content -LiteralPath $note -Value 'task unregistered' } catch { try { Add-Content -LiteralPath $note -Value ('task removal failed: ' + $_.Exception.Message) } catch { } }
        exit 0
    }
    if (Test-Healthy $family) { Clear-Retry $family; Finish 'healthy' 0 ('package healthy: ' + $state) }
    Log ('package NOT healthy: ' + $state + '; letting the deployment service settle')
    Start-Sleep -Seconds 8
    if (Test-Healthy $family) { Clear-Retry $family; Finish 'healthy' 0 ('package recovered by itself: ' + (Get-StateText $family)) }

    if (-not $feedUri -and -not $msix) { Finish 'no-source' 3 'FAILED: no App Installer feed and no msix uri recorded; cannot repair. Reinstall from the original source or use Settings > Apps > Advanced options > Repair.' }
    $expect = [pscustomobject]@{ name = [string]$cfg.name; publisher = [string]$cfg.publisher }
    if (-not $expect.name -or -not $expect.publisher) {
        $pk = @(Get-Family $family) | Select-Object -First 1
        if ($pk) { $expect.name = [string]$pk.Name; $expect.publisher = [string]$pk.Publisher }
    }
    if (-not $expect.name -or -not $expect.publisher) {
        Log 'FAILED: expected package identity unknown; refusing to install anything'
        $script:LaunchFailure = 'identity unknown: no installer started'
        Set-Retry $family 'identity unknown'
        Write-Result 'failed' 1 'expected package identity unknown'
        exit 1
    }
    $why = @()
    $feedOk = $false
    if ($feedUri) {
        $fi = $null
        try { $fi = Get-FeedInfo $feedUri } catch { Log ('feed unreachable, skipping -AppInstallerFile: ' + $feedUri + ' : ' + $_.Exception.Message); $why += ('feed unreachable: ' + $_.Exception.Message) }
        if ($fi) {
            $bad = Test-Identity $expect $fi.name $fi.publisher
            if (-not $bad -and $fi.uri -and -not (Test-MsixUri $fi.uri $feedUri)) { $bad = 'feed msix uri is not https (or http to loopback): ' + $fi.uri }
            if ($bad) { Log ('REFUSED feed ' + $feedUri + ': ' + $bad); $why += ('feed refused: ' + $bad) }
            else {
                $feedOk = $true
                if ($fi.uri) { $msix = $fi.uri }
                Log ('Add-AppxPackage -AppInstallerFile ' + $feedUri + ' (declares ' + $fi.version + ')')
                $script:Launched = $true
                try { Add-AppxPackage -AppInstallerFile $feedUri -ErrorAction Stop } catch { Log ('-AppInstallerFile failed: ' + $_.Exception.Message + ' | ' + $_.FullyQualifiedErrorId); $why += ('-AppInstallerFile failed: ' + $_.Exception.Message) }
                if (Test-Healthy $family) {
                    $now = @(Get-Family $family) | Select-Object -First 1
                    $bad = Test-Identity $expect ([string]$now.Name) ([string]$now.Publisher)
                    if ($bad) { Log ('FAILED: identity mismatch after repair via feed: ' + $bad); $why += ('identity after repair: ' + $bad) }
                    else { Clear-Retry $family; Finish 'repaired' 0 ('REPAIRED via feed: ' + (Get-StateText $family)) }
                }
            }
        }
    }
    if ($msix) {
        $tmpMsix = Join-Path $env:TEMP ($family + '-repair-' + [guid]::NewGuid().ToString('N') + '.msix')
        $got = $false
        try { Log ('downloading ' + $msix); Save-Msix $msix $tmpMsix; $got = $true } catch { Log ('msix unreachable, skipping -Path: ' + $msix + ' : ' + $_.Exception.Message); $why += ('msix unreachable: ' + $_.Exception.Message) }
        if ($got) {
            $mi = $null
            try { $mi = Get-MsixIdentity $tmpMsix } catch { Log ('REFUSED msix: corrupt or unreadable package: ' + $_.Exception.Message); $why += ('msix corrupt: ' + $_.Exception.Message) }
            if ($mi) {
                $bad = Test-Identity $expect $mi.name $mi.publisher
                if ($bad) { Log ('REFUSED msix ' + $msix + ': ' + $bad); $why += ('msix refused: ' + $bad) }
                else {
                    Log ('Add-AppxPackage -Path ' + $msix + ' (' + $mi.kind + ' ' + $mi.version + ')')
                    $script:Launched = $true
                    try { Add-AppxPackage -Path $tmpMsix -ErrorAction Stop } catch { Log ('-Path failed: ' + $_.Exception.Message + ' | ' + $_.FullyQualifiedErrorId); $why += ('-Path failed: ' + $_.Exception.Message) }
                    if (Test-Healthy $family) {
                        $now = @(Get-Family $family) | Select-Object -First 1
                        $bad = Test-Identity $expect ([string]$now.Name) ([string]$now.Publisher)
                        if ($bad) { Log ('FAILED: identity mismatch after repair via msix: ' + $bad); $why += ('identity after repair: ' + $bad) }
                        else { Clear-Retry $family; Finish 'repaired' 0 ('REPAIRED via msix uri: ' + (Get-StateText $family)) }
                    }
                }
            }
        }
    } else { $why += 'no msix uri recorded' }
    if (-not $script:Launched) { $script:LaunchFailure = 'no installer started: ' + ($why -join ' | ') }
    $detail = 'FAILED: package still ' + (Get-StateText $family) + '. Reasons: ' + ($why -join ' | ')
    Set-Retry $family 'repair failed'
    Write-Result 'failed' 1 $detail
    Log ($detail + '. A retry is scheduled (see retry.json); manual: Settings > Apps > Advanced options > Repair.')
    exit 1
} finally {
    if ($tmpMsix) { try { Remove-Item -LiteralPath $tmpMsix -Force -ErrorAction SilentlyContinue } catch { } }
    try { $mutex.ReleaseMutex() } catch { }
}

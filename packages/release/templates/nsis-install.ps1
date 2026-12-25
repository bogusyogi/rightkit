# The install steps NSIS cannot do itself. nsis-app-hooks.nsh unpacks this and runs it with 64-bit PowerShell.
# Inputs come through the environment, so no path is ever part of a command line.
#   RK_ROOT  the folder acted on      RK_FROM  the installed folder files are kept from
#   RK_SELF  the installer's own pid  RK_MAIN  the main program's file name
#   RK_LINK, RK_TARGET  a shortcut and the program it should open
param([Parameter(Mandatory = $true)][string]$Action)
$ErrorActionPreference = 'Stop'
$root = "$env:RK_ROOT".TrimEnd('\')

# Every process whose program file is inside the folder, except the one running this install.
function Get-Installed {
  $prefix = [IO.Path]::GetFullPath($root).TrimEnd('\') + '\'
  @(Get-Process | Where-Object { $_.Id -ne [int]$env:RK_SELF -and $_.Path -and $_.Path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) })
}

switch ($Action) {
  # Exit 0: the main program was running and is stopped. 11: only helpers were. 10: nothing ran. 1: would not stop.
  'stop' {
    if (-not [Environment]::Is64BitProcess) { exit 2 }
    $found = @(Get-Installed)
    if ($found.Count -eq 0) { exit 10 }
    $main = [IO.Path]::GetFullPath((Join-Path $root $env:RK_MAIN))
    $wasMain = @($found | Where-Object { $_.Path -ieq $main }).Count -gt 0
    $asked = $false
    foreach ($process in $found) { try { if ($process.CloseMainWindow()) { $asked = $true } } catch {} }
    $patience = (Get-Date).AddSeconds(5)
    while ($asked -and @(Get-Installed).Count -gt 0 -and (Get-Date) -lt $patience) { Start-Sleep -Milliseconds 200 }
    $deadline = (Get-Date).AddSeconds(20)
    while (($found = @(Get-Installed)).Count -gt 0) {
      if ((Get-Date) -ge $deadline) { exit 1 }
      $found | Stop-Process -Force -ErrorAction SilentlyContinue
      Start-Sleep -Milliseconds 200
    }
    if ($wasMain) { exit 0 }
    exit 11
  }
  # Stops nothing. Exit 10: nothing runs from the folder. 1: something still does after 20 seconds.
  'check' {
    if (-not [Environment]::Is64BitProcess) { exit 2 }
    $deadline = (Get-Date).AddSeconds(20)
    while (@(Get-Installed).Count -gt 0) {
      if ((Get-Date) -ge $deadline) { exit 1 }
      Start-Sleep -Milliseconds 500
    }
    exit 10
  }
  # Lists what the installer lays down, so the next install can tell its own files from files put there since.
  'manifest' {
    # The full form of the path: listed names are cut from it, and a short (8.3) form would cut in the wrong place.
    $base = [IO.Path]::GetFullPath($root).TrimEnd('\')
    $lines = @(Get-ChildItem -LiteralPath $base -Recurse -File -Force | ForEach-Object { $_.FullName.Substring($base.Length + 1) })
    Set-Content -LiteralPath (Join-Path $root '.rk-files') -Value $lines -Encoding UTF8
    exit 0
  }
  # Copies into the staged folder every installed file that is neither in the new payload nor in the installed
  # manifest. An install made before there was a manifest keeps every file the new payload does not replace.
  # The installed folder is only read, so a failure here leaves it as it was.
  'carry' {
    $from = "$env:RK_FROM".TrimEnd('\')
    $laid = New-Object 'Collections.Generic.HashSet[string]' ([StringComparer]::OrdinalIgnoreCase)
    $list = Join-Path $from '.rk-files'
    if (Test-Path -LiteralPath $list) {
      foreach ($line in Get-Content -LiteralPath $list -Encoding UTF8) {
        $part = $line
        while ($part) { [void]$laid.Add($part); $part = Split-Path $part -Parent }
      }
    }
    $never = '.rk-files', '.rk-install-backup'
    function Copy-Kept([string]$relative) {
      foreach ($item in @(Get-ChildItem -LiteralPath (Join-Path $from $relative) -Force)) {
        $name = if ($relative) { "$relative\$($item.Name)" } else { $item.Name }
        if ($never -contains $name) { continue }
        $target = Join-Path $root $name
        if ($item.PSIsContainer -and ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
          # The link is made again; what it points at is never walked.
          if (-not (Test-Path -LiteralPath $target)) { [void](New-Item -ItemType Junction -Path $target -Target @($item.Target)[0]) }
        } elseif ($item.PSIsContainer) {
          if (-not $laid.Contains($name)) { [void][IO.Directory]::CreateDirectory($target) }
          Copy-Kept $name
        } elseif (-not $laid.Contains($name) -and -not (Test-Path -LiteralPath $target)) {
          [void][IO.Directory]::CreateDirectory((Split-Path $target -Parent))
          [IO.File]::Copy($item.FullName, $target)
        }
      }
    }
    Copy-Kept ''
    exit 0
  }
  # Removes every folder link at or under the folder, never what a link points at, so that a recursive delete
  # that follows links cannot reach outside it.
  'unlink' {
    function Remove-Links([string]$folder) {
      foreach ($item in @(Get-ChildItem -LiteralPath $folder -Directory -Force)) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { [IO.Directory]::Delete($item.FullName, $false) }
        else { Remove-Links $item.FullName }
      }
    }
    if ((Get-Item -LiteralPath $root -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { [IO.Directory]::Delete($root, $false) }
    else { Remove-Links $root }
    exit 0
  }
  # The install folder stops inheriting: SYSTEM and Administrators keep full control, the user may read, run and delete.
  'harden' {
    $me = '*' + [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    & "$env:SystemRoot\System32\icacls.exe" $root /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' "${me}:(OI)(CI)(RX,D,DC)" '*S-1-3-4:(OI)(CI)(RX,D,DC)' /Q | Out-Null
    exit $LASTEXITCODE
  }
  # Exit 0 only when the shortcut opens the target.
  'own' {
    $shell = New-Object -ComObject WScript.Shell
    if ($shell.CreateShortcut($env:RK_LINK).TargetPath -ieq $env:RK_TARGET) { exit 0 }
    exit 1
  }
}
exit 3

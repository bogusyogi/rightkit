
param([int]$X, [int]$Y, [int]$W, [int]$H, [string]$Dir, [string]$Out, [int]$IntervalMs, [int]$Single)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition 'using System.Runtime.InteropServices; public static class QaDpi { [DllImport("user32.dll")] public static extern bool SetProcessDPIAware(); }'
[void][QaDpi]::SetProcessDPIAware()
function Grab([string]$path) {
  $bmp = New-Object System.Drawing.Bitmap($W, $H)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($X, $Y, 0, 0, $bmp.Size)
  $t = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
  $g.Dispose()
  $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
  $bmp.Dispose()
  return $t
}
if ($Single -eq 1) { [void](Grab $Out); exit 0 }
$sw = [Diagnostics.Stopwatch]::StartNew()
$log = New-Object System.IO.StreamWriter((Join-Path $Dir 'frames.csv'))
$log.AutoFlush = $true
Set-Content -Path (Join-Path $Dir 'ready.txt') -Value 'ready'
$i = 0
while (-not (Test-Path (Join-Path $Dir 'stop.txt'))) {
  $i++
  $before = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
  $name = 'frame-{0:0000}.png' -f $i
  $t = Grab (Join-Path $Dir $name)
  $log.WriteLine("$i,$name,$before,$t")
  $wait = ($i * $IntervalMs) - $sw.ElapsedMilliseconds
  if ($wait -gt 0) { Start-Sleep -Milliseconds $wait }
}
$log.Close()

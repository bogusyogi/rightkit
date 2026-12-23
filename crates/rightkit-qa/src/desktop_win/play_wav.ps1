param([string]$Wav, [float]$Level)
Add-Type @"
using System;
using System.Runtime.InteropServices;
[ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class QaDeviceEnumerator {}
[Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IQaDeviceEnumerator { int EnumAudioEndpoints(); int GetDefaultAudioEndpoint(int flow, int role, out IQaDevice device); }
[Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IQaDevice { int Activate(ref Guid iid, int context, IntPtr parameters, [MarshalAs(UnmanagedType.IUnknown)] out object instance); }
[Guid("5CDF2C82-841E-4546-9722-0CF74078229A"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IQaEndpointVolume {
  int RegisterControlChangeNotify(); int UnregisterControlChangeNotify(); int GetChannelCount(); int SetMasterVolumeLevel();
  int SetMasterVolumeLevelScalar(float level, ref Guid context); int GetMasterVolumeLevel(); int GetMasterVolumeLevelScalar(out float level);
  int SetChannelVolumeLevel(); int SetChannelVolumeLevelScalar(); int GetChannelVolumeLevel(); int GetChannelVolumeLevelScalar();
  int SetMute([MarshalAs(UnmanagedType.Bool)] bool mute, ref Guid context); int GetMute([MarshalAs(UnmanagedType.Bool)] out bool mute);
}
public sealed class QaSpeakers {
  IQaEndpointVolume volume; Guid none = Guid.Empty;
  public QaSpeakers() {
    IQaDevice device; Marshal.ThrowExceptionForHR(((IQaDeviceEnumerator)new QaDeviceEnumerator()).GetDefaultAudioEndpoint(0, 0, out device));
    Guid iid = new Guid("5CDF2C82-841E-4546-9722-0CF74078229A"); object instance;
    Marshal.ThrowExceptionForHR(device.Activate(ref iid, 23, IntPtr.Zero, out instance)); volume = (IQaEndpointVolume)instance;
  }
  public bool Muted { get { bool mute; Marshal.ThrowExceptionForHR(volume.GetMute(out mute)); return mute; } set { Marshal.ThrowExceptionForHR(volume.SetMute(value, ref none)); } }
  public float Level { get { float level; Marshal.ThrowExceptionForHR(volume.GetMasterVolumeLevelScalar(out level)); return level; } set { Marshal.ThrowExceptionForHR(volume.SetMasterVolumeLevelScalar(value, ref none)); } }
}
"@
$speakers = New-Object QaSpeakers
$muted = $speakers.Muted
$previous = $speakers.Level
try {
  $speakers.Level = $Level
  $speakers.Muted = $false
  (New-Object Media.SoundPlayer $Wav).PlaySync()
} finally {
  $speakers.Level = $previous
  $speakers.Muted = $muted
}
"speakers were muted=$muted level=$previous; restored"

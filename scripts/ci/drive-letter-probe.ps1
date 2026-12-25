# drive-letter-probe.ps1: why does an app container get a DOS final path on one drive and not another?
# Windows PowerShell 5.1 and PowerShell 7. Run: powershell -NoProfile -ExecutionPolicy Bypass -File drive-letter-probe.ps1
#
# Read-only toward the system: no DACL of an existing object is set and no setting is changed. It creates
#   one app container profile "rightkit.probe.<id>",
#   one folder <X>:\rkprobe-<id> on each fixed drive (its DACL is given at creation),
#   one build folder %TEMP%\rkprobe-<id>-build,
# and removes all of them, also on error or Ctrl+C. After a hard kill, remove those by hand.
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'probe: Windows only' }

$source = @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using System.Text.RegularExpressions;

static class Probe
{
    [StructLayout(LayoutKind.Sequential)]
    struct StartupInfo
    {
        public int cb;
        public IntPtr reserved, desktop, title;
        public int x, y, xSize, ySize, xChars, yChars, fill, flags;
        public short show, reservedSize;
        public IntPtr reservedData, input, output, error;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct StartupInfoEx { public StartupInfo info; public IntPtr attributes; }
    [StructLayout(LayoutKind.Sequential)]
    struct ProcessInformation { public IntPtr process, thread; public int processId, threadId; }
    [StructLayout(LayoutKind.Sequential)]
    struct SecurityCapabilities { public IntPtr sid, capabilities; public int count, reserved; }
    [StructLayout(LayoutKind.Sequential)]
    struct SecurityAttributes { public int length; public IntPtr descriptor; public int inherit; }
    [StructLayout(LayoutKind.Sequential)]
    struct UnicodeString { public ushort length, maximumLength; public IntPtr buffer; }
    [StructLayout(LayoutKind.Sequential)]
    struct ObjectAttributes { public int length; public IntPtr root, name; public uint attributes; public IntPtr descriptor, quality; }
    [StructLayout(LayoutKind.Sequential)]
    struct BasicLimit
    {
        public long processTime, jobTime;
        public uint flags;
        public UIntPtr minimumSet, maximumSet;
        public uint activeProcesses;
        public UIntPtr affinity;
        public uint priority, scheduling;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct IoCounters { public ulong a, b, c, d, e, f; }
    [StructLayout(LayoutKind.Sequential)]
    struct ExtendedLimit { public BasicLimit basic; public IoCounters io; public UIntPtr processMemory, jobMemory, peakProcess, peakJob; }

    [DllImport("userenv.dll", CharSet = CharSet.Unicode)]
    static extern int CreateAppContainerProfile(string name, string display, string description, IntPtr capabilities, int count, out IntPtr sid);
    [DllImport("userenv.dll", CharSet = CharSet.Unicode)]
    static extern int DeleteAppContainerProfile(string name);
    [DllImport("advapi32.dll")]
    static extern IntPtr FreeSid(IntPtr sid);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, int flags, ref IntPtr size);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool UpdateProcThreadAttribute(IntPtr list, uint flags, IntPtr attribute, IntPtr value, IntPtr size, IntPtr previous, IntPtr returned);
    [DllImport("kernel32.dll")]
    static extern void DeleteProcThreadAttributeList(IntPtr list);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcessW(string application, StringBuilder commandLine, IntPtr processSecurity, IntPtr threadSecurity, bool inherit, uint flags, IntPtr environment, string directory, ref StartupInfoEx startup, out ProcessInformation process);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern IntPtr CreateJobObjectW(IntPtr security, IntPtr name);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool SetInformationJobObject(IntPtr job, int what, ref ExtendedLimit information, uint length);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
    [DllImport("kernel32.dll")]
    static extern bool TerminateJobObject(IntPtr job, uint code);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern uint ResumeThread(IntPtr thread);
    [DllImport("kernel32.dll")]
    static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool GetExitCodeProcess(IntPtr process, out uint code);
    [DllImport("kernel32.dll")]
    static extern bool TerminateProcess(IntPtr process, uint code);
    [DllImport("kernel32.dll")]
    static extern bool CloseHandle(IntPtr handle);
    [DllImport("kernel32.dll")]
    static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32.dll")]
    static extern IntPtr LocalFree(IntPtr memory);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool GetTokenInformation(IntPtr token, int what, out int value, int length, out int returned);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool ConvertStringSecurityDescriptorToSecurityDescriptorW(string sddl, uint revision, out IntPtr descriptor, IntPtr size);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool GetKernelObjectSecurity(IntPtr handle, uint information, byte[] descriptor, uint length, out uint needed);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateDirectoryW(string path, ref SecurityAttributes security);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr security, uint disposition, uint flags, IntPtr template);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true, EntryPoint = "CreateFileW")]
    static extern IntPtr CreateInheritedFile(string name, uint access, uint share, ref SecurityAttributes security, uint disposition, uint flags, IntPtr template);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern uint GetFinalPathNameByHandleW(IntPtr handle, StringBuilder path, uint length, uint flags);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern uint QueryDosDeviceW(string name, [Out] char[] target, uint length);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool GetVolumeNameForVolumeMountPointW(string mountPoint, StringBuilder volume, uint length);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool GetVolumePathNameW(string file, StringBuilder volumePath, uint length);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool GetVolumePathNamesForVolumeNameW(string volume, [Out] char[] names, uint length, out uint returned);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool GetVolumeInformationByHandleW(IntPtr file, StringBuilder volumeName, uint volumeNameSize, out uint serial, out uint componentLength, out uint flags, StringBuilder fileSystem, uint fileSystemSize);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    static extern uint GetDriveTypeW(string root);
    [DllImport("kernel32.dll")]
    static extern uint GetLogicalDrives();
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool DeviceIoControl(IntPtr device, uint code, byte[] input, uint inputLength, byte[] output, uint outputLength, out uint returned, IntPtr overlapped);
    [DllImport("ntdll.dll")]
    static extern int NtOpenSymbolicLinkObject(out IntPtr handle, uint access, ref ObjectAttributes attributes);
    [DllImport("ntdll.dll")]
    static extern int NtQuerySymbolicLinkObject(IntPtr handle, ref UnicodeString target, out uint returned);
    [DllImport("ntdll.dll")]
    static extern int NtQueryObject(IntPtr handle, int what, byte[] information, uint length, out uint returned);
    [DllImport("ntdll.dll")]
    static extern int NtQuerySystemInformation(int what, byte[] information, uint length, out uint returned);

    static readonly IntPtr Invalid = new IntPtr(-1);
    static readonly string[] Forms = { "DOS", "NT", "GUID", "none" };
    static readonly uint[] FormFlags = { 0, 2, 1, 4 };   // VOLUME_NAME_DOS, _NT, _GUID, _NONE

    static int Main(string[] args)
    {
        if (args.Length == 4 && args[0] == "child") return Child(args[1], args[2], args[3]);
        if (args.Length == 2 && args[0] == "cleanup" && Regex.IsMatch(args[1], "^[0-9a-f]{32}$"))
            return Cleanup(args[1], false) ? 0 : 1;
        if (args.Length == 3 && args[0] == "run" && Regex.IsMatch(args[1], "^[0-9a-f]{32}$")) return Parent(args[1], args[2]);
        return 2;
    }

    // ---------------------------------------------------------------- output

    static void Say(string drive, string rest) { Console.WriteLine("probe|" + drive + "|" + Redact(rest)); }

    // Nothing that names a person: profile paths and account SIDs are masked.
    static string Redact(string text)
    {
        string profile = Environment.GetEnvironmentVariable("RKPROBE_PROFILE");
        if (!string.IsNullOrEmpty(profile))
        {
            text = Regex.Replace(text, Regex.Escape(profile).Replace(@"\\", @"[\\/]"), "<profile>", RegexOptions.IgnoreCase);
        }
        text = Regex.Replace(text, @"(?i)\b(Users[\\/])(?!Public\b)[^\\/'""]+", "$1<user>");
        return Regex.Replace(text, @"S-1-5-21(-\d+)+", "S-1-5-21-<redacted>");
    }

    static string Err() { return "error " + Marshal.GetLastWin32Error(); }

    // ---------------------------------------------------------------- shared checks

    static IntPtr OpenFolder(string folder)
    {
        // As git opens its folder: no access asked, all sharing, OPEN_EXISTING, BACKUP_SEMANTICS.
        return CreateFileW(folder, 0, 7, IntPtr.Zero, 3, 0x02000000, IntPtr.Zero);
    }

    static void FinalPaths(string drive, string where, string folder)
    {
        IntPtr handle = OpenFolder(folder);
        if (handle == Invalid)
        {
            string problem = "folder not opened, " + Err();
            foreach (string form in Forms) Say(drive, where + "|final-" + form + "|" + problem);
            return;
        }
        for (int i = 0; i < Forms.Length; i++)
        {
            StringBuilder path = new StringBuilder(32768);
            uint length = GetFinalPathNameByHandleW(handle, path, 32768, FormFlags[i]);
            Say(drive, where + "|final-" + Forms[i] + "|" + (length == 0 ? Err() : "ok " + path));
        }
        CloseHandle(handle);
    }

    static string Dos(string name)
    {
        char[] buffer = new char[32768];
        uint length = QueryDosDeviceW(name, buffer, (uint)buffer.Length);
        if (length == 0) return Err();
        List<string> targets = new List<string>();
        foreach (string target in new string(buffer, 0, (int)length).Split(new[] { '\0' }, StringSplitOptions.RemoveEmptyEntries))
            targets.Add(target.StartsWith(@"\??\") ? @"\??\<redirected drive, path withheld>" : target);
        return "ok " + string.Join(" ; ", targets.ToArray());
    }

    static string GuidName(string drive)
    {
        StringBuilder volume = new StringBuilder(260);
        return GetVolumeNameForVolumeMountPointW(drive + @"\", volume, 260) ? volume.ToString() : null;
    }

    // Opens a symbolic link in \GLOBAL??. Returns the NTSTATUS; on success the caller closes the handle.
    static int OpenLink(string name, uint access, out IntPtr handle)
    {
        IntPtr text = Marshal.StringToHGlobalUni(name);
        IntPtr pointer = Marshal.AllocHGlobal(Marshal.SizeOf(typeof(UnicodeString)));
        UnicodeString unicode = new UnicodeString();
        unicode.length = (ushort)(name.Length * 2);
        unicode.maximumLength = (ushort)(name.Length * 2 + 2);
        unicode.buffer = text;
        Marshal.StructureToPtr(unicode, pointer, false);
        ObjectAttributes attributes = new ObjectAttributes();
        attributes.length = Marshal.SizeOf(typeof(ObjectAttributes));
        attributes.name = pointer;
        attributes.attributes = 0x40;   // OBJ_CASE_INSENSITIVE
        int status = NtOpenSymbolicLinkObject(out handle, access, ref attributes);
        Marshal.FreeHGlobal(pointer);
        Marshal.FreeHGlobal(text);
        return status;
    }

    static string LinkTarget(IntPtr handle)
    {
        UnicodeString target = new UnicodeString();
        target.maximumLength = 4096;
        target.buffer = Marshal.AllocHGlobal(4096);
        uint returned;
        int status = NtQuerySymbolicLinkObject(handle, ref target, out returned);
        string text = status < 0 ? "status 0x" + status.ToString("x8") : Marshal.PtrToStringUni(target.buffer, target.length / 2);
        Marshal.FreeHGlobal(target.buffer);
        return text.StartsWith(@"\??\") ? @"\??\<path withheld>" : text;
    }

    // ---------------------------------------------------------------- inside the container

    static int Child(string drive, string folder, string outsideGuid)
    {
        IntPtr token;
        int contained, returned;
        if (!OpenProcessToken(GetCurrentProcess(), 8, out token) || !GetTokenInformation(token, 29, out contained, 4, out returned) || contained == 0)
        {
            Say(drive, "inside|contained|NO, nothing asked");
            return 3;
        }
        Say(drive, "inside|contained|yes");
        Say(drive, "inside|QueryDosDevice|" + Dos(drive));

        StringBuilder volume = new StringBuilder(260);
        bool named = GetVolumeNameForVolumeMountPointW(drive + @"\", volume, 260);
        Say(drive, "inside|GetVolumeNameForVolumeMountPoint|" + (named ? "ok " + volume : Err()));

        StringBuilder mount = new StringBuilder(32768);
        bool mounted = GetVolumePathNameW(folder, mount, 32768);
        Say(drive, "inside|GetVolumePathName|" + (mounted ? "ok " + mount : Err()));

        IntPtr handle = OpenFolder(folder);
        if (handle == Invalid) Say(drive, "inside|GetVolumeInformationByHandle|folder not opened, " + Err());
        else
        {
            uint serial, component, flags;
            StringBuilder label = new StringBuilder(261), system = new StringBuilder(261);
            bool read = GetVolumeInformationByHandleW(handle, label, 261, out serial, out component, out flags, system, 261);
            Say(drive, "inside|GetVolumeInformationByHandle|" + (read ? "ok fs=" + system + " flags=0x" + flags.ToString("x8") : Err()));
            CloseHandle(handle);
        }

        OpenDevice(drive, @"inside|open \\.\" + drive + " access 0", @"\\.\" + drive);
        OpenDevice(drive, "inside|open-NUL", @"\\.\NUL");
        OpenDevice(drive, "inside|open-MountPointManager", @"\\.\MountPointManager");

        InsideLink(drive, "inside|link-letter", @"\GLOBAL??\" + drive);
        if (outsideGuid == "-") Say(drive, "inside|link-volume-guid|not run: no GUID name outside");
        else InsideLink(drive, "inside|link-volume-guid", @"\GLOBAL??\" + outsideGuid);

        FinalPaths(drive, "inside", folder);
        return 0;
    }

    static void OpenDevice(string drive, string label, string name)
    {
        IntPtr handle = CreateFileW(name, 0, 7, IntPtr.Zero, 3, 0, IntPtr.Zero);
        Say(drive, label + "|" + (handle == Invalid ? Err() : "ok"));
        if (handle != Invalid) CloseHandle(handle);
    }

    static void InsideLink(string drive, string label, string name)
    {
        IntPtr handle;
        int status = OpenLink(name, 1, out handle);   // SYMBOLIC_LINK_QUERY
        if (status < 0) { Say(drive, label + "|status 0x" + status.ToString("x8")); return; }
        Say(drive, label + "|ok -> " + LinkTarget(handle));
        CloseHandle(handle);
    }

    // ---------------------------------------------------------------- outside the container

    static string Sd(IntPtr handle)
    {
        byte[] bytes = new byte[65536];
        uint needed;
        // OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION
        if (!GetKernelObjectSecurity(handle, 5, bytes, (uint)bytes.Length, out needed)) return "not read, " + Err();
        return new RawSecurityDescriptor(bytes, 0).GetSddlForm(AccessControlSections.Owner | AccessControlSections.Access);
    }

    static void DeviceSd(string drive, string label, string name)
    {
        IntPtr handle = CreateFileW(name, 0x20000, 7, IntPtr.Zero, 3, 0, IntPtr.Zero);   // READ_CONTROL
        if (handle == Invalid) { Say(drive, label + "|not opened for READ_CONTROL, " + Err()); return; }
        Say(drive, label + "|" + Sd(handle));
        CloseHandle(handle);
    }

    static void OutsideLink(string drive, string label, string name, long boot)
    {
        IntPtr handle;
        int status = OpenLink(name, 0x20001, out handle);   // READ_CONTROL | SYMBOLIC_LINK_QUERY
        if (status < 0) { Say(drive, label + "|status 0x" + status.ToString("x8")); return; }
        Say(drive, label + "|target " + LinkTarget(handle) + " | " + Sd(handle));
        // OBJECT_BASIC_INFORMATION: 56 bytes, CreationTime at 48, filled for symbolic links.
        byte[] information = new byte[56];
        uint returned;
        status = NtQueryObject(handle, 0, information, 56, out returned);
        long made = status < 0 ? 0 : BitConverter.ToInt64(information, 48);
        Say(drive, label + "|created " + (made <= 0 || boot <= 0 ? "unknown"
            : ((made - boot) / 10000000) + " s after boot (" + DateTime.FromFileTimeUtc(made).ToString("u") + ")"));
        CloseHandle(handle);
    }

    static long BootTime()
    {
        byte[] information = new byte[48];   // SYSTEM_TIMEOFDAY_INFORMATION, BootTime first
        uint returned;
        return NtQuerySystemInformation(3, information, 48, out returned) < 0 ? 0 : BitConverter.ToInt64(information, 0);
    }

    static void Outside(string drive, string folder, long boot)
    {
        uint type = GetDriveTypeW(drive + @"\");
        Say(drive, "outside|GetDriveType|" + type + " (" + TypeName(type) + ")");
        string dos = Dos(drive);
        Say(drive, "outside|QueryDosDevice|" + dos);
        string guid = GuidName(drive);
        Say(drive, "outside|GetVolumeNameForVolumeMountPoint|" + (guid ?? "failed"));
        if (guid != null)
        {
            string bare = guid.Substring(4).TrimEnd('\\');
            Say(drive, "outside|QueryDosDevice-volume-guid|" + Dos(bare));
            char[] names = new char[32768];
            uint returned;
            if (!GetVolumePathNamesForVolumeNameW(guid, names, (uint)names.Length, out returned)) Say(drive, "outside|mount-points|" + Err());
            else
            {
                List<string> letters = new List<string>();
                int folders = 0;
                foreach (string name in new string(names, 0, (int)returned).Split(new[] { '\0' }, StringSplitOptions.RemoveEmptyEntries))
                    if (name.Length == 3) letters.Add(name); else folders++;
                Say(drive, "outside|mount-points|letters " + string.Join(" ", letters.ToArray()) + ", folder mounts " + folders);
            }
        }
        // mountvol with /L only lists.
        string output, error;
        int code = Plain(Path.Combine(Environment.SystemDirectory, "mountvol.exe"), drive + @"\ /L", Environment.SystemDirectory, out output, out error);
        Say(drive, "outside|mountvol /L|exit " + code + " " + output.Trim());

        if (dos.StartsWith(@"ok \Device\"))
        {
            string device = dos.Substring(3).Split(' ')[0];
            Say(drive, "outside|volume-device|" + device);
            DeviceSd(drive, "outside|volume-device-sd", @"\\?\GLOBALROOT" + device);
        }
        else Say(drive, "outside|volume-device-sd|not run: no \\Device target");
        OutsideLink(drive, "outside|link-letter", @"\GLOBAL??\" + drive, boot);
        if (guid != null) OutsideLink(drive, "outside|link-volume-guid", @"\GLOBAL??\" + guid.Substring(4).TrimEnd('\\'), boot);

        Storage(drive);
        IntPtr handle = OpenFolder(folder);
        if (handle != Invalid)
        {
            uint serial, component, flags;
            StringBuilder label = new StringBuilder(261), system = new StringBuilder(261);
            if (GetVolumeInformationByHandleW(handle, label, 261, out serial, out component, out flags, system, 261))
                Say(drive, "outside|volume|fs=" + system + " flags=0x" + flags.ToString("x8") + " label-is-Temporary-Storage=" + (label.ToString() == "Temporary Storage"));
            else Say(drive, "outside|volume|" + Err());
            CloseHandle(handle);
        }
        Say(drive, "outside|temporary-disk-marks|DATALOSS_WARNING_README=" + File.Exists(drive + @"\DATALOSS_WARNING_README.txt")
            + " pagefile=" + File.Exists(drive + @"\pagefile.sys"));
        FinalPaths(drive, "outside", folder);
    }

    static string TypeName(uint type)
    {
        string[] names = { "unknown", "no root", "removable", "fixed", "remote", "cdrom", "ramdisk" };
        return type < names.Length ? names[type] : "?";
    }

    static void Storage(string drive)
    {
        IntPtr handle = CreateFileW(@"\\.\" + drive, 0, 7, IntPtr.Zero, 3, 0, IntPtr.Zero);
        if (handle == Invalid) { Say(drive, "outside|storage|volume not opened, " + Err()); return; }
        uint returned;
        byte[] query = new byte[12];   // STORAGE_PROPERTY_QUERY: StorageDeviceProperty, PropertyStandardQuery
        byte[] answer = new byte[1024];
        if (DeviceIoControl(handle, 0x002D1400, query, 12, answer, 1024, out returned, IntPtr.Zero) && returned >= 32)
            // STORAGE_DEVICE_DESCRIPTOR: RemovableMedia at 10, BusType at 28 (14 virtual, 15 file-backed virtual).
            Say(drive, "outside|storage|removable-media=" + (answer[10] != 0) + " bus-type=" + BitConverter.ToInt32(answer, 28));
        else Say(drive, "outside|storage|property " + Err());
        byte[] plug = new byte[8];   // STORAGE_HOTPLUG_INFO
        if (DeviceIoControl(handle, 0x002D0C14, null, 0, plug, 8, out returned, IntPtr.Zero))
            Say(drive, "outside|hotplug|media-removable=" + (plug[4] != 0) + " media-hotplug=" + (plug[5] != 0) + " device-hotplug=" + (plug[6] != 0));
        else Say(drive, "outside|hotplug|" + Err());
        CloseHandle(handle);
    }

    // ---------------------------------------------------------------- processes

    static int Plain(string exe, string arguments, string directory, out string output, out string error)
    {
        ProcessStartInfo start = new ProcessStartInfo(exe, arguments);
        start.UseShellExecute = false;
        start.CreateNoWindow = true;
        start.WorkingDirectory = directory;
        start.RedirectStandardOutput = true;
        start.RedirectStandardError = true;
        try
        {
            using (Process process = Process.Start(start))
            {
                StringBuilder errors = new StringBuilder();
                process.ErrorDataReceived += delegate(object s, DataReceivedEventArgs e) { if (e.Data != null) errors.AppendLine(e.Data); };
                process.BeginErrorReadLine();
                output = process.StandardOutput.ReadToEnd();
                process.WaitForExit();
                error = errors.ToString();
                return process.ExitCode;
            }
        }
        catch (Exception e) { output = ""; error = "not started: " + e.Message; return -1; }
    }

    class Result
    {
        public string Output = "", Error = "", Problem = null;
        public uint Code;
    }

    static IntPtr Inherited(string path, uint access, uint disposition)
    {
        SecurityAttributes security = new SecurityAttributes();
        security.length = Marshal.SizeOf(typeof(SecurityAttributes));
        security.inherit = 1;
        return CreateInheritedFile(path, access, 7, ref security, disposition, 0x80, IntPtr.Zero);
    }

    static string Text(string path)
    {
        try
        {
            using (FileStream stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                return new StreamReader(stream, Encoding.UTF8).ReadToEnd();
        }
        catch (Exception e) { return "(capture not read: " + e.GetType().Name + ")"; }
    }

    // Runs inside the app container. The standard handles are files we open and it inherits.
    static Result Contained(IntPtr sid, string exe, string commandLine, string directory, string capture)
    {
        Result result = new Result();
        string input = Path.Combine(capture, "in"), output = Path.Combine(capture, "out"), error = Path.Combine(capture, "err");
        IntPtr inHandle = Inherited(input, 0x80000000, 4);    // GENERIC_READ, OPEN_ALWAYS
        IntPtr outHandle = Inherited(output, 0x40000000, 2);  // GENERIC_WRITE, CREATE_ALWAYS
        IntPtr errHandle = Inherited(error, 0x40000000, 2);
        SecurityCapabilities capabilities = new SecurityCapabilities();
        capabilities.sid = sid;
        IntPtr value = Marshal.AllocHGlobal(Marshal.SizeOf(typeof(SecurityCapabilities)));
        Marshal.StructureToPtr(capabilities, value, false);
        IntPtr size = IntPtr.Zero;
        InitializeProcThreadAttributeList(IntPtr.Zero, 1, 0, ref size);
        IntPtr list = Marshal.AllocHGlobal(size);
        IntPtr job = IntPtr.Zero;
        bool listed = false;
        try
        {
            if (inHandle == Invalid || outHandle == Invalid || errHandle == Invalid) { result.Problem = "capture files not opened"; return result; }
            listed = InitializeProcThreadAttributeList(list, 1, 0, ref size);
            // PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES
            if (!listed || !UpdateProcThreadAttribute(list, 0, new IntPtr(0x20009), value, new IntPtr(Marshal.SizeOf(typeof(SecurityCapabilities))), IntPtr.Zero, IntPtr.Zero))
            { result.Problem = "attribute list, " + Err(); return result; }
            StartupInfoEx startup = new StartupInfoEx();
            startup.info.cb = Marshal.SizeOf(typeof(StartupInfoEx));
            startup.info.flags = 0x100;   // STARTF_USESTDHANDLES
            startup.info.input = inHandle;
            startup.info.output = outHandle;
            startup.info.error = errHandle;
            startup.attributes = list;
            ProcessInformation process;
            // CREATE_SUSPENDED | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT
            if (!CreateProcessW(exe, new StringBuilder(commandLine), IntPtr.Zero, IntPtr.Zero, true, 0x08080004, IntPtr.Zero, directory, ref startup, out process))
            { result.Problem = "not started in the container, " + Err(); return result; }
            job = CreateJobObjectW(IntPtr.Zero, IntPtr.Zero);
            ExtendedLimit limit = new ExtendedLimit();
            limit.basic.flags = 0x2000;   // KILL_ON_JOB_CLOSE
            SetInformationJobObject(job, 9, ref limit, (uint)Marshal.SizeOf(typeof(ExtendedLimit)));
            bool jobbed = AssignProcessToJobObject(job, process.process);
            ResumeThread(process.thread);
            if (WaitForSingleObject(process.process, 60000) != 0)
            {
                result.Problem = "timed out after 60 s";
                if (jobbed) TerminateJobObject(job, 1); else TerminateProcess(process.process, 1);
                WaitForSingleObject(process.process, 5000);
            }
            if (!GetExitCodeProcess(process.process, out result.Code)) result.Code = 1;
            CloseHandle(process.thread);
            CloseHandle(process.process);
        }
        finally
        {
            if (job != IntPtr.Zero) CloseHandle(job);
            if (listed) DeleteProcThreadAttributeList(list);
            Marshal.FreeHGlobal(list);
            Marshal.FreeHGlobal(value);
            if (inHandle != Invalid) CloseHandle(inHandle);
            if (outHandle != Invalid) CloseHandle(outHandle);
            if (errHandle != Invalid) CloseHandle(errHandle);
        }
        result.Output = Text(output);
        result.Error = Text(error);
        return result;
    }

    static string Quote(string argument)
    {
        if (argument.Length > 0 && argument.IndexOfAny(new[] { ' ', '\t', '"' }) < 0) return argument;
        string escaped = Regex.Replace(argument, "(\\\\*)\"", "$1$1\\\"");
        return "\"" + Regex.Replace(escaped, @"(\\+)$", "$1$1") + "\"";
    }

    // ---------------------------------------------------------------- the git test

    class Step
    {
        public bool Linked;
        public string Name, File;
        public string[] Args;
        public Step(bool linked, string file, string name, params string[] args) { Linked = linked; File = file; Name = name; Args = args; }
    }

    static List<Step> Steps(string worktree)
    {
        List<Step> s = new List<Step>();
        s.Add(new Step(false, "a.txt", "add-base", "add", "-A"));
        s.Add(new Step(false, null, "commit-base", "commit", "-m", "base"));
        s.Add(new Step(false, null, "switch-new-topic", "switch", "-c", "topic"));
        s.Add(new Step(false, "t.txt", "add-topic", "add", "-A"));
        s.Add(new Step(false, null, "commit-topic", "commit", "-m", "topic"));
        s.Add(new Step(false, null, "switch-main", "switch", "main"));
        s.Add(new Step(false, "m.txt", "add-main", "add", "-A"));
        s.Add(new Step(false, null, "commit-main", "commit", "-m", "main"));
        s.Add(new Step(false, null, "merge-topic", "merge", "--no-edit", "topic"));
        s.Add(new Step(false, null, "checkout-topic", "checkout", "topic"));
        s.Add(new Step(false, null, "checkout-main", "checkout", "main"));
        s.Add(new Step(false, null, "ls-files", "ls-files"));
        s.Add(new Step(false, null, "check-attr", "check-attr", "eol", "--", "a.txt"));
        s.Add(new Step(false, null, "worktree-add", "worktree", "add", worktree, "-b", "side"));
        s.Add(new Step(true, "w.txt", "wt-add", "add", "-A"));
        s.Add(new Step(true, null, "wt-commit", "commit", "-m", "side"));
        s.Add(new Step(true, null, "wt-switch-new", "switch", "-c", "side2"));
        s.Add(new Step(true, null, "wt-checkout", "checkout", "side"));
        s.Add(new Step(true, null, "wt-ls-files", "ls-files"));
        s.Add(new Step(true, null, "wt-check-attr", "check-attr", "eol", "--", "w.txt"));
        s.Add(new Step(false, null, "merge-side", "merge", "--no-edit", "side"));
        return s;
    }

    static string Slashes(string path) { return path.Replace('\\', '/'); }

    static string GitTest(string drive, string mode, IntPtr sid, string git, string folder, string elsewhere, string capture)
    {
        string label = "git-" + mode;
        string root = Path.Combine(folder, mode), repo = Path.Combine(root, "repo"), worktree = Path.Combine(root, "wt");
        Directory.CreateDirectory(root);
        string output, error;
        // The repository is made outside; everything after runs inside.
        int made = Plain(git, "init -q " + Quote(repo), root, out output, out error);
        if (made != 0)
        {
            Say(drive, label + "|init-outside|exit " + made + " " + error.Trim());
            return "blocked: init";
        }
        File.WriteAllText(Path.Combine(repo, ".gitattributes"), "*.txt text eol=lf\n");
        List<Step> steps = Steps(Slashes(worktree));
        int passed = 0;
        string first = null;
        foreach (Step step in steps)
        {
            string tree = step.Linked ? worktree : repo;
            if (step.Linked && !File.Exists(Path.Combine(worktree, ".git")))
            {
                Say(drive, label + "|" + step.Name + "|not run: no linked worktree");
                if (first == null) first = step.Name;
                continue;
            }
            if (step.File != null)
            {
                try { File.WriteAllText(Path.Combine(tree, step.File), step.Name + "\n"); }
                catch (Exception e) { Say(drive, label + "|" + step.Name + "|file not written: " + e.GetType().Name); }
            }
            StringBuilder command = new StringBuilder(Quote(git));
            string directory = tree;
            if (mode == "b")
            {
                directory = elsewhere;
                string gitDir = step.Linked ? Path.Combine(repo, ".git", "worktrees", "wt") : Path.Combine(repo, ".git");
                foreach (string argument in new[] { "--git-dir=" + Slashes(gitDir), "--work-tree=" + Slashes(tree),
                    "-c", "core.symlinks=false", "-c", "gc.auto=0", "-c", "maintenance.auto=false" })
                    command.Append(' ').Append(Quote(argument));
            }
            foreach (string argument in step.Args) command.Append(' ').Append(Quote(argument));
            Result result = Contained(sid, git, command.ToString(), directory, capture);
            bool ok = result.Problem == null && result.Code == 0;
            if (ok) passed++;
            else if (first == null) first = step.Name;
            Say(drive, label + "|" + step.Name + "|" + (result.Problem ?? "exit " + unchecked((int)result.Code) + " (0x" + result.Code.ToString("x8") + ")"));
            int shown = 0;
            foreach (string line in result.Error.Split(new[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries))
            {
                Say(drive, label + "|" + step.Name + "|stderr|" + line);
                if (++shown == 20) break;
            }
        }
        return passed + "/" + steps.Count + (first == null ? " pass" : " first fail " + first);
    }

    // ---------------------------------------------------------------- parent, folders, cleanup

    static List<string> FixedDrives()
    {
        List<string> drives = new List<string>();
        uint mask = GetLogicalDrives();
        for (int i = 0; i < 26; i++)
        {
            string drive = (char)('A' + i) + ":";
            if ((mask & (1u << i)) != 0 && GetDriveTypeW(drive + @"\") == 3) drives.Add(drive);
        }
        return drives;
    }

    // A new folder with its own protected DACL: us, SYSTEM, Administrators and the container.
    static void CreateOwned(string path, string user, string container, string containerRights)
    {
        string sddl = "O:" + user + "D:P(A;OICI;FA;;;" + user + ")(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;" + containerRights + ";;;" + container + ")";
        SecurityAttributes security = new SecurityAttributes();
        security.length = Marshal.SizeOf(typeof(SecurityAttributes));
        if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl, 1, out security.descriptor, IntPtr.Zero))
            throw new InvalidOperationException("descriptor, " + Err());
        bool created = CreateDirectoryW(path, ref security);
        int problem = Marshal.GetLastWin32Error();
        LocalFree(security.descriptor);
        if (!created) throw new InvalidOperationException("folder not created, error " + problem);
    }

    // Never goes through a reparse point: the link itself is removed.
    static void Delete(string path)
    {
        FileAttributes attributes = File.GetAttributes(path);
        bool directory = (attributes & FileAttributes.Directory) != 0;
        if (directory && (attributes & FileAttributes.ReparsePoint) == 0)
            foreach (string entry in Directory.GetFileSystemEntries(path)) Delete(entry);
        if ((attributes & FileAttributes.ReparsePoint) == 0) File.SetAttributes(path, directory ? FileAttributes.Directory : FileAttributes.Normal);
        if (directory) Directory.Delete(path, false); else File.Delete(path);
    }

    static bool Cleanup(string id, bool report)
    {
        bool clean = true;
        int deleted = DeleteAppContainerProfile("rightkit.probe." + id);
        if (report || deleted != 0) Say("-", "cleanup|profile|HRESULT 0x" + deleted.ToString("x8"));
        clean &= deleted == 0;
        foreach (string drive in FixedDrives())
        {
            string folder = drive + @"\rkprobe-" + id;
            if (!Directory.Exists(folder)) continue;
            string problem = null;
            for (int attempt = 0; attempt < 5 && Directory.Exists(folder); attempt++)
            {
                try { Delete(folder); }
                catch (Exception e) { problem = e.Message; System.Threading.Thread.Sleep(1000); }
            }
            bool gone = !Directory.Exists(folder);
            Say(drive, "cleanup|folder " + folder + "|" + (gone ? "removed" : "LEFT BEHIND: " + problem));
            clean &= gone;
        }
        return clean;
    }

    static int Parent(string id, string git)
    {
        List<string> drives = FixedDrives();
        string system = Path.GetPathRoot(Environment.SystemDirectory).Substring(0, 2).ToUpperInvariant();
        drives.Remove(system);
        drives.Insert(0, system);
        string user = WindowsIdentity.GetCurrent().User.Value;
        long boot = BootTime();
        Say("-", "drives|fixed: " + string.Join(" ", drives.ToArray()) + ", system " + system);
        Say("-", "boot|" + (boot > 0 ? DateTime.FromFileTimeUtc(boot).ToString("u") : "unknown"));

        IntPtr sid;
        string name = "rightkit.probe." + id;
        int made = CreateAppContainerProfile(name, name, name, IntPtr.Zero, 0, out sid);
        if (made != 0) { Say("-", "profile|not created, HRESULT 0x" + made.ToString("x8")); return 1; }
        Dictionary<string, Dictionary<string, string>> table = new Dictionary<string, Dictionary<string, string>>();
        try
        {
            string container = new SecurityIdentifier(sid).Value;
            string home = system + @"\rkprobe-" + id;
            string bin = Path.Combine(home, "bin"), config = Path.Combine(home, "home"), elsewhere = Path.Combine(home, "cwd");
            List<string> ready = new List<string>();
            foreach (string drive in drives)
            {
                table[drive] = new Dictionary<string, string>();
                try
                {
                    CreateOwned(drive + @"\rkprobe-" + id, user, container, "0x1301bf");   // modify
                    ready.Add(drive);
                }
                catch (Exception e) { Say(drive, "blocked|" + e.Message); }
            }
            if (!ready.Contains(system)) { Say("-", "blocked|no folder on the system drive"); return 1; }
            CreateOwned(bin, user, container, "0x1200a9");   // read and execute only
            string child = Path.Combine(bin, "probe.exe");
            File.Copy(Assembly.GetExecutingAssembly().Location, child);
            Directory.CreateDirectory(config);
            Directory.CreateDirectory(elsewhere);

            // git, outside and inside, reads only what we wrote: no user or system config.
            foreach (string key in new List<string>(ToStrings(Environment.GetEnvironmentVariables().Keys)))
                if (key.StartsWith("GIT_", StringComparison.OrdinalIgnoreCase)) Environment.SetEnvironmentVariable(key, null);
            string global = Path.Combine(config, "gitconfig");
            File.WriteAllText(global, "[user]\n\tname = probe\n\temail = probe@localhost.invalid\n[init]\n\tdefaultBranch = main\n[safe]\n\tdirectory = *\n");
            Environment.SetEnvironmentVariable("HOME", config);
            Environment.SetEnvironmentVariable("XDG_CONFIG_HOME", config);
            Environment.SetEnvironmentVariable("GIT_CONFIG_GLOBAL", global);
            Environment.SetEnvironmentVariable("GIT_CONFIG_NOSYSTEM", "1");
            Environment.SetEnvironmentVariable("GIT_TERMINAL_PROMPT", "0");

            DeviceSd("-", "outside|sd-NUL", @"\\.\NUL");
            DeviceSd("-", "outside|sd-MountPointManager", @"\\.\MountPointManager");

            foreach (string drive in ready)
            {
                string folder = drive + @"\rkprobe-" + id;
                try
                {
                    Outside(drive, folder, boot);
                    string guid = GuidName(drive);
                    string command = Quote(child) + " child " + drive + " " + Quote(folder) + " " + (guid == null ? "-" : guid.Substring(4).TrimEnd('\\'));
                    Result result = Contained(sid, child, command, bin, bin);
                    foreach (string line in result.Output.Split(new[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries))
                    {
                        Console.WriteLine(line);
                        string[] parts = line.Split('|');
                        if (parts.Length >= 5 && parts[2] == "inside") table[drive][parts[3]] = parts[4];
                    }
                    if (result.Problem != null || result.Code != 0)
                        Say(drive, "inside|child|" + (result.Problem ?? "exit 0x" + result.Code.ToString("x8")) + " " + result.Error.Trim());
                }
                catch (Exception e) { Say(drive, "probe-error|" + e.GetType().Name + ": " + e.Message); }
            }

            foreach (string drive in ready)
            {
                foreach (string mode in new[] { "a", "b" })
                {
                    string summary;
                    try
                    {
                        summary = git == "-" ? "not run: no git"
                            : GitTest(drive, mode, sid, git, drive + @"\rkprobe-" + id, elsewhere, bin);
                    }
                    catch (Exception e) { summary = "probe error " + e.GetType().Name; Say(drive, "git-" + mode + "|probe-error|" + e.Message); }
                    table[drive]["git-" + mode] = summary;
                }
            }
        }
        finally
        {
            FreeSid(sid);
            Cleanup(id, true);
            Verdict(drives, table);
        }
        return 0;
    }

    static IEnumerable<string> ToStrings(System.Collections.ICollection keys)
    {
        foreach (object key in keys) yield return (string)key;
    }

    static string Short(Dictionary<string, string> row, string key)
    {
        string value;
        if (!row.TryGetValue(key, out value)) return "not run";
        if (key.StartsWith("git-")) return value;
        return value.StartsWith("ok") ? "ok" : value;
    }

    static void Verdict(List<string> drives, Dictionary<string, Dictionary<string, string>> table)
    {
        string[] keys = { "final-DOS", "final-NT", "final-GUID", "final-none", "open-MountPointManager", "open-NUL", "git-a", "git-b" };
        Console.WriteLine("probe|verdict|drive | inside DOS | inside NT | inside GUID | inside none | MountPointManager | NUL | git (a) cwd on drive | git (b) cwd on system drive");
        foreach (string drive in drives)
        {
            Dictionary<string, string> row;
            if (!table.TryGetValue(drive, out row)) row = new Dictionary<string, string>();
            List<string> cells = new List<string>();
            cells.Add(drive);
            foreach (string key in keys) cells.Add(Short(row, key));
            Say("verdict", string.Join(" | ", cells.ToArray()));
        }
    }
}
'@

$id = [guid]::NewGuid().ToString('N')
$build = Join-Path ([IO.Path]::GetTempPath()) "rkprobe-$id-build"
$exe = Join-Path $build 'probe.exe'

$csc = @('Framework64', 'FrameworkArm64', 'Framework') |
    ForEach-Object { Join-Path $env:windir "Microsoft.NET\$_\v4.0.30319\csc.exe" } |
    Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $csc) { throw 'probe: blocked: no .NET Framework csc.exe' }

# The real git.exe, not the cmd\git.exe launcher.
$git = '-'
$found = Get-Command git.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
if ($found) {
    $git = $found.Source
    $root = Split-Path (Split-Path $git -Parent) -Parent
    $real = @('mingw64', 'clangarm64', 'mingw32') | ForEach-Object { Join-Path $root "$_\bin\git.exe" } |
        Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    if ($real) { $git = $real }
}

$os = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
$elevated = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
"probe|-|system|build $($os.CurrentBuildNumber).$($os.UBR) $($os.InstallationType), PowerShell $($PSVersionTable.PSVersion), elevated $elevated"
if ($git -eq '-') { 'probe|-|git|not found on PATH: the git test is not run' }
else {
    $inProgramFiles = $git.StartsWith($env:ProgramFiles, [StringComparison]::OrdinalIgnoreCase)
    "probe|-|git|$((& $git --version) -join ' '), under Program Files: $inProgramFiles"
}

# Read by the program to mask profile paths; never printed.
$env:RKPROBE_PROFILE = $env:USERPROFILE
try {
    [void](New-Item -ItemType Directory -Path $build)
    $cs = Join-Path $build 'probe.cs'
    Set-Content -LiteralPath $cs -Value $source -Encoding ASCII
    $compiler = & $csc /nologo '/nowarn:0169,0649' "/out:$exe" $cs
    if ($LASTEXITCODE -ne 0) {
        $compiler | ForEach-Object { "probe|-|compile|$($_.Replace($build, '<build>'))" }
        throw 'probe: blocked: the program did not compile'
    }
    & $exe run $id $git
    if ($LASTEXITCODE -ne 0) { "probe|-|result|the program ended with $LASTEXITCODE" }
}
finally {
    # Again, for a run stopped part way (the profile may exist with no folder yet). Silent after a full run.
    if (Test-Path -LiteralPath $exe) { & $exe cleanup $id }
    Remove-Item Env:\RKPROBE_PROFILE -ErrorAction SilentlyContinue
    for ($attempt = 0; $attempt -lt 5 -and (Test-Path -LiteralPath $build); $attempt++) {
        Remove-Item -LiteralPath $build -Recurse -Force -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $build) { Start-Sleep -Seconds 1 }
    }
    "probe|-|cleanup|build folder removed: $(-not (Test-Path -LiteralPath $build))"
}

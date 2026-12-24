; Install and uninstall steps for a per-user NSIS installer. A Tauri app includes this from its installerHooks
; file and inserts the macros from its hook macros; a plain installer includes it directly. Names and messages come
; from the app.
!include LogicLib.nsh
!include "WordFunc.nsh"
!include WinMessages.nsh

; Stops the app and its helper processes before files are written or removed. Never a tree kill: an in-app update
; starts the installer as a child of the app. MAIN is stopped first in each pass because it owns the helpers.
; MAIN and HELPERS are process names without .exe, HELPERS comma-separated. Aborts after 20 seconds.
!macro RK_STOP_PROCESSES MAIN HELPERS STATUS FAILURE_MESSAGE
  DetailPrint "${STATUS}"
  ; NSIS consumes a single $, so PowerShell variables use $$ here.
  nsExec::Exec '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -Command "$$deadline=(Get-Date).AddSeconds(20); do { $$main=@(Get-Process -Name ${MAIN} -ErrorAction SilentlyContinue); $$eng=@(Get-Process -Name ${HELPERS} -ErrorAction SilentlyContinue); if (($$main.Count + $$eng.Count) -eq 0) { exit 0 }; $$main | Stop-Process -Force -ErrorAction SilentlyContinue; $$eng | Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 200 } while ((Get-Date) -lt $$deadline); exit 1"'
  Pop $0
  StrCmp $0 0 +2 0
    Abort "${FAILURE_MESSAGE}"
  Sleep 500
!macroend

; Deletes the per-user uninstall entries an earlier installer left under DISPLAY_NAME.
!macro RK_REMOVE_LEGACY_UNINSTALL_ENTRY DISPLAY_NAME
  !if "${DISPLAY_NAME}" == ""
    !error "RK_REMOVE_LEGACY_UNINSTALL_ENTRY needs a display name; an empty one matches every entry without one"
  !endif
  StrCpy $R0 0
  rk_legacy_entry_loop:
    EnumRegKey $R1 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall" $R0
    StrCmp $R1 "" rk_legacy_entry_done
    ReadRegStr $R2 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\$R1" "DisplayName"
    StrCmp $R2 "${DISPLAY_NAME}" 0 rk_legacy_entry_next
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\$R1"
    DetailPrint "Removed legacy uninstall entry: ${DISPLAY_NAME}"
  rk_legacy_entry_next:
    IntOp $R0 $R0 + 1
    Goto rk_legacy_entry_loop
  rk_legacy_entry_done:
!macroend

; Removes an earlier installer's folder PARENT\NAME, when it holds anything.
!macro RK_REMOVE_LEGACY_INSTALL_DIR PARENT NAME
  !if "${NAME}" == ""
    !error "RK_REMOVE_LEGACY_INSTALL_DIR needs a folder name; an empty one would remove the whole parent"
  !endif
  ${If} ${FileExists} "${PARENT}\${NAME}\*.*"
    RMDir /r "${PARENT}\${NAME}"
    DetailPrint "Removed legacy install root: ${PARENT}\${NAME}"
  ${EndIf}
!macroend

; Puts $INSTDIR on the user PATH (the unexpanded value, deduplicated so an update does not add it twice) and tells
; new shells. LABEL names the entry in the installer log.
!macro RK_ADD_USER_PATH LABEL
  nsExec::Exec '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -Command "$$inst = \"$INSTDIR\".TrimEnd([char]92); $$k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey(\"Environment\", $$true); $$raw = [string]$$k.GetValue(\"Path\", \"\", [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); $$parts = @($$raw -split \";\" | Where-Object { $$_ -and ($$_.TrimEnd([char]92) -ine $$inst) }); $$parts += $$inst; $$k.SetValue(\"Path\", ($$parts -join \";\"), [Microsoft.Win32.RegistryValueKind]::ExpandString); $$k.Close()"'
  Pop $0
  ${If} $0 != 0
    DetailPrint "${LABEL} PATH entry skipped (code 0x$0). Continuing."
  ${EndIf}
  System::Call 'user32::SendMessageTimeoutW(p 0xffff, i 0x1A, p 0, w "Environment", i 2, i 5000, *p .R9)'
!macroend

!macro RK_REMOVE_USER_PATH LABEL
  nsExec::Exec '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -Command "$$inst = \"$INSTDIR\".TrimEnd([char]92); $$k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey(\"Environment\", $$true); $$raw = [string]$$k.GetValue(\"Path\", \"\", [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); $$parts = @($$raw -split \";\" | Where-Object { $$_ -and ($$_.TrimEnd([char]92) -ine $$inst) }); $$k.SetValue(\"Path\", ($$parts -join \";\"), [Microsoft.Win32.RegistryValueKind]::ExpandString); $$k.Close()"'
  Pop $0
  ${If} $0 != 0
    DetailPrint "${LABEL} PATH entry removal skipped (code 0x$0). Continuing."
  ${EndIf}
  System::Call 'user32::SendMessageTimeoutW(p 0xffff, i 0x1A, p 0, w "Environment", i 2, i 5000, *p .R9)'
!macroend

; Relaunches after a passive in-app update only when /R is absent: the template's .onInstSuccess relaunches with /R,
; and running both launchers opens a second instance. Needs the Tauri template's $UpdateMode and ${MAINBINARYNAME}.
!macro RK_RELAUNCH_AFTER_UPDATE
  ${If} $UpdateMode = 1
    ${GetOptions} $CMDLINE "/R" $R0
    ${If} ${Errors}
      IfFileExists "$INSTDIR\${MAINBINARYNAME}.exe" 0 +2
        Exec '"$INSTDIR\${MAINBINARYNAME}.exe"'
    ${EndIf}
  ${EndIf}
!macroend

; Appends DIR to the user PATH only when it is absent, keeping every existing entry and the REG_EXPAND_SZ kind, and
; tells new shells. Never reads Path through an NSIS string: a value longer than the string limit reads as "" and would
; be replaced by this one entry. Leaves PowerShell's exit code in $R0.
!macro RK_APPEND_USER_PATH DIR
  ; The folder reaches PowerShell through the environment: written into the command, an apostrophe in it ends the string.
  StrCpy $R0 "${DIR}"
  System::Call 'kernel32::SetEnvironmentVariableW(w "RK_PATH_DIR", w R0)'
  nsExec::ExecToStack /TIMEOUT=30000 `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$d=$$env:RK_PATH_DIR;$$k=[Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment',$$true); $$v=[string]$$k.GetValue('Path','','DoNotExpandEnvironmentNames'); $$parts=@(($$v -split ';') | Where-Object { $$_ }); if((($$parts | ForEach-Object { $$_.TrimEnd('\') }) -notcontains $$d)){ $$parts += $$d }; $$k.SetValue('Path',($$parts -join ';'),[Microsoft.Win32.RegistryValueKind]::ExpandString); $$k.Close()"`
  Pop $R0
  Pop $R1
!macroend

!macro RK_BROADCAST_ENVIRONMENT
  SendMessage ${HWND_BROADCAST} ${WM_WININICHANGE} 0 "STR:Environment" /TIMEOUT=5000
!macroend

; Removes DIR. A reparse point there is unlinked, never recursed into, so a planted junction cannot redirect the delete.
; Aborts with FAILURE_MESSAGE when it still holds something.
!macro RK_REMOVE_DIR_NO_FOLLOW DIR FAILURE_MESSAGE
  ${If} ${FileExists} "${DIR}\*.*"
    nsExec::ExecToStack /TIMEOUT=30000 '"$SYSDIR\fsutil.exe" reparsepoint query "${DIR}"'
    Pop $R0
    Pop $R1
    ${If} $R0 = 0
      RMDir "${DIR}"
    ${Else}
      RMDir /r "${DIR}"
    ${EndIf}
    ${If} ${FileExists} "${DIR}\*.*"
      Abort "${FAILURE_MESSAGE}"
    ${EndIf}
  ${EndIf}
!macroend

; Deletes the per-user Start Menu and desktop shortcuts called NAME, whatever they point at.
!macro RK_REMOVE_SHORTCUTS NAME
  !if "${NAME}" == ""
    !error "RK_REMOVE_SHORTCUTS needs a shortcut name"
  !endif
  Delete "$SMPROGRAMS\${NAME}.lnk"
  Delete "$DESKTOP\${NAME}.lnk"
!macroend


; ── Plain installers (no Tauri template) ──────────────────────────────────────
; These use $R7 (PowerShell host), $R8 (restart intent from the updater) and $R9 ("0" only when this install's
; program was running). Folders beside the install folder: .new (staged) and .nsis-previous (rollback).

; Stops only processes running from $INSTDIR. MAIN is the program's process name without .exe, WINDOW its controller
; window class, asked to close first. PROGRAMS is a PowerShell list of quoted paths relative to $INSTDIR.
!macro RK_STOP_OWN_PROCESSES MAIN WINDOW PROGRAMS onError
  ; NSIS runs as x86, and its redirected PowerShell cannot read the image path of a 64-bit process.
  StrCpy $R7 "$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe"
  IfFileExists "$R7" +2 0
  StrCpy $R7 "$SYSDIR\WindowsPowerShell\v1.0\powershell.exe"
  System::Call 'kernel32::SetEnvironmentVariableW(w "RK_INSTALL_ROOT", w "$INSTDIR") i .r0'
  StrCmp $0 "0" ${onError}
  nsExec::ExecToStack `"$R7" -NoProfile -NonInteractive -Command "if (-not [Environment]::Is64BitProcess) { exit 2 }; $$p = Get-Process -Name ${MAIN} -ErrorAction SilentlyContinue | Where-Object { $$_.Path -eq (Join-Path $$env:RK_INSTALL_ROOT '${MAIN}.exe') } | Select-Object -First 1; if (-not $$p) { exit 10 }; [Console]::Write($$p.Id)"`
  Pop $R9
  Pop $3
  StrCmp $R9 "10" rk_stop_helpers
  StrCmp $R9 "0" 0 ${onError}
  ; A same-named helper or a controller belonging to another install must never receive WM_CLOSE.
  FindWindow $1 "${WINDOW}"
  StrCmp $1 "0" rk_stop_helpers
  System::Call 'user32::GetWindowThreadProcessId(p r1, *i .r2) i .r0'
  StrCmp $0 "0" rk_stop_helpers
  StrCmp $2 $3 0 rk_stop_helpers
  System::Call 'user32::PostMessageW(p r1, i 16, p 0, p 0) i .r0'
  StrCmp $0 "0" rk_stop_helpers
  System::Call 'kernel32::OpenProcess(i 0x100000, i 0, i r2) p .r4'
  StrCmp $4 "0" rk_stop_helpers
  System::Call 'kernel32::WaitForSingleObject(p r4, i 5000)'
  System::Call 'kernel32::CloseHandle(p r4)'
rk_stop_helpers:
  ; Allow child shutdown, then release only this installation's remaining locks.
  Sleep 500
  nsExec::Exec `"$R7" -NoProfile -NonInteractive -Command "$$root=$$env:RK_INSTALL_ROOT; foreach ($$rel in ${PROGRAMS}) { $$target=Join-Path $$root $$rel; Get-Process -Name ([IO.Path]::GetFileNameWithoutExtension($$rel)) -ErrorAction SilentlyContinue | Where-Object { $$_.Path -eq $$target } | ForEach-Object { try { $$_.Kill(); if (-not $$_.WaitForExit(5000)) { exit 3 } } catch { if (-not $$_.HasExited) { exit 4 } } } }; exit 0"`
  Pop $0
  StrCmp $0 "0" 0 ${onError}
!macroend

; Sets $0 to "0" only for a Start-menu shortcut that points at $INSTDIR\EXE. Needs RK_STOP_OWN_PROCESSES first.
!macro RK_SHORTCUT_IS_OWN NAME EXE
  System::Call 'kernel32::SetEnvironmentVariableW(w "RK_LINK", w "$SMPROGRAMS\${NAME}.lnk") i .r0'
  StrCmp $0 "0" 0 +3
  StrCpy $0 "1"
  Goto +3
  nsExec::Exec `"$R7" -NoProfile -NonInteractive -Command "$$s=New-Object -ComObject WScript.Shell; if ($$s.CreateShortcut($$env:RK_LINK).TargetPath -eq (Join-Path $$env:RK_INSTALL_ROOT '${EXE}')) { exit 0 }; exit 1"`
  Pop $0
!macroend

; A standalone install restarts what was running; an in-app update passes restart intent before the old program exits.
!macro RK_DEFINE_RESTART_STOPPED EXE
  Function RkRestartStopped
    IfFileExists "$INSTDIR\${EXE}" 0 rk_restart_done
    StrCmp $R8 "1" +2 0
    StrCmp $R9 "0" 0 rk_restart_done
    Exec '"$INSTDIR\${EXE}"'
  rk_restart_done:
  FunctionEnd
!macroend

; One install at a time (the mutex is held until the process exits), and never an older one over a newer one: the older
; label finds the installed version in $1. Then reads the updater's restart hint and keeps it from child processes.
!macro RK_BEGIN_PER_USER_INSTALL MUTEX EXE ENTRY_KEY NEW_VERSION RESTART_ENV busy older
  System::Call 'kernel32::CreateMutexW(p 0, i 0, t "${MUTEX}") p .r0 ?e'
  Pop $1
  StrCmp $1 "183" ${busy}
  IfFileExists "$INSTDIR\${EXE}" 0 rk_version_ok
  ReadRegStr $1 HKCU "${ENTRY_KEY}" "DisplayVersion"
  StrCmp $1 "" rk_version_ok
  ${VersionCompare} "${NEW_VERSION}" "$1" $2
  StrCmp $2 "2" ${older}
rk_version_ok:
  StrCpy $R9 "10"
  ReadEnvStr $R8 "${RESTART_ENV}"
  System::Call 'kernel32::SetEnvironmentVariableW(w "${RESTART_ENV}", p 0)'
!macroend

; Lays the whole payload down beside the install folder. Follow with one RK_REQUIRE_STAGED per required file.
!macro RK_STAGE_PAYLOAD SOURCE failed
  ; The output path moves off the install folder: a process's current directory would block its rename.
  SetOutPath "$TEMP"
  RMDir /r "$INSTDIR.new"
  SetOutPath "$INSTDIR.new"
  ClearErrors
  File /r "${SOURCE}\*"
  IfErrors ${failed}
  SetOutPath "$TEMP"
!macroend

!macro RK_REQUIRE_STAGED FILE failed
  IfFileExists "$INSTDIR.new\${FILE}" 0 ${failed}
!macroend

; Moves the staged folder into place. An earlier .nsis-previous is removed only when it holds both markers; .previous
; belongs to right-release and is never touched. failed: the installed copy is in place. lost: both moves failed.
!macro RK_SWAP_STAGED EXE SECOND_MARKER failed lost
  IfFileExists "$INSTDIR.nsis-previous\*.*" 0 rk_rotation_done
  IfFileExists "$INSTDIR.nsis-previous\${EXE}" 0 ${failed}
  IfFileExists "$INSTDIR.nsis-previous\${SECOND_MARKER}" 0 ${failed}
  RMDir /r "$INSTDIR.nsis-previous"
rk_rotation_done:
  ClearErrors
  IfFileExists "$INSTDIR\${EXE}" 0 rk_no_previous
  Rename "$INSTDIR" "$INSTDIR.nsis-previous"
  IfErrors ${failed}
  Goto rk_move_new
rk_no_previous:
  RMDir "$INSTDIR"
rk_move_new:
  ClearErrors
  Rename "$INSTDIR.new" "$INSTDIR"
  IfErrors 0 rk_swapped
  IfFileExists "$INSTDIR.nsis-previous\${EXE}" 0 ${failed}
  ClearErrors
  Rename "$INSTDIR.nsis-previous" "$INSTDIR"
  IfErrors ${lost}
  Goto ${failed}
rk_swapped:
!macroend

!macro RK_DISCARD_STAGED
  RMDir /r "$INSTDIR.new"
  Call RkRestartStopped
!macroend

; Runs "CLI ARGS" from $INSTDIR unless "CLI settings get SETTING --json" reports value false.
!macro RK_RUN_UNLESS_SETTING_FALSE CLI SETTING ARGS
  nsExec::Exec `"$R7" -NoProfile -NonInteractive -Command "$$s = & (Join-Path $$env:RK_INSTALL_ROOT '${CLI}') settings get ${SETTING} --json | ConvertFrom-Json; if ($$s.value -eq $$false) { exit 1 }; exit 0"`
  Pop $0
  StrCmp $0 "0" 0 rk_setting_off
  nsExec::Exec '"$INSTDIR\${CLI}" ${ARGS}'
  Pop $0
rk_setting_off:
!macroend

; Removes $INSTDIR\SUBDIR from the user PATH (the entry RK_APPEND_USER_PATH added), and only that entry.
!macro RK_REMOVE_INSTALL_PATH SUBDIR
  nsExec::Exec `"$R7" -NoProfile -NonInteractive -Command "$$d=Join-Path $$env:RK_INSTALL_ROOT '${SUBDIR}'; $$k=[Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $$true); if ($$k) { $$v=[string]$$k.GetValue('Path','',[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); $$n=(@($$v -split ';' | Where-Object { $$_ -and $$_.TrimEnd('\') -ine $$d }) -join ';'); if ($$n -ne $$v) { $$k.SetValue('Path', $$n, [Microsoft.Win32.RegistryValueKind]::ExpandString) } }"`
  Pop $0
  SendMessage 0xFFFF 0x001A 0 "STR:Environment" /TIMEOUT=5000
!macroend

; The install folder stops inheriting: SYSTEM and Administrators keep full control, the user may read, run and delete.
!macro RK_HARDEN_INSTALL_ACL
  nsExec::Exec `"$R7" -NoProfile -NonInteractive -Command "$$me='*'+[Security.Principal.WindowsIdentity]::GetCurrent().User.Value; & (Join-Path $$env:SystemRoot 'System32\icacls.exe') $$env:RK_INSTALL_ROOT /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' ($$me+':(OI)(CI)(RX,D,DC)') '*S-1-3-4:(OI)(CI)(RX,D,DC)' /Q; exit $$LASTEXITCODE"`
  Pop $0
!macroend

; Defines Function RkSetShortcutAumid: sets System.AppUserModel.ID on $SMPROGRAMS\NAME.lnk through IPersistFile and
; IPropertyStore (vtable indexes: IUnknown 0-2, IPersistFile Load 5 and Save 6, IPropertyStore SetValue 6 and Commit 7).
; A failure leaves the shortcut as CreateShortcut made it.
!macro RK_DEFINE_SHORTCUT_IDENTITY NAME AUMID
  Function RkSetShortcutAumid
    Push $R0
    Push $R1
    Push $R2
    Push $R3
    Push $R4
    Push $R5
    System::Call 'ole32::CoInitialize(p 0)'
    System::Call 'ole32::CoCreateInstance(g "{00021401-0000-0000-C000-000000000046}", p 0, i 1, g "{0000010b-0000-0000-C000-000000000046}", *p .R0)i .R5'
    StrCmp $R0 "0" rk_aumid_uninit
    System::Call '$R0->5(w "$SMPROGRAMS\${NAME}.lnk", i 2)i .R5'
    StrCmp $R5 "0" 0 rk_aumid_release
    System::Call '$R0->0(g "{886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99}", *p .R1)i .R5'
    StrCmp $R1 "0" rk_aumid_release
    System::Alloc 20
    Pop $R2
    System::Alloc 24
    Pop $R3
    System::Call 'propsys::PSPropertyKeyFromString(w "{9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3} 5", p $R2)i .R5'
    ; InitPropVariantFromString is an inline, not a propsys export: the VT_LPWSTR PROPVARIANT is built by hand, its
    ; string from SHStrDupW (CoTaskMem) so PropVariantClear frees it.
    System::Call 'shlwapi::SHStrDupW(w "${AUMID}", *p .R4)i .R5'
    System::Call '*$R3(&i2 31, &i2 0, &i2 0, &i2 0, p $R4)'
    System::Call '$R1->6(p $R2, p $R3)i .R5'
    System::Call '$R1->7()i .R5'
    System::Call 'ole32::PropVariantClear(p $R3)'
    System::Free $R3
    System::Free $R2
    System::Call '$R1->2()'
    System::Call '$R0->6(w "$SMPROGRAMS\${NAME}.lnk", i 1)i .R5'
  rk_aumid_release:
    System::Call '$R0->2()'
  rk_aumid_uninit:
    System::Call 'ole32::CoUninitialize()'
    Pop $R5
    Pop $R4
    Pop $R3
    Pop $R2
    Pop $R1
    Pop $R0
  FunctionEnd
!macroend

; Creates or re-identifies the Start-menu shortcut NAME, never one pointing elsewhere, then drops this install's
; shortcut under OLD_NAME. Needs RK_DEFINE_SHORTCUT_IDENTITY for NAME.
!macro RK_INSTALL_OWN_SHORTCUT NAME OLD_NAME EXE
  IfFileExists "$SMPROGRAMS\${NAME}.lnk" 0 rk_make_shortcut
  !insertmacro RK_SHORTCUT_IS_OWN "${NAME}" "${EXE}"
  StrCmp $0 "0" rk_set_shortcut_id rk_shortcut_done
rk_make_shortcut:
  ClearErrors
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\${EXE}"
  IfErrors rk_shortcut_done
rk_set_shortcut_id:
  Call RkSetShortcutAumid
  IfFileExists "$SMPROGRAMS\${OLD_NAME}.lnk" 0 rk_shortcut_done
  !insertmacro RK_SHORTCUT_IS_OWN "${OLD_NAME}" "${EXE}"
  StrCmp $0 "0" 0 rk_shortcut_done
  Delete "$SMPROGRAMS\${OLD_NAME}.lnk"
rk_shortcut_done:
!macroend

!macro RK_DELETE_OWN_SHORTCUT NAME EXE
  ${If} ${FileExists} "$SMPROGRAMS\${NAME}.lnk"
    !insertmacro RK_SHORTCUT_IS_OWN "${NAME}" "${EXE}"
    ${If} $0 S== "0"
      Delete "$SMPROGRAMS\${NAME}.lnk"
    ${EndIf}
  ${EndIf}
!macroend

; The end of an uninstall, after the app's own file list: the uninstaller, the folder only when empty (user data is
; never swept), and the rollback copy only when it holds both markers.
!macro RK_REMOVE_INSTALL_FOLDER EXE SECOND_MARKER
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  IfFileExists "$INSTDIR.nsis-previous\${EXE}" 0 rk_previous_kept
  IfFileExists "$INSTDIR.nsis-previous\${SECOND_MARKER}" 0 rk_previous_kept
  RMDir /r "$INSTDIR.nsis-previous"
rk_previous_kept:
!macroend

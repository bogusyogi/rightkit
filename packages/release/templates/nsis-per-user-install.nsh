; Install and uninstall steps for a plain (non-Tauri) per-user NSIS installer. Names, lists and messages come from the
; app. Uses $R7 (PowerShell host), $R8 (restart intent from the updater) and $R9 ("0" only when
; this install's program was running). Folders beside the install folder: .new (staged) and .nsis-previous (rollback).

!include LogicLib.nsh
!include "WordFunc.nsh"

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

; Adds $INSTDIR\SUBDIR to the user PATH once. The value is read unexpanded and written back as REG_EXPAND_SZ.
!macro RK_ADD_INSTALL_PATH SUBDIR
  nsExec::Exec `"$R7" -NoProfile -NonInteractive -Command "$$d=Join-Path $$env:RK_INSTALL_ROOT '${SUBDIR}'; $$k=[Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment'); $$v=[string]$$k.GetValue('Path','',[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); if (@($$v -split ';' | Where-Object { $$_.TrimEnd('\') -ieq $$d }).Count -eq 0) { $$k.SetValue('Path', ((@($$v -split ';' | Where-Object { $$_ }) + $$d) -join ';'), [Microsoft.Win32.RegistryValueKind]::ExpandString) }"`
  Pop $0
  SendMessage 0xFFFF 0x001A 0 "STR:Environment" /TIMEOUT=5000
!macroend

; Removes the entry RK_ADD_INSTALL_PATH added, and only that entry.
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

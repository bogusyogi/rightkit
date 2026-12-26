; The rules of a Windows install, once, for every app. The shared Tauri template (nsis-in-place-upgrade.nsi) and a
; plain installer use the same macros. A Tauri app includes this from its installerHooks file (the other hooks files
; here include it themselves); a plain installer includes it directly. Names and messages come from the app.
;
; The rules: one install at a time; never an older build over a newer one; the new files are staged beside the install
; folder, checked, then swapped in, and the old folder comes back if the swap fails; files the installer did not write
; are kept; programs running from the install folder are asked to close, then stopped; only shortcuts that open our
; program are touched; the install folder is closed to writes; what was running is started again.
;
; Folders beside the install folder: .new (staged) and .nsis-previous (rollback).
!ifndef RK_APP_HOOKS_INCLUDED
!define RK_APP_HOOKS_INCLUDED
!define RK_TEMPLATES "${__FILEDIR__}"
; The one deadline for every installer step that runs a child (nsExec without it waits forever). Copying hundreds of MB on a slow disk
; takes minutes, so the deadline is 30 minutes. A step that reaches it leaves "timeout" in $0 and aborts the install by name.
!define RK_STEP_TIMEOUT_MS 1800000
!include LogicLib.nsh
!include "WordFunc.nsh"
!include FileFunc.nsh
!include WinMessages.nsh
!include "Win\COM.nsh"
!include "Win\Propkey.nsh"

Var RkPs
Var RkWasRunning
Var RkRestartHint
Var RkStaged
; The folder of kept files that a swap moved aside, to move back when the swap fails.
Var RkKept
; The program name of the installed copy: an update can rename the program.
Var RkInstalledExe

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
    ; The next entry now has this index. One that cannot be deleted is passed over.
    EnumRegKey $R2 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall" $R0
    StrCmp $R2 $R1 0 rk_legacy_entry_loop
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
    !insertmacro RK_REMOVE_TREE "${PARENT}\${NAME}"
    DetailPrint "Removed legacy install root: ${PARENT}\${NAME}"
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
      !insertmacro RK_REMOVE_TREE "${DIR}"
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

; Removes DIR from the user PATH, and only that entry. Leaves PowerShell's exit code in $R0.
!macro RK_REMOVE_USER_PATH_DIR DIR
  StrCpy $R0 "${DIR}"
  System::Call 'kernel32::SetEnvironmentVariableW(w "RK_PATH_DIR", w R0)'
  nsExec::ExecToStack /TIMEOUT=30000 `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$d=$$env:RK_PATH_DIR.TrimEnd('\'); $$k=[Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment',$$true); $$v=[string]$$k.GetValue('Path','','DoNotExpandEnvironmentNames'); $$n=(@($$v -split ';' | Where-Object { $$_ -and $$_.TrimEnd('\') -ine $$d }) -join ';'); if($$n -ne $$v){ $$k.SetValue('Path',$$n,[Microsoft.Win32.RegistryValueKind]::ExpandString) }; $$k.Close()"`
  Pop $R0
  Pop $R1
!macroend

; ── The PowerShell half (nsis-install.ps1) ────────────────────────────────────

!macro RK_PS_HOST
  ; NSIS runs as x86, and a 32-bit PowerShell cannot read the image path of a 64-bit process.
  StrCpy $RkPs "$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe"
  ${IfNot} ${FileExists} "$RkPs"
    StrCpy $RkPs "$SYSDIR\WindowsPowerShell\v1.0\powershell.exe"
  ${EndIf}
!macroend

; Hands VALUE to the next program through the environment. Uses $0.
!macro RK_ENV NAME VALUE
  StrCpy $0 "${VALUE}"
  System::Call 'kernel32::SetEnvironmentVariableW(w "${NAME}", w r0)'
!macroend

; Aborts the install, by name, when the step that was run last reached its deadline (its answer in $0 is "timeout").
!macro RK_ABORT_IF_TIMED_OUT WHAT
  ${If} $0 S== "timeout"
    Abort "Timed out after ${RK_STEP_TIMEOUT_MS} ms: ${WHAT}"
  ${EndIf}
!macroend

; Runs one action of nsis-install.ps1 on ROOT and leaves its exit code in $0.
!macro RK_INSTALL_STEP ACTION ROOT
  !insertmacro RK_PS_HOST
  InitPluginsDir
  File "/oname=$PLUGINSDIR\rk-install.ps1" "${RK_TEMPLATES}\nsis-install.ps1"
  !insertmacro RK_ENV "RK_ROOT" "${ROOT}"
  System::Call 'kernel32::GetCurrentProcessId() i .r0'
  System::Call 'kernel32::SetEnvironmentVariableW(w "RK_SELF", w r0)'
  nsExec::Exec /TIMEOUT=${RK_STEP_TIMEOUT_MS} `"$RkPs" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\rk-install.ps1" ${ACTION}`
  Pop $0
  !insertmacro RK_ABORT_IF_TIMED_OUT "${ACTION} on ${ROOT}"
!macroend

; Removes a whole folder this installer made or replaced. Its links are unmade first: RMDir /r may follow them into
; folders that are not ours. When they cannot be unmade the folder stays. Uses $0.
!macro RK_REMOVE_TREE DIR
  ${If} ${FileExists} "${DIR}\*.*"
    !insertmacro RK_INSTALL_STEP unlink "${DIR}"
    ${If} $0 S== "0"
      RMDir /r "${DIR}"
    ${Else}
      DetailPrint "Not deleted, a folder link in it could not be removed: ${DIR}"
      !ifmacrodef RkLog
        !insertmacro RkLog "not deleted, a folder link could not be removed: ${DIR}"
      !endif
    ${EndIf}
  ${EndIf}
!macroend

; ── Running programs ──────────────────────────────────────────────────────────

; Asks the window of class WINDOW to close, only when the program that owns it runs from $INSTDIR.
!macro RK_CLOSE_OWN_WINDOW WINDOW
  FindWindow $1 "${WINDOW}"
  ${If} $1 <> 0
    System::Call 'user32::GetWindowThreadProcessId(p r1, *i .r2)'
    System::Call 'kernel32::OpenProcess(i 0x101000, i 0, i r2) p .r4'
    ${If} $4 P<> 0
      System::Call 'kernel32::QueryFullProcessImageNameW(p r4, i 0, w .r5, *i ${NSIS_MAX_STRLEN}) i .r0'
      StrLen $6 "$INSTDIR\"
      StrCpy $7 $5 $6
      ${If} $7 == "$INSTDIR\"
        System::Call 'user32::PostMessageW(p r1, i 16, p 0, p 0)'
        System::Call 'kernel32::WaitForSingleObject(p r4, i 5000)'
        StrCpy $RkWasRunning "1"
      ${EndIf}
      System::Call 'kernel32::CloseHandle(p r4)'
    ${EndIf}
  ${EndIf}
!macroend

; Stops every program running from $INSTDIR, and nothing else; never a process tree, for an update's installer is a
; child of the app. MAIN is the program's file name; WINDOW is a window class to ask first, or "".
!macro RK_STOP_INSTALLED MAIN WINDOW onError
  !if "${WINDOW}" != ""
    !insertmacro RK_CLOSE_OWN_WINDOW "${WINDOW}"
  !endif
  !insertmacro RK_ENV "RK_MAIN" "${MAIN}"
  !insertmacro RK_INSTALL_STEP stop "$INSTDIR"
  ${If} $0 S== "0"
    StrCpy $RkWasRunning "1"
  ${ElseIf} $0 S!= "10"
  ${AndIf} $0 S!= "11"
    Goto ${onError}
  ${EndIf}
!macroend

; For an app that must never be stopped: waits 20 seconds for it to close by itself.
!macro RK_REQUIRE_NOT_RUNNING onError
  !insertmacro RK_INSTALL_STEP check "$INSTDIR"
  StrCmp $0 "10" 0 ${onError}
!macroend

; Starts a program as the person. A per-machine installer is elevated, and the app must not be.
!macro RK_RUN_AS_PERSON PATH ARGS
  !ifndef INSTALLMODE
    Exec '"${PATH}" ${ARGS}'
  !else if "${INSTALLMODE}" == "currentUser"
    Exec '"${PATH}" ${ARGS}'
  !else
    nsis_tauri_utils::RunAsUser "${PATH}" "${ARGS}"
  !endif
!macroend

; An install that stopped the app starts it again; an in-app update also passes restart intent.
!macro RK_DEFINE_RESTART_STOPPED EXE
  Function RkRestartStopped
    ${If} ${FileExists} "$INSTDIR\${EXE}"
      ${If} $RkRestartHint == "1"
      ${OrIf} $RkWasRunning == "1"
        SetOutPath "$INSTDIR"
        !insertmacro RK_RUN_AS_PERSON "$INSTDIR\${EXE}" ""
      ${EndIf}
    ${EndIf}
  FunctionEnd
!macroend

; ── One install at a time, never older over newer ─────────────────────────────

; The mutex is held until the process exits.
!macro RK_CLAIM_INSTALL MUTEX busy
  System::Call 'kernel32::CreateMutexW(p 0, i 0, t "${MUTEX}") p .r0 ?e'
  Pop $1
  StrCmp $1 "183" ${busy}
!macroend

; Leaves in $RkInstalledExe the installed program's name: NEW, or, when the folder holds no NEW, the name the uninstall
; entry records from before an update that renames the program. Uses $1.
!macro RK_FIND_INSTALLED_EXE ROOT KEY NEW
  StrCpy $RkInstalledExe "${NEW}"
  ${IfNot} ${FileExists} "$INSTDIR\${NEW}"
    ReadRegStr $1 ${ROOT} "${KEY}" "MainBinaryName"
    ${If} $1 != ""
      StrCpy $RkInstalledExe "$1"
    ${EndIf}
  ${EndIf}
!macroend

; A swap cut off between its two moves left only the previous folder: put it back.
!macro RK_RECOVER_PREVIOUS EXE
  ${IfNot} ${FileExists} "$INSTDIR\${EXE}"
  ${AndIf} ${FileExists} "$INSTDIR.nsis-previous\${EXE}"
    SetOutPath "$TEMP"
    RMDir "$INSTDIR"
    Rename "$INSTDIR.nsis-previous" "$INSTDIR"
  ${EndIf}
!macroend

; The older label finds the installed version in $1. A template that has Tauri's plugin defines RK_SEMVER.
!macro RK_REFUSE_OLDER ROOT KEY NEW EXE older
  ${If} ${FileExists} "$INSTDIR\${EXE}"
    ReadRegStr $1 ${ROOT} "${KEY}" "DisplayVersion"
    ${If} $1 != ""
      !ifdef RK_SEMVER
        nsis_tauri_utils::SemverCompare "${NEW}" "$1"
        Pop $2
        StrCmp $2 "-1" ${older}
      !else
        ${VersionCompare} "${NEW}" "$1" $2
        StrCmp $2 "2" ${older}
      !endif
    ${EndIf}
  ${EndIf}
!macroend

; The start of a plain per-user install. Reads the updater's restart hint and keeps it from child processes.
!macro RK_BEGIN_PER_USER_INSTALL MUTEX EXE ENTRY_KEY NEW_VERSION RESTART_ENV busy older
  !insertmacro RK_CLAIM_INSTALL "${MUTEX}" ${busy}
  !insertmacro RK_RECOVER_PREVIOUS "${EXE}"
  !insertmacro RK_REFUSE_OLDER HKCU "${ENTRY_KEY}" "${NEW_VERSION}" "${EXE}" ${older}
  StrCpy $RkWasRunning ""
  ReadEnvStr $RkRestartHint "${RESTART_ENV}"
  System::Call 'kernel32::SetEnvironmentVariableW(w "${RESTART_ENV}", p 0)'
!macroend

; A folder holding someone else's files is not taken over: it must be empty, hold EXE, or be named NAME.
!macro RK_REQUIRE_OWN_FOLDER NAME EXE foreign
  ${IfNot} ${FileExists} "$INSTDIR\${EXE}"
    ${DirState} "$INSTDIR" $1
    ${GetFileName} "$INSTDIR" $2
    ${If} $1 = 1
    ${AndIf} $2 != "${NAME}"
      Goto ${foreign}
    ${EndIf}
  ${EndIf}
!macroend

; ── Stage, check, swap ────────────────────────────────────────────────────────

; Between these two, File instructions lay the whole payload down beside the install folder.
!macro RK_STAGE_BEGIN
  ; The output path moves off the install folder: a process's current directory would block its rename.
  SetOutPath "$TEMP"
  !insertmacro RK_REMOVE_TREE "$INSTDIR.new"
  SetOutPath "$INSTDIR.new"
  StrCpy $RkStaged "1"
  ClearErrors
!macroend

!macro RK_STAGE_END failed
  IfErrors ${failed}
  SetOutPath "$TEMP"
  !insertmacro RK_INSTALL_STEP manifest "$INSTDIR.new"
  StrCmp $0 "0" 0 ${failed}
!macroend

; The whole payload from one folder. Follow with one RK_REQUIRE_STAGED per required file.
!macro RK_STAGE_PAYLOAD SOURCE failed
  !insertmacro RK_STAGE_BEGIN
  File /r "${SOURCE}\*"
  !insertmacro RK_STAGE_END ${failed}
!macroend

!macro RK_REQUIRE_STAGED FILE failed
  IfFileExists "$INSTDIR.new\${FILE}" 0 ${failed}
!macroend

; Copies the installed folder's own files (user data, logs) into the staged one.
!macro RK_CARRY_KEPT failed
  !insertmacro RK_ENV "RK_FROM" "$INSTDIR"
  !insertmacro RK_INSTALL_STEP carry "$INSTDIR.new"
  StrCmp $0 "0" 0 ${failed}
!macroend

; Moves the staged folder into place. An earlier .nsis-previous is removed only when it holds both markers; .previous
; belongs to right-release and is never touched. failed: the installed copy is in place. lost: both moves failed.
!macro RK_SWAP_STAGED EXE SECOND_MARKER failed lost
  SetOutPath "$TEMP"
  StrCpy $RkKept ""
  IfFileExists "$INSTDIR\${EXE}" rk_replace
  RMDir "$INSTDIR"
  IfFileExists "$INSTDIR\*.*" 0 rk_move_new
  ; Files with no install around them (an uninstall kept them): copied into the new one, and their folder is kept
  ; beside it under a new name, never deleted.
  !insertmacro RK_CARRY_KEPT ${failed}
  System::Call 'kernel32::GetTickCount() i .r1'
  ClearErrors
  Rename "$INSTDIR" "$INSTDIR.kept-$1"
  IfErrors ${failed}
  StrCpy $RkKept "$INSTDIR.kept-$1"
  Goto rk_move_new
rk_replace:
  IfFileExists "$INSTDIR.nsis-previous\*.*" 0 rk_rotation_done
  IfFileExists "$INSTDIR.nsis-previous\${SECOND_MARKER}" 0 ${failed}
  ; A copy from before a rename holds the old program name; its .rk-files says it is ours.
  IfFileExists "$INSTDIR.nsis-previous\${EXE}" rk_previous_ours
  IfFileExists "$INSTDIR.nsis-previous\.rk-files" 0 ${failed}
rk_previous_ours:
  !insertmacro RK_REMOVE_TREE "$INSTDIR.nsis-previous"
rk_rotation_done:
  !insertmacro RK_CARRY_KEPT ${failed}
  ClearErrors
  Rename "$INSTDIR" "$INSTDIR.nsis-previous"
  IfErrors ${failed}
  ; A copy installed before there was a manifest gets an empty one, which reads like none.
  FileOpen $1 "$INSTDIR.nsis-previous\.rk-files" a
  FileClose $1
rk_move_new:
  ClearErrors
  Rename "$INSTDIR.new" "$INSTDIR"
  IfErrors 0 rk_swapped
  StrCmp $RkKept "" rk_restore_previous
  ClearErrors
  Rename "$RkKept" "$INSTDIR"
  IfErrors ${lost}
  Goto ${failed}
rk_restore_previous:
  IfFileExists "$INSTDIR.nsis-previous\${EXE}" 0 ${failed}
  ClearErrors
  Rename "$INSTDIR.nsis-previous" "$INSTDIR"
  IfErrors ${lost}
  Goto ${failed}
rk_swapped:
  StrCpy $RkStaged ""
!macroend

!macro RK_DISCARD_STAGED
  SetOutPath "$TEMP"
  !insertmacro RK_REMOVE_TREE "$INSTDIR.new"
  StrCpy $RkStaged ""
  Call RkRestartStopped
!macroend

; ── After the swap ────────────────────────────────────────────────────────────

; Runs "CLI ARGS" from $INSTDIR unless "CLI settings get SETTING --json" reports value false.
!macro RK_RUN_UNLESS_SETTING_FALSE CLI SETTING ARGS
  !insertmacro RK_PS_HOST
  !insertmacro RK_ENV "RK_ROOT" "$INSTDIR"
  nsExec::Exec /TIMEOUT=${RK_STEP_TIMEOUT_MS} `"$RkPs" -NoProfile -NonInteractive -Command "$$s = & (Join-Path $$env:RK_ROOT '${CLI}') settings get ${SETTING} --json | ConvertFrom-Json; if ($$s.value -eq $$false) { exit 1 }; exit 0"`
  Pop $0
  !insertmacro RK_ABORT_IF_TIMED_OUT "settings get ${SETTING} of ${CLI}"
  StrCmp $0 "0" 0 rk_setting_off
  nsExec::Exec /TIMEOUT=${RK_STEP_TIMEOUT_MS} '"$INSTDIR\${CLI}" ${ARGS}'
  Pop $0
  !insertmacro RK_ABORT_IF_TIMED_OUT "${CLI} ${ARGS}"
rk_setting_off:
!macroend

!macro RK_HARDEN_INSTALL_ACL
  !insertmacro RK_INSTALL_STEP harden "$INSTDIR"
!macroend

; ── Shortcuts ─────────────────────────────────────────────────────────────────

; Writes System.AppUserModel.ID on a shortcut. A failure leaves the shortcut as CreateShortcut made it.
!macro RK_SET_LNK_AUMID shortcut aumid
  !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ""
  ${If} $0 P<> 0
    ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1)'
    ${If} $1 P<> 0
      ${IPersistFile::Load} $1 '("${shortcut}", ${STGM_READWRITE})'
      ${IUnknown::QueryInterface} $0 '("${IID_IPropertyStore}",.r2)'
      ${If} $2 P<> 0
        System::Call 'Oleaut32::SysAllocString(w "${aumid}") i.r3'
        System::Call '*${SYSSTRUCT_PROPERTYKEY}(${PKEY_AppUserModel_ID})p.r4'
        System::Call '*${SYSSTRUCT_PROPVARIANT}(${VT_BSTR},,&i4 $3)p.r5'
        ${IPropertyStore::SetValue} $2 '($4,$5)'
        System::Call 'Oleaut32::VariantClear(p r5)'
        System::Free $4
        System::Free $5
        ${IPropertyStore::Commit} $2 ""
        ${IUnknown::Release} $2 ""
        ${IPersistFile::Save} $1 '("${shortcut}",1)'
      ${EndIf}
      ${IUnknown::Release} $1 ""
    ${EndIf}
    ${IUnknown::Release} $0 ""
  ${EndIf}
!macroend

; Sets $0 to "0" only when the shortcut opens TARGET.
!macro RK_SHORTCUT_IS_OWN LNK TARGET
  !ifmacrodef IsShortcutTarget
    !insertmacro IsShortcutTarget "${LNK}" "${TARGET}"
    Pop $0
    ${If} $0 = 1
      StrCpy $0 "0"
    ${Else}
      StrCpy $0 "1"
    ${EndIf}
  !else
    !insertmacro RK_ENV "RK_LINK" "${LNK}"
    !insertmacro RK_ENV "RK_TARGET" "${TARGET}"
    !insertmacro RK_INSTALL_STEP own "$INSTDIR"
  !endif
!macroend

; Creates the shortcut, or re-identifies it when it already opens TARGET. One that opens something else is left alone.
!macro RK_CREATE_OWN_SHORTCUT LNK TARGET AUMID
  ${If} ${FileExists} "${LNK}"
    !insertmacro RK_SHORTCUT_IS_OWN "${LNK}" "${TARGET}"
  ${Else}
    CreateShortcut "${LNK}" "${TARGET}"
    StrCpy $0 "0"
  ${EndIf}
  ${If} $0 S== "0"
    !insertmacro RK_SET_LNK_AUMID "${LNK}" "${AUMID}"
  ${EndIf}
!macroend

; The identity of a shortcut an update keeps.
!macro RK_REFRESH_OWN_SHORTCUT LNK TARGET AUMID
  ${If} ${FileExists} "${LNK}"
    !insertmacro RK_SHORTCUT_IS_OWN "${LNK}" "${TARGET}"
    ${If} $0 S== "0"
      !insertmacro RK_SET_LNK_AUMID "${LNK}" "${AUMID}"
    ${EndIf}
  ${EndIf}
!macroend

!macro RK_DELETE_OWN_SHORTCUT NAME EXE
  ${If} ${FileExists} "$SMPROGRAMS\${NAME}.lnk"
    !insertmacro RK_SHORTCUT_IS_OWN "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\${EXE}"
    ${If} $0 S== "0"
      Delete "$SMPROGRAMS\${NAME}.lnk"
    ${EndIf}
  ${EndIf}
!macroend

; The Start-menu shortcut NAME, then this install's shortcut under OLD_NAME is dropped.
!macro RK_INSTALL_OWN_SHORTCUT NAME OLD_NAME EXE AUMID
  !insertmacro RK_CREATE_OWN_SHORTCUT "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\${EXE}" "${AUMID}"
  ${If} ${FileExists} "$SMPROGRAMS\${NAME}.lnk"
    !insertmacro RK_DELETE_OWN_SHORTCUT "${OLD_NAME}" "${EXE}"
  ${EndIf}
!macroend

; ── Uninstall ─────────────────────────────────────────────────────────────────

; The end of an uninstall, after the app's own file list: the uninstaller, the folder only when empty (user data is
; never swept), and the rollback copy only when it holds both markers.
!macro RK_REMOVE_INSTALL_FOLDER EXE SECOND_MARKER
  Delete "$INSTDIR\Uninstall.exe"
  Delete "$INSTDIR\.rk-files"
  ; What an interrupted setup of an earlier installer left aside is program files of this app.
  !insertmacro RK_REMOVE_TREE "$INSTDIR\.rk-install-backup"
  RMDir "$INSTDIR"
  IfFileExists "$INSTDIR.nsis-previous\${SECOND_MARKER}" 0 rk_previous_kept
  IfFileExists "$INSTDIR.nsis-previous\${EXE}" rk_previous_remove
  IfFileExists "$INSTDIR.nsis-previous\.rk-files" 0 rk_previous_kept
rk_previous_remove:
  !insertmacro RK_REMOVE_TREE "$INSTDIR.nsis-previous"
rk_previous_kept:
!macroend

!endif

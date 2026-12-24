; Installer hooks for an app that holds open documents: a running-app gate that asks the app to save its recovery data
; instead of killing it, a lock probe, a backup of the program file with rollback, and a relaunch after an abort or an update.
; For the shipped nsis-in-place-upgrade.nsi. The app's installer hooks file defines the five values below, then includes
; this file:
;
;   RK_MAIN_EXE               the installed program file name, for example "editor.exe"
;   RK_TEXT_PRESERVING        progress line shown while the app saves its documents
;   RK_TEXT_PRESERVE_FAILED   shown when the app did not close in time
;   RK_TEXT_CLOSE_APP         shown by the uninstaller while the app is running
;   RK_TEXT_FILE_IN_USE       shown while Windows still holds the program file
;
; The app must save its recovery data and quit when a second launch passes --prepare-setup. A silent install never
; asks it to: it leaves the installed app unchanged and exits with code 32.
;
; This file owns NSIS_HOOK_POSTINSTALL, because the backup is deleted before, and the update relaunch happens after,
; anything the app adds. An app that needs its own post-install steps defines !macro RK_APP_POSTINSTALL.

!ifndef RK_MAIN_EXE
  !error "RK_MAIN_EXE must be defined before nsis-preserve-documents.nsh is included"
!endif
!ifndef RK_TEXT_PRESERVING
  !error "RK_TEXT_PRESERVING must be defined before nsis-preserve-documents.nsh is included"
!endif
!ifndef RK_TEXT_PRESERVE_FAILED
  !error "RK_TEXT_PRESERVE_FAILED must be defined before nsis-preserve-documents.nsh is included"
!endif
!ifndef RK_TEXT_CLOSE_APP
  !error "RK_TEXT_CLOSE_APP must be defined before nsis-preserve-documents.nsh is included"
!endif
!ifndef RK_TEXT_FILE_IN_USE
  !error "RK_TEXT_FILE_IN_USE must be defined before nsis-preserve-documents.nsh is included"
!endif

Var RkSetupResume
Var RkLockTries

Function RkRestoreInstallerBackup
  IfFileExists "$INSTDIR\${RK_MAIN_EXE}.install-backup" 0 rk_restore_done
  Delete "$INSTDIR\${RK_MAIN_EXE}"
  Rename "$INSTDIR\${RK_MAIN_EXE}.install-backup" "$INSTDIR\${RK_MAIN_EXE}"
rk_restore_done:
FunctionEnd

Function RkResumeAfterSetup
  StrCmp $RkSetupResume "1" 0 rk_resume_done
  StrCpy $RkSetupResume "0"
  IfFileExists "$INSTDIR\${RK_MAIN_EXE}" 0 rk_resume_done
  Exec '"$INSTDIR\${RK_MAIN_EXE}"'
rk_resume_done:
FunctionEnd

Function .onInstFailed
  Call RkRestoreInstallerBackup
  Call RkResumeAfterSetup
FunctionEnd

!define MUI_CUSTOMFUNCTION_ABORT RkOnUserAbort
Function RkOnUserAbort
  Call RkRestoreInstallerBackup
  Call RkResumeAfterSetup
FunctionEnd

; Replaces the check in Tauri's utils.nsh. The first argument is not used: the template passes a full path there, and
; every step below needs the bare program name.
!macroundef CheckIfAppIsRunning
!macro CheckIfAppIsRunning templatePath productName
  ; A wrong name would find no running process and no program file, which silently turns the whole gate off.
  !if "${RK_MAIN_EXE}" != "${MAINBINARYNAME}.exe"
    !error "RK_MAIN_EXE (${RK_MAIN_EXE}) is not the installed program ${MAINBINARYNAME}.exe"
  !endif
  !define RkSetupGateId ${__LINE__}

  rk_process_check_${RkSetupGateId}:
    !if "${INSTALLMODE}" == "currentUser"
      nsis_tauri_utils::FindProcessCurrentUser "${RK_MAIN_EXE}"
    !else
      nsis_tauri_utils::FindProcess "${RK_MAIN_EXE}"
    !endif
    Pop $R0
    StrCmp $R0 "0" rk_process_running_${RkSetupGateId} rk_lock_check_${RkSetupGateId}

  rk_process_running_${RkSetupGateId}:
    ; Uninstall is deliberately not an update: never snapshot-and-relaunch an app being removed.
    !ifdef __UNINSTALL__
      Goto rk_uninstall_wait_${RkSetupGateId}
    !else
      IfSilent rk_setup_cancel_${RkSetupGateId} 0
      StrCpy $RkSetupResume "1"
      DetailPrint "${RK_TEXT_PRESERVING}"
      Exec '"$INSTDIR\${RK_MAIN_EXE}" --prepare-setup'
      StrCpy $R2 0
    !endif

  rk_process_wait_${RkSetupGateId}:
    Sleep 250
    !if "${INSTALLMODE}" == "currentUser"
      nsis_tauri_utils::FindProcessCurrentUser "${RK_MAIN_EXE}"
    !else
      nsis_tauri_utils::FindProcess "${RK_MAIN_EXE}"
    !endif
    Pop $R0
    StrCmp $R0 "0" 0 rk_lock_check_${RkSetupGateId}
    IntOp $R2 $R2 + 1
    IntCmp $R2 240 rk_prepare_timeout_${RkSetupGateId} rk_process_wait_${RkSetupGateId} rk_prepare_timeout_${RkSetupGateId}

  rk_prepare_timeout_${RkSetupGateId}:
    IfSilent rk_setup_cancel_${RkSetupGateId} 0
    MessageBox MB_OK|MB_ICONSTOP \
      "${RK_TEXT_PRESERVE_FAILED}"
    Goto rk_setup_cancel_${RkSetupGateId}

  rk_uninstall_wait_${RkSetupGateId}:
    IfSilent rk_setup_cancel_${RkSetupGateId} 0
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION \
      "${RK_TEXT_CLOSE_APP}" \
      IDRETRY rk_process_check_${RkSetupGateId} IDCANCEL rk_setup_cancel_${RkSetupGateId}

  ; The app is gone but antivirus or Explorer can briefly retain the executable. Probe for DELETE access, shared
  ; with every holder that allows it, which is what moving the known-good executable aside needs.
  rk_lock_check_${RkSetupGateId}:
    IfFileExists "$INSTDIR\${RK_MAIN_EXE}" 0 rk_setup_done_${RkSetupGateId}
    StrCpy $RkLockTries 0
  rk_lock_probe_${RkSetupGateId}:
    System::Call 'kernel32::CreateFileW(w "$INSTDIR\${RK_MAIN_EXE}", i 0x00010000, i 7, p 0, i 3, i 0, p 0) p.R0'
    StrCmp $R0 "-1" rk_lock_busy_${RkSetupGateId} 0
    System::Call 'kernel32::CloseHandle(p R0)'
    Goto rk_setup_done_${RkSetupGateId}

  ; A scanner lets go within moments, and a silent update cannot ask: wait ten seconds before calling the file locked.
  rk_lock_busy_${RkSetupGateId}:
    Sleep 250
    IntOp $RkLockTries $RkLockTries + 1
    IntCmp $RkLockTries 40 rk_file_locked_${RkSetupGateId} rk_lock_probe_${RkSetupGateId} rk_file_locked_${RkSetupGateId}

  rk_file_locked_${RkSetupGateId}:
    IfSilent rk_setup_cancel_${RkSetupGateId} 0
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION \
      "${RK_TEXT_FILE_IN_USE}" \
      IDRETRY rk_lock_check_${RkSetupGateId} IDCANCEL rk_setup_cancel_${RkSetupGateId}

  rk_setup_cancel_${RkSetupGateId}:
    ; This macro is emitted into both installer and uninstaller sections, so the recovery relaunch
    ; must stay inline here (NSIS forbids calling an installer function from an uninstall section).
    StrCmp $RkSetupResume "1" 0 rk_setup_quit_${RkSetupGateId}
    StrCpy $RkSetupResume "0"
    IfFileExists "$INSTDIR\${RK_MAIN_EXE}" 0 rk_setup_quit_${RkSetupGateId}
    Exec '"$INSTDIR\${RK_MAIN_EXE}"'
  rk_setup_quit_${RkSetupGateId}:
    SetErrorLevel 32
    Quit

  rk_setup_done_${RkSetupGateId}:
    ; Recover a stale backup from a prior hard interruption, then move the current executable aside.
    ; On abort/failure it is restored; POSTINSTALL deletes it only after the new copy succeeds.
    !ifdef __UNINSTALL__
      Goto rk_setup_ready_${RkSetupGateId}
    !else
      IfFileExists "$INSTDIR\${RK_MAIN_EXE}.install-backup" 0 rk_backup_current_${RkSetupGateId}
      Delete "$INSTDIR\${RK_MAIN_EXE}"
      Rename "$INSTDIR\${RK_MAIN_EXE}.install-backup" "$INSTDIR\${RK_MAIN_EXE}"
    rk_backup_current_${RkSetupGateId}:
      IfFileExists "$INSTDIR\${RK_MAIN_EXE}" 0 rk_setup_ready_${RkSetupGateId}
      ClearErrors
      Rename "$INSTDIR\${RK_MAIN_EXE}" "$INSTDIR\${RK_MAIN_EXE}.install-backup"
      IfErrors rk_file_locked_${RkSetupGateId} rk_setup_ready_${RkSetupGateId}
    !endif
  rk_setup_ready_${RkSetupGateId}:
  !undef RkSetupGateId
!macroend

!macro NSIS_HOOK_POSTINSTALL
  Delete "$INSTDIR\${RK_MAIN_EXE}.install-backup"
  !ifmacrodef RK_APP_POSTINSTALL
    !insertmacro RK_APP_POSTINSTALL
  !endif
  ; Reliable auto-relaunch after an in-app update. In the updater flow ($UpdateMode = 1, set by the
  ; template from the /UPDATE flag) Tauri kills the running app via std::process::exit(0) before this
  ; installer runs, so the app's own JS relaunch() never executes — the ONLY relaunch is the
  ; template's .onInstSuccess `nsis_tauri_utils::RunAsUser`, which is intermittently unreliable and has
  ; no fallback (hence "update installed but the app didn't reopen"). Launch it ourselves here too.
  ; Guarded to the update path so a manual install is unaffected. The single-instance plugin dedups:
  ; if the app is already coming up (RunAsUser won the race), this second launch routes through on_second_instance and simply
  ; reveals/focuses the existing window instead of opening a second one.
  ${If} $UpdateMode = 1
    IfFileExists "$INSTDIR\${RK_MAIN_EXE}" 0 +2
      Exec '"$INSTDIR\${RK_MAIN_EXE}"'
  ${EndIf}
!macroend

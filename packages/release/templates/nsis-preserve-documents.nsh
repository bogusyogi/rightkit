; Installer hooks for an app that holds open documents: a running-app gate that asks the app to save its recovery data
; instead of killing it, a lock probe, and a relaunch after a failure, an abort or an update. For the shipped
; nsis-in-place-upgrade.nsi, which stages the new files and swaps them in only once this gate has let the app close.
; The app's installer hooks file defines the five values below, then includes this file:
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
; Starting the app again is the template's rule; this file only says that it was running. It owns NSIS_HOOK_POSTINSTALL:
; an app that needs its own post-install steps defines !macro RK_APP_POSTINSTALL.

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

!include "${__FILEDIR__}\nsis-app-hooks.nsh"

Var RkSetupResume
Var RkLockTries

; The template runs this after the new files are staged and before it stops anything.
!macro RK_APP_CLOSE_GATE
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
      StrCpy $RkWasRunning "1"
      DetailPrint "${RK_TEXT_PRESERVING}"
      !insertmacro RK_RUN_AS_PERSON "$INSTDIR\${RK_MAIN_EXE}" "--prepare-setup"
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

  ; The app is gone but antivirus or Explorer can briefly retain the executable. Renaming and deleting need only
  ; DELETE access, which the closed install folder leaves the user.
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
    !ifndef __UNINSTALL__
      SetOutPath "$TEMP"
      !insertmacro RK_REMOVE_TREE "$INSTDIR.new"
    !endif
    ; This macro is emitted into both installer and uninstaller sections, so the recovery relaunch
    ; must stay inline here (NSIS forbids calling an installer function from an uninstall section).
    StrCmp $RkSetupResume "1" 0 rk_setup_quit_${RkSetupGateId}
    StrCpy $RkSetupResume "0"
    IfFileExists "$INSTDIR\${RK_MAIN_EXE}" 0 rk_setup_quit_${RkSetupGateId}
    !insertmacro RK_RUN_AS_PERSON "$INSTDIR\${RK_MAIN_EXE}" ""
  rk_setup_quit_${RkSetupGateId}:
    SetErrorLevel 32
    Quit

  rk_setup_done_${RkSetupGateId}:
  !undef RkSetupGateId
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !ifmacrodef RK_APP_POSTINSTALL
    !insertmacro RK_APP_POSTINSTALL
  !endif
!macroend

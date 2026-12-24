Unicode true
ManifestDPIAware true
; Add in `dpiAwareness` `PerMonitorV2` to manifest for Windows 10 1607+ (note this should not affect lower versions since they should be able to ignore this and pick up `dpiAware` `true` set by `ManifestDPIAware true`)
; Currently undocumented on NSIS's website but is in the Docs folder of source tree, see
; https://github.com/kichik/nsis/blob/5fc0b87b819a9eec006df4967d08e522ddd651c9/Docs/src/attributes.but#L286-L300
; https://github.com/tauri-apps/tauri/pull/10106
ManifestDPIAwareness PerMonitorV2

!if "{{compression}}" == "none"
  SetCompress off
!else
  ; Set the compression algorithm. We default to LZMA.
  SetCompressor /SOLID "{{compression}}"
!endif

; Keep above !include to stay ahead of any plugin command
; see https://github.com/tauri-apps/tauri/pull/15422#discussion_r3289239624
{{#if signed_plugins_path}}
!addplugindir "{{signed_plugins_path}}"
{{/if}}

!define RIGHTKIT_AUTOMATIC_IN_PLACE_UPGRADE

; An app's installerHooks file may opt in to these. An app that defines none of them gets this template as it stands.
;   !macro RK_APP_BRAND              its MUI_* colours and page wording, expanded before the first page (VERSION is known)
;   RK_SHORTCUT_AUMID                the AUMID written on the shortcuts instead of the bundle id, and rewritten on every
;                                    install; needs templates/nsis-sparse-identity.nsh
;   RK_PLAIN_INSTALL                 files are written in place: no lock check, set-aside or rollback
;   RK_CHECK_RUNNING_BY_NAME         the running-app check is given the program's file name, not its path
;   RK_KEEP_UNINSTALLER_ON_REINSTALL an uninstall chosen on the reinstall page leaves uninstall.exe and the folder
;   RK_HOW_TO_INSTALL_OLD_KEY        that page's subtitle reads only the old `choowHowToInstall` string
;   RK_NO_REINSTALL_PAGE             no maintenance page at all; a disabled downgrade is then refused in every mode
;   RK_NEVER_STOP_APP                neither installer nor uninstaller stops a running app
;   RK_KEEP_APP_DATA                 no "delete app data" box; the uninstaller keeps app data and forgets the install folder
;   RK_FIXED_INSTALL_ROOT            a per-user install defaults to $LOCALAPPDATA\<product>, whatever /D or an earlier install say
;   RK_REFRESH_SHORTCUT_IDENTITIES   existing shortcuts get the bundle id as AUMID again on every install
;   RK_KEEP_URL_SCHEMES              the uninstaller leaves the deep-link scheme keys
;   RK_NO_AUTO_CLOSE                 passive and update runs leave the progress window open
;   RK_INSTALL_LOG                   steps are appended to $INSTDIR\logs\install-<version>.log
;   RK_VERIFIED_INSTALL              a plain install that refuses while a program file is held (20 s wait), checks the
;                                    copy, and on failure removes only what a first install wrote. The app defines:
;                                      RK_REQUIRED_FILE        a program file under $INSTDIR that must also be free and present
;                                      RK_TEXT_STILL_RUNNING   shown when a program file stays held
;                                      RK_TEXT_NO_ROLLBACK     logged when an install over an existing one fails
;                                      !macro RK_ABORT_INSTALL_FAILED STEP CODE LOG   the app's Abort message
;                                    and may define !macro RK_APP_BEFORE_COPY, run after the files are known to be free
;   RK_REFUSE_UNINSTALL_WHILE_HELD   the uninstaller removes nothing while the program (or RK_REQUIRED_FILE) is held for
;                                    20 s; the app defines RK_TEXT_UNINSTALL_STILL_RUNNING

!include MUI2.nsh
!include FileFunc.nsh
!include x64.nsh
!include WordFunc.nsh
!include "utils.nsh"
!include "FileAssociation.nsh"
!include "Win\COM.nsh"
!include "Win\Propkey.nsh"
!include "Win\RestartManager.nsh"
!include "StrFunc.nsh"
${StrCase}
${StrLoc}

{{#if installer_hooks}}
!include "{{installer_hooks}}"
{{/if}}

!define WEBVIEW2APPGUID "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"

!define MANUFACTURER "{{manufacturer}}"
!define PRODUCTNAME "{{product_name}}"
!define VERSION "{{version}}"
!define VERSIONWITHBUILD "{{version_with_build}}"
!define HOMEPAGE "{{homepage}}"
!define INSTALLMODE "{{install_mode}}"
!define LICENSE "{{license}}"
!define INSTALLERICON "{{installer_icon}}"
!define SIDEBARIMAGE "{{sidebar_image}}"
!define HEADERIMAGE "{{header_image}}"
!define UNINSTALLERICON "{{uninstaller_icon}}"
!define UNINSTALLERHEADERIMAGE "{{uninstaller_header_image}}"
!define MAINBINARYNAME "{{main_binary_name}}"
!define MAINBINARYSRCPATH "{{main_binary_path}}"
!define BUNDLEID "{{bundle_id}}"
!define COPYRIGHT "{{copyright}}"
!define OUTFILE "{{out_file}}"
!define ARCH "{{arch}}"
!define ADDITIONALPLUGINSPATH "{{additional_plugins_path}}"
!define ALLOWDOWNGRADES "{{allow_downgrades}}"
!define DISPLAYLANGUAGESELECTOR "{{display_language_selector}}"
!define INSTALLWEBVIEW2MODE "{{install_webview2_mode}}"
!define WEBVIEW2INSTALLERARGS "{{webview2_installer_args}}"
!define WEBVIEW2BOOTSTRAPPERPATH "{{webview2_bootstrapper_path}}"
!define WEBVIEW2INSTALLERPATH "{{webview2_installer_path}}"
!define MINIMUMWEBVIEW2VERSION "{{minimum_webview2_version}}"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCTNAME}"
!define MANUKEY "Software\${MANUFACTURER}"
!define MANUPRODUCTKEY "${MANUKEY}\${PRODUCTNAME}"
!define UNINSTALLERSIGNCOMMAND "{{uninstaller_sign_cmd}}"
!define ESTIMATEDSIZE "{{estimated_size}}"
!define STARTMENUFOLDER "{{start_menu_folder}}"

!ifdef RK_VERIFIED_INSTALL
  !define /ifndef RK_PLAIN_INSTALL
  Var RkInstallStep
  Var RkHadInstall
!endif
!ifdef RK_SHORTCUT_AUMID
  !define /ifndef RK_REFRESH_SHORTCUT_IDENTITIES
!endif

; >>> rk-log
!macro RkLog TEXT
  !ifdef RK_INSTALL_LOG
    CreateDirectory "$INSTDIR\logs"
    ClearErrors
    FileOpen $9 "$INSTDIR\logs\install-${VERSION}.log" a
    ${IfNot} ${Errors}
      FileSeek $9 0 END
      FileWrite $9 "${TEXT}$\r$\n"
      FileClose $9
    ${EndIf}
  !endif
!macroend
; <<< rk-log

Var PassiveMode
Var UpdateMode
Var NoShortcutMode
Var WixMode
Var OldMainBinaryName

Name "${PRODUCTNAME}"
BrandingText "${COPYRIGHT}"
OutFile "${OUTFILE}"

; We don't actually use this value as default install path,
; it's just for nsis to append the product name folder in the directory selector
; https://nsis.sourceforge.io/Reference/InstallDir
!define PLACEHOLDER_INSTALL_DIR "placeholder\${PRODUCTNAME}"
InstallDir "${PLACEHOLDER_INSTALL_DIR}"

VIProductVersion "${VERSIONWITHBUILD}"
VIAddVersionKey "ProductName" "${PRODUCTNAME}"
VIAddVersionKey "FileDescription" "${PRODUCTNAME}"
VIAddVersionKey "LegalCopyright" "${COPYRIGHT}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

# additional plugins
!addplugindir "${ADDITIONALPLUGINSPATH}"

; Uninstaller signing command
!if "${UNINSTALLERSIGNCOMMAND}" != ""
  !uninstfinalize '${UNINSTALLERSIGNCOMMAND}'
!endif

; Handle install mode, `perUser`, `perMachine` or `both`
!if "${INSTALLMODE}" == "perMachine"
  RequestExecutionLevel admin
!endif

!if "${INSTALLMODE}" == "currentUser"
  RequestExecutionLevel user
!endif

!if "${INSTALLMODE}" == "both"
  !define MULTIUSER_MUI
  !define MULTIUSER_INSTALLMODE_INSTDIR "${PRODUCTNAME}"
  !define MULTIUSER_INSTALLMODE_COMMANDLINE
  !if "${ARCH}" == "x64"
    !define MULTIUSER_USE_PROGRAMFILES64
  !else if "${ARCH}" == "arm64"
    !define MULTIUSER_USE_PROGRAMFILES64
  !endif
  !define MULTIUSER_INSTALLMODE_DEFAULT_REGISTRY_KEY "${UNINSTKEY}"
  !define MULTIUSER_INSTALLMODE_DEFAULT_REGISTRY_VALUENAME "CurrentUser"
  !define MULTIUSER_INSTALLMODEPAGE_SHOWUSERNAME
  !define MULTIUSER_INSTALLMODE_FUNCTION RestorePreviousInstallLocation
  !define MULTIUSER_EXECUTIONLEVEL Highest
  !include MultiUser.nsh
!endif

; Installer icon
!if "${INSTALLERICON}" != ""
  !define MUI_ICON "${INSTALLERICON}"
!endif

; Installer sidebar image
!if "${SIDEBARIMAGE}" != ""
  !define MUI_WELCOMEFINISHPAGE_BITMAP "${SIDEBARIMAGE}"
!endif

; Enable header images for installer and uninstaller pages when either image is configured.
!if "${HEADERIMAGE}" != ""
  !define MUI_HEADERIMAGE
!else if "${UNINSTALLERHEADERIMAGE}" != ""
  !define MUI_HEADERIMAGE
!endif

; Installer header image
!if "${HEADERIMAGE}" != ""
  !define MUI_HEADERIMAGE_BITMAP "${HEADERIMAGE}"
!endif

; Uninstaller header image
!if "${UNINSTALLERHEADERIMAGE}" != ""
  !define MUI_HEADERIMAGE_UNBITMAP "${UNINSTALLERHEADERIMAGE}"
!endif

; Uninstaller icon
!if "${UNINSTALLERICON}" != ""
  !define MUI_UNICON "${UNINSTALLERICON}"
!endif

; Define registry key to store installer language
!define MUI_LANGDLL_REGISTRY_ROOT "HKCU"
!define MUI_LANGDLL_REGISTRY_KEY "${MANUPRODUCTKEY}"
!define MUI_LANGDLL_REGISTRY_VALUENAME "Installer Language"

; Cancel puts back whatever the install had set aside.
!ifndef RK_PLAIN_INSTALL
  !ifndef MUI_CUSTOMFUNCTION_ABORT
    !define MUI_CUSTOMFUNCTION_ABORT RkOnUserAbort
  !endif
!endif

!ifmacrodef RK_APP_BRAND
  !insertmacro RK_APP_BRAND
!endif

; Installer pages, must be ordered as they appear
; 1. Welcome Page
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro MUI_PAGE_WELCOME

; 2. License Page (if defined)
!if "${LICENSE}" != ""
  !define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
  !insertmacro MUI_PAGE_LICENSE "${LICENSE}"
!endif

; 3. Install mode (if it is set to `both`)
!if "${INSTALLMODE}" == "both"
  !define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
  !insertmacro MULTIUSER_PAGE_INSTALLMODE
!endif

; 4. Custom page to ask user if he wants to reinstall/uninstall
;    only if a previous installation was detected
!ifndef RK_NO_REINSTALL_PAGE
Var ReinstallPageCheck
Page custom PageReinstall PageLeaveReinstall

; Find a previous WiX installation and set $R6 to its uninstall registry key, or to "" if none.
;
; A WiX installer stores the installation info in registry
; using a UUID and so we have to loop through all keys under
; `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall`
; and check if `DisplayName` and `Publisher` keys match ${PRODUCTNAME} and ${MANUFACTURER}
;
; This has a potential issue that there maybe another installation that matches
; our ${PRODUCTNAME} and ${MANUFACTURER} but wasn't installed by our WiX installer,
; however, this should be fine since the user will have to confirm the uninstallation
; and they can chose to abort it if doesn't make sense.
Function FindWixInstall
  StrCpy $R6 ""
  StrCpy $0 0
  wix_loop:
    EnumRegKey $1 HKLM "SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall" $0
    StrCmp $1 "" wix_loop_done ; Exit loop if there is no more keys to loop on
    IntOp $0 $0 + 1
    ReadRegStr $R0 HKLM "SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\$1" "DisplayName"
    ReadRegStr $R1 HKLM "SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\$1" "Publisher"
    StrCmp "$R0$R1" "${PRODUCTNAME}${MANUFACTURER}" 0 wix_loop
    ReadRegStr $R0 HKLM "SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\$1" "UninstallString"
    ${StrCase} $R1 $R0 "L"
    ${StrLoc} $R0 $R1 "msiexec" ">"
    StrCmp $R0 0 0 wix_loop_done
    StrCpy $R6 "SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\$1"
  wix_loop_done:
FunctionEnd

Function PageReinstall
  ; Uninstall previous WiX installation if exists.
  Call FindWixInstall
  ${If} $R6 != ""
    StrCpy $WixMode 1
    Goto compare_version
  ${EndIf}

  ; Check if there is an existing installation, if not, abort the reinstall page
  ReadRegStr $R0 SHCTX "${UNINSTKEY}" ""
  ReadRegStr $R1 SHCTX "${UNINSTKEY}" "UninstallString"
  ${IfThen} "$R0$R1" == "" ${|} Abort ${|}

  ; Compare this installar version with the existing installation
  ; and modify the messages presented to the user accordingly
  compare_version:
  StrCpy $R4 "$(older)"
  ${If} $WixMode = 1
    ReadRegStr $R0 HKLM "$R6" "DisplayVersion"
  ${Else}
    ReadRegStr $R0 SHCTX "${UNINSTKEY}" "DisplayVersion"
  ${EndIf}
  ${IfThen} $R0 == "" ${|} StrCpy $R4 "$(unknown)" ${|}

  nsis_tauri_utils::SemverCompare "${VERSION}" $R0
  Pop $R0
  ; RightKit policy: repairs and upgrades replace in place without uninstall/reinstall UI.
  ${If} $WixMode = 0
  ${AndIf} $R0 >= 0
    Abort
  ${EndIf}

  ; Read the install choice header through $R5 so a custom language file that only
  ; defines the misspelled `choowHowToInstall` still shows its own text
  ; TODO: remove the `choowHowToInstall` fallback in a future major version
  !ifdef RK_HOW_TO_INSTALL_OLD_KEY
    StrCpy $R5 "$(choowHowToInstall)"
  !else
    StrCpy $R5 "$(chooseHowToInstall)"
    ${IfThen} $R5 == "" ${|} StrCpy $R5 "$(choowHowToInstall)" ${|}
  !endif

  ; Reinstalling the same version
  ${If} $R0 = 0
    StrCpy $R1 "$(alreadyInstalledLong)"
    StrCpy $R2 "$(addOrReinstall)"
    StrCpy $R3 "$(uninstallApp)"
    !insertmacro MUI_HEADER_TEXT "$(alreadyInstalled)" "$(chooseMaintenanceOption)"
  ; Upgrading
  ${ElseIf} $R0 = 1
    StrCpy $R1 "$(olderOrUnknownVersionInstalled)"
    StrCpy $R2 "$(uninstallBeforeInstalling)"
    StrCpy $R3 "$(dontUninstall)"
    !insertmacro MUI_HEADER_TEXT "$(alreadyInstalled)" "$R5"
  ; Downgrading
  ${ElseIf} $R0 = -1
    StrCpy $R1 "$(newerVersionInstalled)"
    StrCpy $R2 "$(uninstallBeforeInstalling)"
    !if "${ALLOWDOWNGRADES}" == "true"
      StrCpy $R3 "$(dontUninstall)"
    !else
      StrCpy $R3 "$(dontUninstallDowngrade)"
    !endif
    !insertmacro MUI_HEADER_TEXT "$(alreadyInstalled)" "$R5"
  ${Else}
    Abort
  ${EndIf}

  ; Skip showing the page if passive
  ;
  ; Note that we don't call this earlier at the beginning
  ; of this function because we need to populate some variables
  ; related to current installed version if detected and whether
  ; we are downgrading or not.
  ${If} $PassiveMode = 1
    Call PageLeaveReinstall
  ${Else}
    nsDialogs::Create 1018
    Pop $R4
    ${IfThen} $(^RTL) = 1 ${|} nsDialogs::SetRTL $(^RTL) ${|}

    ${NSD_CreateLabel} 0 0 100% 24u $R1
    Pop $R1

    ${NSD_CreateRadioButton} 30u 50u -30u 8u $R2
    Pop $R2
    ${NSD_OnClick} $R2 PageReinstallUpdateSelection

    ${NSD_CreateRadioButton} 30u 70u -30u 8u $R3
    Pop $R3
    ; Disable this radio button if downgrading and downgrades are disabled
    !if "${ALLOWDOWNGRADES}" == "false"
      ${IfThen} $R0 = -1 ${|} EnableWindow $R3 0 ${|}
    !endif
    ${NSD_OnClick} $R3 PageReinstallUpdateSelection

    ; Check the first radio button if this the first time
    ; we enter this page or if the second button wasn't
    ; selected the last time we were on this page
    ${If} $ReinstallPageCheck <> 2
      SendMessage $R2 ${BM_SETCHECK} ${BST_CHECKED} 0
    ${Else}
      SendMessage $R3 ${BM_SETCHECK} ${BST_CHECKED} 0
    ${EndIf}

    ${NSD_SetFocus} $R2
    nsDialogs::Show
  ${EndIf}
FunctionEnd
Function PageReinstallUpdateSelection
  ${NSD_GetState} $R2 $R1
  ${If} $R1 == ${BST_CHECKED}
    StrCpy $ReinstallPageCheck 1
  ${Else}
    StrCpy $ReinstallPageCheck 2
  ${EndIf}
FunctionEnd
Function PageLeaveReinstall
  ${NSD_GetState} $R2 $R1

  ; If migrating from Wix, always uninstall
  ${If} $WixMode = 1
    Goto reinst_uninstall
  ${EndIf}

  ; In update mode, always proceeds without uninstalling
  ${If} $UpdateMode = 1
    Goto reinst_done
  ${EndIf}

  ; $R0 holds whether same(0)/upgrading(1)/downgrading(-1) version
  ; $R1 holds the radio buttons state:
  ;   1 => first choice was selected
  ;   0 => second choice was selected
  ${If} $R0 = 0 ; Same version, proceed
    ${If} $R1 = 1              ; User chose to add/reinstall
      Goto reinst_done
    ${Else}                    ; User chose to uninstall
      Goto reinst_uninstall
    ${EndIf}
  ${ElseIf} $R0 = 1 ; Upgrading
    ${If} $R1 = 1              ; User chose to uninstall
      Goto reinst_uninstall
    ${Else}
      Goto reinst_done         ; User chose NOT to uninstall
    ${EndIf}
  ${ElseIf} $R0 = -1 ; Downgrading
    ${If} $R1 = 1              ; User chose to uninstall
      Goto reinst_uninstall
    ${Else}
      Goto reinst_done         ; User chose NOT to uninstall
    ${EndIf}
  ${EndIf}

  reinst_uninstall:
    HideWindow
    ClearErrors

    ${If} $WixMode = 1
      ReadRegStr $R1 HKLM "$R6" "UninstallString"
      ExecWait '$R1' $0
    ${Else}
      ReadRegStr $4 SHCTX "${MANUPRODUCTKEY}" ""
      ReadRegStr $R1 SHCTX "${UNINSTKEY}" "UninstallString"
      ${IfThen} $UpdateMode = 1 ${|} StrCpy $R1 "$R1 /UPDATE" ${|} ; append /UPDATE
      ${IfThen} $PassiveMode = 1 ${|} StrCpy $R1 "$R1 /P" ${|} ; append /P
      StrCpy $R1 "$R1 _?=$4" ; append uninstall directory
      ExecWait '$R1' $0
    ${EndIf}

    BringToFront

    ${IfThen} ${Errors} ${|} StrCpy $0 2 ${|} ; ExecWait failed, set fake exit code

    ${If} $0 <> 0
    ${OrIf} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
      ; User cancelled wix uninstaller? return to select un/reinstall page
      ${If} $WixMode = 1
      ${AndIf} $0 = 1602
        Abort
      ${EndIf}

      ; User cancelled NSIS uninstaller? return to select un/reinstall page
      ${If} $0 = 1
        Abort
      ${EndIf}

      ; Other errors? show generic error message and return to select un/reinstall page
      MessageBox MB_ICONEXCLAMATION "$(unableToUninstall)"
      Abort
    ${EndIf}

    ; The NSIS uninstaller was run in place (`_?=`), so it cannot delete itself
    ; and the install directory, clean them up here once the uninstall succeeded
    ; https://nsis.sourceforge.io/Docs/Chapter3.html#:~:text=path%20contains%20spaces.-,3.2.3%20Examples,-installer.exe%20/NCRC
    !ifndef RK_KEEP_UNINSTALLER_ON_REINSTALL
      ${If} $WixMode = 0
      ${AndIf} $4 != ""
        Delete "$4\uninstall.exe"
        RMDir "$4"
      ${EndIf}
    !endif
  reinst_done:
FunctionEnd
!endif

; 5. Choose install directory page
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro MUI_PAGE_DIRECTORY

; 6. Start menu shortcut page
Var AppStartMenuFolder
!if "${STARTMENUFOLDER}" != ""
  !define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
  !define MUI_STARTMENUPAGE_DEFAULTFOLDER "${STARTMENUFOLDER}"
!else
  !define MUI_PAGE_CUSTOMFUNCTION_PRE Skip
!endif
!insertmacro MUI_PAGE_STARTMENU Application $AppStartMenuFolder

; 7. Installation page
!insertmacro MUI_PAGE_INSTFILES

; 8. Finish page
;
; Don't auto jump to finish page after installation page,
; because the installation page has useful info that can be used debug any issues with the installer.
!define MUI_FINISHPAGE_NOAUTOCLOSE
; Use show readme button in the finish page as a button create a desktop shortcut
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_TEXT "$(createDesktop)"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION CreateOrUpdateDesktopShortcut
; Show run app after installation.
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION RunMainBinary
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro MUI_PAGE_FINISH

Function RunMainBinary
  nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" ""
FunctionEnd

; Uninstaller Pages
; 1. Confirm uninstall page
!ifndef RK_KEEP_APP_DATA
Var DeleteAppDataCheckbox
Var DeleteAppDataCheckboxState
!define /ifndef WS_EX_LAYOUTRTL         0x00400000
!define MUI_PAGE_CUSTOMFUNCTION_SHOW un.ConfirmShow
Function un.ConfirmShow ; Add add a `Delete app data` check box
  ; $1 inner dialog HWND
  ; $2 window DPI
  ; $3 style
  ; $4 x
  ; $5 y
  ; $6 width
  ; $7 height
  FindWindow $1 "#32770" "" $HWNDPARENT ; Find inner dialog
  System::Call "user32::GetDpiForWindow(p r1) i .r2"
  ${If} $(^RTL) = 1
    StrCpy $3 "${__NSD_CheckBox_EXSTYLE} | ${WS_EX_LAYOUTRTL}"
    IntOp $4 50 * $2
  ${Else}
    StrCpy $3 "${__NSD_CheckBox_EXSTYLE}"
    IntOp $4 0 * $2
  ${EndIf}
  IntOp $5 100 * $2
  IntOp $6 400 * $2
  IntOp $7 25 * $2
  IntOp $4 $4 / 96
  IntOp $5 $5 / 96
  IntOp $6 $6 / 96
  IntOp $7 $7 / 96
  System::Call 'user32::CreateWindowEx(i r3, w "${__NSD_CheckBox_CLASS}", w "$(deleteAppData)", i ${__NSD_CheckBox_STYLE}, i r4, i r5, i r6, i r7, p r1, i0, i0, i0) i .s'
  Pop $DeleteAppDataCheckbox
  SendMessage $HWNDPARENT ${WM_GETFONT} 0 0 $1
  SendMessage $DeleteAppDataCheckbox ${WM_SETFONT} $1 1
FunctionEnd
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE un.ConfirmLeave
Function un.ConfirmLeave
  SendMessage $DeleteAppDataCheckbox ${BM_GETCHECK} 0 0 $DeleteAppDataCheckboxState
FunctionEnd
!endif
!define MUI_PAGE_CUSTOMFUNCTION_PRE un.SkipIfPassive
!insertmacro MUI_UNPAGE_CONFIRM

; 2. Uninstalling Page
!insertmacro MUI_UNPAGE_INSTFILES

;Languages
; PageReinstall reads the misspelled `choowHowToInstall` as a fallback, and makensis warns
; about a language string that is read but never set, so default it to an empty string for
; every language. This runs before the language files are included, so a custom language
; file that only defines the old spelling overrides the default and the fallback shows its
; text. `0` as the language id means the language inserted right above.
; TODO: remove the `choowHowToInstall` fallback in a future major version
{{#each languages}}
!insertmacro MUI_LANGUAGE "{{this}}"
LangString choowHowToInstall 0 ""
{{/each}}
!insertmacro MUI_RESERVEFILE_LANGDLL
{{#each language_files}}
  !include "{{this}}"
{{/each}}

Function .onInit
  ${GetOptions} $CMDLINE "/P" $PassiveMode
  ${IfNot} ${Errors}
    StrCpy $PassiveMode 1
  ${EndIf}

  ${GetOptions} $CMDLINE "/NS" $NoShortcutMode
  ${IfNot} ${Errors}
    StrCpy $NoShortcutMode 1
  ${EndIf}

  ${GetOptions} $CMDLINE "/UPDATE" $UpdateMode
  ${IfNot} ${Errors}
    StrCpy $UpdateMode 1
  ${EndIf}

  !if "${DISPLAYLANGUAGESELECTOR}" == "true"
    !insertmacro MUI_LANGDLL_DISPLAY
  !endif

  !insertmacro SetContext

  ${If} $INSTDIR == "${PLACEHOLDER_INSTALL_DIR}"
    ; Set default install location
    !if "${INSTALLMODE}" == "perMachine"
      ${If} ${RunningX64}
        !if "${ARCH}" == "x64"
          StrCpy $INSTDIR "$PROGRAMFILES64\${PRODUCTNAME}"
        !else if "${ARCH}" == "arm64"
          StrCpy $INSTDIR "$PROGRAMFILES64\${PRODUCTNAME}"
        !else
          StrCpy $INSTDIR "$PROGRAMFILES\${PRODUCTNAME}"
        !endif
      ${Else}
        StrCpy $INSTDIR "$PROGRAMFILES\${PRODUCTNAME}"
      ${EndIf}
    !else if "${INSTALLMODE}" == "currentUser"
      StrCpy $INSTDIR "$LOCALAPPDATA\${PRODUCTNAME}"
    !endif

    Call RestorePreviousInstallLocation
  ${EndIf}


  !if "${INSTALLMODE}" == "both"
    !insertmacro MULTIUSER_INIT
  !endif

  !ifdef RK_FIXED_INSTALL_ROOT
    StrCpy $INSTDIR "$LOCALAPPDATA\${PRODUCTNAME}"
  !endif

  ; Abort downgrades if they are disabled, in the modes that skip the reinstall page choice:
  ; silent, passive and update
  !if "${ALLOWDOWNGRADES}" == "false"
  !ifndef RK_NO_REINSTALL_PAGE
  ${If} ${Silent}
  ${OrIf} $PassiveMode = 1
  ${OrIf} $UpdateMode = 1
  !endif
    ; Compare with the same installation the reinstall page would: a WiX one first
    !ifndef RK_NO_REINSTALL_PAGE
      Call FindWixInstall
    !else
      StrCpy $R6 ""
    !endif
    ${If} $R6 != ""
      ReadRegStr $R0 HKLM "$R6" "DisplayVersion"
    ${Else}
      ReadRegStr $R0 SHCTX "${UNINSTKEY}" "DisplayVersion"
    ${EndIf}
    nsis_tauri_utils::SemverCompare "${VERSION}" $R0
    Pop $R0
    ; If downgrading
    ${If} $R0 = -1
      ${If} ${Silent}
        System::Call 'kernel32::AttachConsole(i -1)i.r0'
        ${If} $0 <> 0
          System::Call 'kernel32::GetStdHandle(i -11)i.r0'
          System::call 'kernel32::SetConsoleTextAttribute(i r0, i 0x0004)' ; set red color
          FileWrite $0 "$(silentDowngrades)"
        ${EndIf}
      ${Else}
        MessageBox MB_ICONSTOP "$(silentDowngrades)"
      ${EndIf}
      Abort
    ${EndIf}
  !ifndef RK_NO_REINSTALL_PAGE
  ${EndIf}
  !endif
  !endif
FunctionEnd

Section WebView2
  ; Check if Webview2 is already installed and skip this section
  ${If} ${RunningX64}
    ReadRegStr $4 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\${WEBVIEW2APPGUID}" "pv"
  ${Else}
    ReadRegStr $4 HKLM "SOFTWARE\Microsoft\EdgeUpdate\Clients\${WEBVIEW2APPGUID}" "pv"
  ${EndIf}
  ${If} $4 == ""
    ReadRegStr $4 HKCU "SOFTWARE\Microsoft\EdgeUpdate\Clients\${WEBVIEW2APPGUID}" "pv"
  ${EndIf}

  ${If} $4 == ""
    ; Webview2 installation
    ;
    ; Skip if updating
    ${If} $UpdateMode <> 1
      !if "${INSTALLWEBVIEW2MODE}" == "downloadBootstrapper"
        Delete "$TEMP\MicrosoftEdgeWebview2Setup.exe"
        DetailPrint "$(webview2Downloading)"
        NSISdl::download "https://go.microsoft.com/fwlink/p/?LinkId=2124703" "$TEMP\MicrosoftEdgeWebview2Setup.exe"
        Pop $0
        ${If} $0 == "success"
          DetailPrint "$(webview2DownloadSuccess)"
        ${Else}
          DetailPrint "$(webview2DownloadError)"
          Abort "$(webview2AbortError)"
        ${EndIf}
        StrCpy $6 "$TEMP\MicrosoftEdgeWebview2Setup.exe"
        Goto install_webview2
      !endif

      !if "${INSTALLWEBVIEW2MODE}" == "embedBootstrapper"
        Delete "$TEMP\MicrosoftEdgeWebview2Setup.exe"
        File "/oname=$TEMP\MicrosoftEdgeWebview2Setup.exe" "${WEBVIEW2BOOTSTRAPPERPATH}"
        DetailPrint "$(installingWebview2)"
        StrCpy $6 "$TEMP\MicrosoftEdgeWebview2Setup.exe"
        Goto install_webview2
      !endif

      !if "${INSTALLWEBVIEW2MODE}" == "offlineInstaller"
        Delete "$TEMP\MicrosoftEdgeWebView2RuntimeInstaller.exe"
        File "/oname=$TEMP\MicrosoftEdgeWebView2RuntimeInstaller.exe" "${WEBVIEW2INSTALLERPATH}"
        DetailPrint "$(installingWebview2)"
        StrCpy $6 "$TEMP\MicrosoftEdgeWebView2RuntimeInstaller.exe"
        Goto install_webview2
      !endif

      Goto webview2_done

      install_webview2:
        DetailPrint "$(installingWebview2)"
        ; $6 holds the path to the webview2 installer
        ExecWait "$6 ${WEBVIEW2INSTALLERARGS} /install" $1
        ${If} $1 = 0
          DetailPrint "$(webview2InstallSuccess)"
        ${Else}
          DetailPrint "$(webview2InstallError)"
          Abort "$(webview2AbortError)"
        ${EndIf}
      webview2_done:
    ${EndIf}
  ${Else}
    !if "${MINIMUMWEBVIEW2VERSION}" != ""
      ${VersionCompare} "${MINIMUMWEBVIEW2VERSION}" "$4" $R0
      ${If} $R0 = 1
        update_webview:
          DetailPrint "$(installingWebview2)"
          ${If} ${RunningX64}
            ReadRegStr $R1 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate" "path"
          ${Else}
            ReadRegStr $R1 HKLM "SOFTWARE\Microsoft\EdgeUpdate" "path"
          ${EndIf}
          ${If} $R1 == ""
            ReadRegStr $R1 HKCU "SOFTWARE\Microsoft\EdgeUpdate" "path"
          ${EndIf}
          ${If} $R1 != ""
            ; Chromium updater docs: https://source.chromium.org/chromium/chromium/src/+/main:docs/updater/user_manual.md
            ; Modified from "HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Microsoft EdgeWebView\ModifyPath"
            ExecWait `"$R1" /install appguid=${WEBVIEW2APPGUID}&needsadmin=true` $1
            ${If} $1 = 0
              DetailPrint "$(webview2InstallSuccess)"
            ${Else}
              MessageBox MB_ICONEXCLAMATION|MB_ABORTRETRYIGNORE "$(webview2InstallError)" IDIGNORE ignore IDRETRY update_webview
              Quit
              ignore:
            ${EndIf}
          ${EndIf}
      ${EndIf}
    !endif
  ${EndIf}
SectionEnd

!ifndef RK_PLAIN_INSTALL
; >>> rk-rollback-functions
; A failed or interrupted upgrade leaves the previous version usable. Every file the install replaces is moved into
; RK_BACKUP_DIR first, and each step is written to its journal before it is taken. While the journal exists the install is
; unfinished: a failure, an abort or the next run of an installer puts the files back and removes the ones this run added.
; Without a journal the folder is a finished install's leftover. Only files the installer itself writes are ever touched.
!define RK_BACKUP_DIR "$INSTDIR\.rk-install-backup"
Var RkArmed
Var RkLockedFile
Var RkRestoreFailed

; Stops the install with the message on top of the stack, in every mode, with a non-zero exit code.
Function RkRefuse
  Exch $R0
  DetailPrint "$R0"
  ${If} ${Silent}
    System::Call 'kernel32::AttachConsole(i -1)i.r0'
    ${If} $0 <> 0
      System::Call 'kernel32::GetStdHandle(i -11)i.r0'
      FileWrite $0 "$R0$\r$\n"
    ${EndIf}
  ${Else}
    MessageBox MB_OK|MB_ICONSTOP "$R0" /SD IDOK
  ${EndIf}
  SetErrorLevel 2
  Abort
FunctionEnd

; Puts the previous files back, then refuses with the reason on top of the stack.
Function RkUndo
  Exch $R0
  Call RkRestore
  StrCpy $RkArmed 0
  ${If} $RkRestoreFailed == ""
    StrCpy $R0 "$R0 The installed version was not changed."
  ${Else}
    StrCpy $R0 "$R0 $RkRestoreFailed could not be put back. Close ${PRODUCTNAME} and run this installer again."
  ${EndIf}
  Push $R0
  Call RkRefuse
FunctionEnd

; Stack: a path under $INSTDIR. Records it in $RkLockedFile when the existing file cannot be opened for writing alone,
; after waiting five seconds for a program that is closing.
Function RkCheckLocked
  Exch $R0
  Push $R1
  Push $R2
  Push $R3
  ${If} $RkLockedFile == ""
  ${AndIf} ${FileExists} "$INSTDIR\$R0"
    System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\$R0") i .R2'
    IntOp $R2 $R2 & 1
    ${If} $R2 = 1
      SetFileAttributes "$INSTDIR\$R0" NORMAL
    ${EndIf}
    StrCpy $R1 0
    rk_probe:
      System::Call 'kernel32::CreateFileW(w "$INSTDIR\$R0", i 0x40000000, i 0, p 0, i 3, i 0, p 0) p .R3'
      ${If} $R3 = -1
        IntOp $R1 $R1 + 1
        ${If} $R1 < 20
          Sleep 250
          Goto rk_probe
        ${EndIf}
        StrCpy $RkLockedFile "$INSTDIR\$R0"
      ${Else}
        System::Call 'kernel32::CloseHandle(p R3)'
      ${EndIf}
    ${If} $R2 = 1
      SetFileAttributes "$INSTDIR\$R0" READONLY
    ${EndIf}
  ${EndIf}
  Pop $R3
  Pop $R2
  Pop $R1
  Pop $R0
FunctionEnd

; Stack: a path under $INSTDIR. Journals it, then moves the installed file aside; a path with no file is journalled as added.
Function RkSetAside
  Exch $R0
  Push $R1
  Push $R2
  ${IfNot} ${FileExists} "${RK_BACKUP_DIR}\files\$R0"
    ${If} ${FileExists} "$INSTDIR\$R0"
      StrCpy $R2 "M"
    ${Else}
      StrCpy $R2 "A"
    ${EndIf}
    ClearErrors
    FileOpen $R1 "${RK_BACKUP_DIR}\journal" a
    ${If} ${Errors}
      Push "Setup cannot write ${RK_BACKUP_DIR}."
      Call RkUndo
    ${EndIf}
    FileSeek $R1 0 END
    FileWriteUTF16LE $R1 "$R2 $R0$\r$\n"
    FileClose $R1
    ${If} ${Errors}
      Push "Setup cannot write ${RK_BACKUP_DIR}."
      Call RkUndo
    ${EndIf}
    ${If} $R2 == "M"
      ${GetParent} "${RK_BACKUP_DIR}\files\$R0" $R1
      CreateDirectory "$R1"
      ClearErrors
      Rename "$INSTDIR\$R0" "${RK_BACKUP_DIR}\files\$R0"
      ${If} ${Errors}
        Push "$INSTDIR\$R0 cannot be set aside."
        Call RkUndo
      ${EndIf}
    ${EndIf}
  ${EndIf}
  Pop $R2
  Pop $R1
  Pop $R0
FunctionEnd

; Stack: a path under $INSTDIR, straight after the instruction that wrote it.
Function RkWritten
  Exch $R0
  ${If} ${Errors}
    Push "$INSTDIR\$R0 could not be written."
    Call RkUndo
  ${EndIf}
  Pop $R0
FunctionEnd

; Puts back what the journal names. $RkRestoreFailed holds the first file that would not move; the journal then stays.
Function RkRestore
  Push $R0
  Push $R1
  Push $R2
  Push $R3
  StrCpy $RkRestoreFailed ""
  ${IfNot} ${FileExists} "${RK_BACKUP_DIR}\journal"
    RMDir /r "${RK_BACKUP_DIR}"
    ; An old copy that stays would be taken for this run's, and the installed file would then have no backup.
    ${If} ${FileExists} "${RK_BACKUP_DIR}\files\*.*"
      StrCpy $RkRestoreFailed "${RK_BACKUP_DIR}"
    ${EndIf}
    Goto rk_restore_done
  ${EndIf}
  ClearErrors
  FileOpen $R1 "${RK_BACKUP_DIR}\journal" r
  ${If} ${Errors}
    StrCpy $RkRestoreFailed "${RK_BACKUP_DIR}\journal"
    Goto rk_restore_done
  ${EndIf}
  rk_restore_next:
    ClearErrors
    FileReadUTF16LE $R1 $R2
    IfErrors rk_restore_end
    ; A line without its end was cut off while being written, so its step was never taken.
    StrCpy $R3 $R2 1 -1
    StrCmp $R3 "$\n" 0 rk_restore_next
    StrCpy $R0 $R2 -2 2
    StrCpy $R3 $R2 1
    StrCmp $R0 "" rk_restore_next
    ${If} $R3 == "M"
      ${If} ${FileExists} "${RK_BACKUP_DIR}\files\$R0"
        SetFileAttributes "$INSTDIR\$R0" NORMAL
        Delete "$INSTDIR\$R0"
        ClearErrors
        Rename "${RK_BACKUP_DIR}\files\$R0" "$INSTDIR\$R0"
        ${If} ${Errors}
        ${AndIf} $RkRestoreFailed == ""
          StrCpy $RkRestoreFailed "$INSTDIR\$R0"
        ${EndIf}
      ${EndIf}
    ${ElseIf} $R3 == "A"
      SetFileAttributes "$INSTDIR\$R0" NORMAL
      Delete "$INSTDIR\$R0"
      ${If} ${FileExists} "$INSTDIR\$R0"
      ${AndIf} $RkRestoreFailed == ""
        StrCpy $RkRestoreFailed "$INSTDIR\$R0"
      ${EndIf}
    ${EndIf}
    Goto rk_restore_next
  rk_restore_end:
  FileClose $R1
  ${If} $RkRestoreFailed == ""
    Delete "${RK_BACKUP_DIR}\journal"
    RMDir /r "${RK_BACKUP_DIR}"
  ${EndIf}
  rk_restore_done:
  Pop $R3
  Pop $R2
  Pop $R1
  Pop $R0
FunctionEnd

; NSIS raises some failures itself (a damaged payload, a full disk), and a user can cancel. An app that has something to do then, such as
; starting itself again, defines NSIS_HOOK_INSTALLFAILED: by then the previous files are back, unless $RkRestoreFailed
; names one that is still in use. It keeps no backup of its own.
Function .onInstFailed
  ${If} $RkArmed = 1
    Call RkRestore
    StrCpy $RkArmed 0
  ${EndIf}
  !ifmacrodef NSIS_HOOK_INSTALLFAILED
    !insertmacro NSIS_HOOK_INSTALLFAILED
  !endif
  SetErrorLevel 2
FunctionEnd
Function RkOnUserAbort
  ${If} $RkArmed = 1
    Call RkRestore
    StrCpy $RkArmed 0
  ${EndIf}
  !ifmacrodef NSIS_HOOK_INSTALLFAILED
    !insertmacro NSIS_HOOK_INSTALLFAILED
  !endif
FunctionEnd
; <<< rk-rollback-functions
!endif

; >>> rk-require-closed (the NSIS tests build installers and uninstallers from this block)
; Stack: a program file. Waits 20 seconds for it to be free and refuses otherwise; nothing is stopped. NSIS keeps
; installer and uninstaller functions apart, so each side that asks gets its own copy.
!macro RkRequireClosedFunction PREFIX TEXT
Function ${PREFIX}RkRequireClosed
  Exch $0
  Push $R1
  StrCpy $R1 0
  ${DoWhile} ${FileExists} "$0"
    ClearErrors
    FileOpen $9 "$0" a
    ${IfNot} ${Errors}
      FileClose $9
      ${ExitDo}
    ${EndIf}
    IntOp $R1 $R1 + 1
    ${If} $R1 >= 40
      !insertmacro RkLog "refused: $0 is in use"
      Abort "${TEXT}"
    ${EndIf}
    Sleep 500
  ${Loop}
  Pop $R1
  Pop $0
FunctionEnd
!macroend
!ifdef RK_VERIFIED_INSTALL
  !insertmacro RkRequireClosedFunction "" "${RK_TEXT_STILL_RUNNING}"
!endif
!ifdef RK_REFUSE_UNINSTALL_WHILE_HELD
  !insertmacro RkRequireClosedFunction "un." "${RK_TEXT_UNINSTALL_STILL_RUNNING}"
!endif
; <<< rk-require-closed

!ifdef RK_VERIFIED_INSTALL
; >>> rk-verified-functions (nsis-verified-install.test.mjs builds an installer from this block)
; No copy of the previous version exists, so an install over one is left as it is; only a first install is cleared.
Function RkInstallFailed
  !insertmacro RkLog "$RkInstallStep exit=$R0"
  ${If} $RkHadInstall = 1
    !insertmacro RkLog "${RK_TEXT_NO_ROLLBACK}"
  ${Else}
    Delete "$INSTDIR\${MAINBINARYNAME}.exe"
    {{#each resources}}
      Delete "$INSTDIR\\{{this.[1]}}"
    {{/each}}
    {{#each binaries}}
      Delete "$INSTDIR\\{{this}}"
    {{/each}}
  ${EndIf}
  !insertmacro RK_ABORT_INSTALL_FAILED "$RkInstallStep" "$R0" "$INSTDIR\logs\install-${VERSION}.log"
FunctionEnd
; <<< rk-verified-functions
!endif

Section Install
  SetOutPath $INSTDIR
  !insertmacro RkLog "install ${VERSION} begin"

  !ifmacrodef NSIS_HOOK_PREINSTALL
    !insertmacro NSIS_HOOK_PREINSTALL
  !endif

  !ifndef RK_NEVER_STOP_APP
  !ifdef RK_CHECK_RUNNING_BY_NAME
    !insertmacro CheckIfAppIsRunning "${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  !else
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  !endif
  !endif

  !ifdef RK_PLAIN_INSTALL
  ; >>> rk-plain-install (nsis-verified-install.test.mjs builds an installer from this block)
    !ifdef RK_VERIFIED_INSTALL
      StrCpy $RkHadInstall 0
      ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
        StrCpy $RkHadInstall 1
      ${EndIf}
      Push "$INSTDIR\${MAINBINARYNAME}.exe"
      Call RkRequireClosed
      Push "$INSTDIR\${RK_REQUIRED_FILE}"
      Call RkRequireClosed
      !ifmacrodef RK_APP_BEFORE_COPY
        !insertmacro RK_APP_BEFORE_COPY
      !endif
      StrCpy $RkInstallStep "extract-in-place"
      ClearErrors
    !endif

    ; Copy main executable
    File "${MAINBINARYSRCPATH}"

    ; Copy resources
    {{#each resources_dirs}}
      CreateDirectory "$INSTDIR\\{{this}}"
    {{/each}}
    {{#each resources}}
      File /a "/oname={{this.[1]}}" "{{no-escape @key}}"
    {{/each}}

    ; Copy external binaries
    {{#each binaries}}
      File /a "/oname={{this}}" "{{no-escape @key}}"
    {{/each}}

    !ifdef RK_VERIFIED_INSTALL
      ${If} ${Errors}
        Call RkInstallFailed
      ${EndIf}
      !insertmacro RkLog "extract-in-place ok"
      StrCpy $RkInstallStep "verify-install"
      ${IfNot} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
      ${OrIfNot} ${FileExists} "$INSTDIR\${RK_REQUIRED_FILE}"
        Call RkInstallFailed
      ${EndIf}
      !insertmacro RkLog "verify-install ok"
    !endif
  ; <<< rk-plain-install
  !else
  ; >>> rk-install-files (nsis-in-place-rollback.test.mjs builds an installer from this block)
  ; A killed installer may have left the previous files set aside: put them back first.
  Call RkRestore
  ${If} $RkRestoreFailed != ""
    Push "An earlier setup was interrupted and $RkRestoreFailed is still in use. Close ${PRODUCTNAME} and run this installer again."
    Call RkRefuse
  ${EndIf}

  ; Before anything changes: no file this install replaces may be in use.
  StrCpy $RkLockedFile ""
  Push "${MAINBINARYNAME}.exe"
  Call RkCheckLocked
  {{#each resources}}
    Push "{{this.[1]}}"
    Call RkCheckLocked
  {{/each}}
  {{#each binaries}}
    Push "{{this}}"
    Call RkCheckLocked
  {{/each}}
  Push "uninstall.exe"
  Call RkCheckLocked
  ${If} $RkLockedFile != ""
    Push "$RkLockedFile is in use, so nothing was changed. Close the program that holds it and run this installer again."
    Call RkRefuse
  ${EndIf}

  ; Set the installed files aside; until the journal is deleted any failure puts them back.
  ClearErrors
  CreateDirectory "${RK_BACKUP_DIR}\files"
  ${If} ${Errors}
    Push "Setup cannot create ${RK_BACKUP_DIR}, so nothing was changed."
    Call RkRefuse
  ${EndIf}
  StrCpy $RkArmed 1
  Push "${MAINBINARYNAME}.exe"
  Call RkSetAside
  {{#each resources}}
    Push "{{this.[1]}}"
    Call RkSetAside
  {{/each}}
  {{#each binaries}}
    Push "{{this}}"
    Call RkSetAside
  {{/each}}
  Push "uninstall.exe"
  Call RkSetAside

  SetOverwrite try

  ; Copy main executable
  ClearErrors
  File "${MAINBINARYSRCPATH}"
  Push "${MAINBINARYNAME}.exe"
  Call RkWritten

  ; Copy resources
  {{#each resources_dirs}}
    CreateDirectory "$INSTDIR\\{{this}}"
  {{/each}}
  {{#each resources}}
    ClearErrors
    File /a "/oname={{this.[1]}}" "{{no-escape @key}}"
    Push "{{this.[1]}}"
    Call RkWritten
  {{/each}}

  ; Copy external binaries
  {{#each binaries}}
    ClearErrors
    File /a "/oname={{this}}" "{{no-escape @key}}"
    Push "{{this}}"
    Call RkWritten
  {{/each}}

  SetOverwrite on

  ; Create uninstaller
  ClearErrors
  WriteUninstaller "$INSTDIR\uninstall.exe"
  Push "uninstall.exe"
  Call RkWritten

  ; Every file is in place. Deleting the journal commits; the registry is written only after this.
  ClearErrors
  Delete "${RK_BACKUP_DIR}\journal"
  ${If} ${Errors}
    Push "Setup cannot finish writing ${RK_BACKUP_DIR}."
    Call RkUndo
  ${EndIf}
  StrCpy $RkArmed 0
  RMDir /r "${RK_BACKUP_DIR}"
  ; <<< rk-install-files
  !endif

  ; Create file associations
  {{#each file_associations as |association| ~}}
    {{#each association.ext as |ext| ~}}
       !insertmacro APP_ASSOCIATE "{{ext}}" "{{or association.name ext}}" "{{association-description association.description ext}}" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0" "Open with ${PRODUCTNAME}" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""
    {{/each}}
  {{/each}}

  ; Register deep links
  {{#each deep_link_protocols as |protocol| ~}}
    WriteRegStr SHCTX "Software\Classes\\{{protocol}}" "URL Protocol" ""
    WriteRegStr SHCTX "Software\Classes\\{{protocol}}" "" "URL:${BUNDLEID} protocol"
    WriteRegStr SHCTX "Software\Classes\\{{protocol}}\DefaultIcon" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0"
    WriteRegStr SHCTX "Software\Classes\\{{protocol}}\shell\open\command" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""
  {{/each}}

  !ifdef RK_PLAIN_INSTALL
    ; Create uninstaller
    WriteUninstaller "$INSTDIR\uninstall.exe"
  !endif

  ; Save $INSTDIR in registry for future installations
  WriteRegStr SHCTX "${MANUPRODUCTKEY}" "" $INSTDIR

  !if "${INSTALLMODE}" == "both"
    ; Save install mode to be selected by default for the next installation such as updating
    ; or when uninstalling
    WriteRegStr SHCTX "${UNINSTKEY}" $MultiUser.InstallMode 1
  !endif

  ; Remove old main binary if it doesn't match new main binary name
  ReadRegStr $OldMainBinaryName SHCTX "${UNINSTKEY}" "MainBinaryName"
  ${If} $OldMainBinaryName != ""
  ${AndIf} $OldMainBinaryName != "${MAINBINARYNAME}.exe"
    Delete "$INSTDIR\$OldMainBinaryName"
  ${EndIf}

  ; Save current MAINBINARYNAME for future updates
  WriteRegStr SHCTX "${UNINSTKEY}" "MainBinaryName" "${MAINBINARYNAME}.exe"

  ; Registry information for add/remove programs
  WriteRegStr SHCTX "${UNINSTKEY}" "DisplayName" "${PRODUCTNAME}"
  WriteRegStr SHCTX "${UNINSTKEY}" "DisplayIcon" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\""
  WriteRegStr SHCTX "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr SHCTX "${UNINSTKEY}" "Publisher" "${MANUFACTURER}"
  WriteRegStr SHCTX "${UNINSTKEY}" "InstallLocation" "$\"$INSTDIR$\""
  WriteRegStr SHCTX "${UNINSTKEY}" "UninstallString" "$\"$INSTDIR\uninstall.exe$\""
  WriteRegDWORD SHCTX "${UNINSTKEY}" "NoModify" "1"
  WriteRegDWORD SHCTX "${UNINSTKEY}" "NoRepair" "1"

  ${GetSize} "$INSTDIR" "/M=uninstall.exe /S=0K /G=0" $0 $1 $2
  IntOp $0 $0 + ${ESTIMATEDSIZE}
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD SHCTX "${UNINSTKEY}" "EstimatedSize" "$0"

  !if "${HOMEPAGE}" != ""
    WriteRegStr SHCTX "${UNINSTKEY}" "URLInfoAbout" "${HOMEPAGE}"
    WriteRegStr SHCTX "${UNINSTKEY}" "URLUpdateInfo" "${HOMEPAGE}"
    WriteRegStr SHCTX "${UNINSTKEY}" "HelpLink" "${HOMEPAGE}"
  !endif

  ; Create start menu shortcut
  !insertmacro MUI_STARTMENU_WRITE_BEGIN Application
    Call CreateOrUpdateStartMenuShortcut
  !insertmacro MUI_STARTMENU_WRITE_END

  ; Create desktop shortcut for silent and passive installers
  ; because finish page will be skipped
  ${If} $PassiveMode = 1
  ${OrIf} ${Silent}
    Call CreateOrUpdateDesktopShortcut
  ${EndIf}

  ; Update and repair keep existing shortcuts, so their AUMID is rewritten here
  !ifdef RK_REFRESH_SHORTCUT_IDENTITIES
    Call RkRefreshShortcutIdentities
  !endif

  !ifmacrodef NSIS_HOOK_POSTINSTALL
    !insertmacro NSIS_HOOK_POSTINSTALL
  !endif
  !insertmacro RkLog "register ok"
  !insertmacro RkLog "install ${VERSION} complete"

  ; Auto close this page for passive mode
  !ifndef RK_NO_AUTO_CLOSE
  ${If} $PassiveMode = 1
    SetAutoClose true
  ${EndIf}
  !endif
SectionEnd

Function .onInstSuccess
  ; Check for `/R` flag only in silent and passive installers because
  ; GUI installer has a toggle for the user to (re)start the app
  ${If} $PassiveMode = 1
  ${OrIf} ${Silent}
    ${GetOptions} $CMDLINE "/R" $R0
    ${IfNot} ${Errors}
      ${GetOptions} $CMDLINE "/ARGS" $R0
      nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" "$R0"
    ${EndIf}
  ${EndIf}
FunctionEnd

Function un.onInit
  !insertmacro SetContext

  !if "${INSTALLMODE}" == "both"
    !insertmacro MULTIUSER_UNINIT
  !endif

  !insertmacro MUI_UNGETLANGUAGE

  ${GetOptions} $CMDLINE "/P" $PassiveMode
  ${IfNot} ${Errors}
    StrCpy $PassiveMode 1
  ${EndIf}

  ${GetOptions} $CMDLINE "/UPDATE" $UpdateMode
  ${IfNot} ${Errors}
    StrCpy $UpdateMode 1
  ${EndIf}
FunctionEnd

; >>> rk-uninstall (nsis-uninstall.test.mjs builds an uninstaller from this block)
Section Uninstall

  !ifmacrodef NSIS_HOOK_PREUNINSTALL
    !insertmacro NSIS_HOOK_PREUNINSTALL
  !endif

  !ifndef RK_NEVER_STOP_APP
  !ifdef RK_CHECK_RUNNING_BY_NAME
    !insertmacro CheckIfAppIsRunning "${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  !else
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  !endif
  !endif

  ; Before anything is removed: a program still running would keep its files and lose its uninstall entry.
  !ifdef RK_REFUSE_UNINSTALL_WHILE_HELD
    Push "$INSTDIR\${MAINBINARYNAME}.exe"
    Call un.RkRequireClosed
    !ifdef RK_REQUIRED_FILE
      Push "$INSTDIR\${RK_REQUIRED_FILE}"
      Call un.RkRequireClosed
    !endif
  !endif

  ; Delete the app directory and its content from disk
  ; Copy main executable
  Delete "$INSTDIR\${MAINBINARYNAME}.exe"

  ; Delete resources
  {{#each resources}}
    Delete "$INSTDIR\\{{this.[1]}}"
  {{/each}}

  ; Delete external binaries
  {{#each binaries}}
    Delete "$INSTDIR\\{{this}}"
  {{/each}}

  ; Delete app associations
  {{#each file_associations as |association| ~}}
    {{#each association.ext as |ext| ~}}
      !insertmacro APP_UNASSOCIATE "{{ext}}" "{{or association.name ext}}"
    {{/each}}
  {{/each}}

  ; Delete deep links
  !ifndef RK_KEEP_URL_SCHEMES
  {{#each deep_link_protocols as |protocol| ~}}
    ReadRegStr $R7 SHCTX "Software\Classes\\{{protocol}}\shell\open\command" ""
    ${If} $R7 == "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""
      DeleteRegKey SHCTX "Software\Classes\\{{protocol}}"
    ${EndIf}
  {{/each}}
  !endif


  ; Delete uninstaller
  Delete "$INSTDIR\uninstall.exe"
  !ifndef RK_PLAIN_INSTALL
    ; What an interrupted setup left aside is program files of this app.
    RMDir /r "$INSTDIR\.rk-install-backup"
  !endif

  {{#each resources_ancestors}}
  RMDir /REBOOTOK "$INSTDIR\\{{this}}"
  {{/each}}
  RMDir "$INSTDIR"

  ; Remove shortcuts if not updating
  ${If} $UpdateMode <> 1
    !insertmacro DeleteAppUserModelId

    ; Remove start menu shortcut
    !insertmacro MUI_STARTMENU_GETFOLDER Application $AppStartMenuFolder
    !insertmacro IsShortcutTarget "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    Pop $0
    ${If} $0 = 1
      !insertmacro UnpinShortcut "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"
      Delete "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"
      RMDir "$SMPROGRAMS\$AppStartMenuFolder"
    ${EndIf}
    !insertmacro IsShortcutTarget "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    Pop $0
    ${If} $0 = 1
      !insertmacro UnpinShortcut "$SMPROGRAMS\${PRODUCTNAME}.lnk"
      Delete "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    ${EndIf}

    ; Remove desktop shortcuts
    !insertmacro IsShortcutTarget "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    Pop $0
    ${If} $0 = 1
      !insertmacro UnpinShortcut "$DESKTOP\${PRODUCTNAME}.lnk"
      Delete "$DESKTOP\${PRODUCTNAME}.lnk"
    ${EndIf}
  ${EndIf}

  ; Remove registry information for add/remove programs
  !if "${INSTALLMODE}" == "both"
    DeleteRegKey SHCTX "${UNINSTKEY}"
  !else if "${INSTALLMODE}" == "perMachine"
    DeleteRegKey HKLM "${UNINSTKEY}"
  !else
    DeleteRegKey HKCU "${UNINSTKEY}"
  !endif

  ; Removes the Autostart entry for ${PRODUCTNAME} from the HKCU Run key if it exists.
  ; This ensures the program does not launch automatically after uninstallation if it exists.
  ; If it doesn't exist, it does nothing.
  ; We do this when not updating (to preserve the registry value on updates)
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
  ${EndIf}

  ; Delete app data if the checkbox is selected
  ; and if not updating
  !ifdef RK_KEEP_APP_DATA
  DeleteRegKey SHCTX "${MANUPRODUCTKEY}"
  DeleteRegKey /ifempty SHCTX "${MANUKEY}"
  !else
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    ; Clear the install location $INSTDIR from registry
    DeleteRegKey SHCTX "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty SHCTX "${MANUKEY}"

    ; Clear the install language from registry
    DeleteRegValue HKCU "${MANUPRODUCTKEY}" "Installer Language"
    DeleteRegKey /ifempty HKCU "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKCU "${MANUKEY}"

    SetShellVarContext current
    RmDir /r "$APPDATA\${BUNDLEID}"
    RmDir /r "$LOCALAPPDATA\${BUNDLEID}"
  ${EndIf}
  !endif

  !ifmacrodef NSIS_HOOK_POSTUNINSTALL
    !insertmacro NSIS_HOOK_POSTUNINSTALL
  !endif

  ; Auto close if passive mode or updating
  !ifndef RK_NO_AUTO_CLOSE
  ${If} $PassiveMode = 1
  ${OrIf} $UpdateMode = 1
    SetAutoClose true
  ${EndIf}
  !endif
SectionEnd
; <<< rk-uninstall

Function RestorePreviousInstallLocation
  ReadRegStr $4 SHCTX "${MANUPRODUCTKEY}" ""
  StrCmp $4 "" +2 0
    StrCpy $INSTDIR $4
FunctionEnd

Function Skip
  Abort
FunctionEnd

Function SkipIfPassive
  ${IfThen} $PassiveMode = 1  ${|} Abort ${|}
FunctionEnd
Function un.SkipIfPassive
  ${IfThen} $PassiveMode = 1  ${|} Abort ${|}
FunctionEnd

!macro RkSetShortcutIdentity lnk
  !ifdef RK_SHORTCUT_AUMID
    !insertmacro RK_SET_LNK_AUMID "${lnk}" "${RK_SHORTCUT_AUMID}"
  !else
    !insertmacro SetLnkAppUserModelId "${lnk}"
  !endif
!macroend

Function CreateOrUpdateStartMenuShortcut
  ; We used to use product name as MAINBINARYNAME
  ; migrate old shortcuts to target the new MAINBINARYNAME
  StrCpy $R0 0

  !insertmacro IsShortcutTarget "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk" "$INSTDIR\$OldMainBinaryName"
  Pop $0
  ${If} $0 = 1
    !insertmacro SetShortcutTarget "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    StrCpy $R0 1
  ${EndIf}

  !insertmacro IsShortcutTarget "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$INSTDIR\$OldMainBinaryName"
  Pop $0
  ${If} $0 = 1
    !insertmacro SetShortcutTarget "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    StrCpy $R0 1
  ${EndIf}

  ${If} $R0 = 1
    Return
  ${EndIf}

  ; Skip creating shortcut if in update mode or no shortcut mode
  ; but always create if migrating from wix
  ${If} $WixMode = 0
    ${If} $UpdateMode = 1
    ${OrIf} $NoShortcutMode = 1
      Return
    ${EndIf}
  ${EndIf}

  !if "${STARTMENUFOLDER}" != ""
    CreateDirectory "$SMPROGRAMS\$AppStartMenuFolder"
    CreateShortcut "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    !insertmacro RkSetShortcutIdentity "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"
  !else
    CreateShortcut "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    !insertmacro RkSetShortcutIdentity "$SMPROGRAMS\${PRODUCTNAME}.lnk"
  !endif
FunctionEnd

!ifdef RK_REFRESH_SHORTCUT_IDENTITIES
Function RkRefreshShortcutIdentities
  !if "${STARTMENUFOLDER}" != ""
    IfFileExists "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk" 0 +2
    !insertmacro RkSetShortcutIdentity "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"
  !else
    IfFileExists "$SMPROGRAMS\${PRODUCTNAME}.lnk" 0 +2
    !insertmacro RkSetShortcutIdentity "$SMPROGRAMS\${PRODUCTNAME}.lnk"
  !endif
  IfFileExists "$DESKTOP\${PRODUCTNAME}.lnk" 0 +2
  !insertmacro RkSetShortcutIdentity "$DESKTOP\${PRODUCTNAME}.lnk"
FunctionEnd
!endif

Function CreateOrUpdateDesktopShortcut
  ; We used to use product name as MAINBINARYNAME
  ; migrate old shortcuts to target the new MAINBINARYNAME
  !insertmacro IsShortcutTarget "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\$OldMainBinaryName"
  Pop $0
  ${If} $0 = 1
    !insertmacro SetShortcutTarget "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    Return
  ${EndIf}

  ; Skip creating shortcut if in update mode or no shortcut mode
  ; but always create if migrating from wix
  ${If} $WixMode = 0
    ${If} $UpdateMode = 1
    ${OrIf} $NoShortcutMode = 1
      Return
    ${EndIf}
  ${EndIf}

  CreateShortcut "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
  !insertmacro RkSetShortcutIdentity "$DESKTOP\${PRODUCTNAME}.lnk"
FunctionEnd

; MISO (Tauri) installer hooks: replace an Electron MISO install in place.
; electron-builder registered it under the bare GUID (no braces), per user
; (HKCU) or machine-wide (HKLM). Its own uninstaller is run exactly as an
; electron-builder upgrade would, so user data is kept. Shortcuts it made are
; removed by it; this installer recreates its own.
; Tests may predefine MISO_UNINSTALL_KEY / MISO_INSTALL_KEY to point at an
; isolated registry location.

!ifndef MISO_UNINSTALL_KEY
  !define MISO_UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\d42cf777-6b55-53ad-8b39-da340cc05379"
!endif
!ifndef MISO_INSTALL_KEY
  !define MISO_INSTALL_KEY "Software\d42cf777-6b55-53ad-8b39-da340cc05379"
!endif

Var MisoOldUninstaller
Var MisoOldDir
Var MisoOldMode

; Electron's x64 installer writes to the 64-bit registry view. Restore the
; Tauri template's view before it writes its own registration.
!macro MisoReadElectron ROOT
  ${If} ${RunningX64}
    SetRegView 64
  ${EndIf}
  ReadRegStr $MisoOldUninstaller ${ROOT} "${MISO_UNINSTALL_KEY}" "UninstallString"
  ReadRegStr $MisoOldDir ${ROOT} "${MISO_INSTALL_KEY}" "InstallLocation"
  ${If} ${RunningX64}
    SetRegView lastused
  ${EndIf}
!macroend

Function MisoRemoveElectronAt
  ; Input: $MisoOldUninstaller, $MisoOldDir, $MisoOldMode ("/currentuser" or "/allusers").
  ${If} $MisoOldUninstaller == ""
  ${AndIf} $MisoOldDir == ""
    Return
  ${EndIf}
  ; UninstallString looks like: "C:\...\Uninstall MISO.exe" /currentuser
  StrCpy $0 $MisoOldUninstaller 1
  ${If} $0 == '"'
    StrCpy $1 $MisoOldUninstaller "" 1
    StrCpy $2 0
    ${Do}
      StrCpy $3 $1 1 $2
      ${If} $3 == '"'
      ${OrIf} $3 == ""
        ${ExitDo}
      ${EndIf}
      IntOp $2 $2 + 1
    ${Loop}
    StrCpy $MisoOldUninstaller $1 $2
  ${EndIf}
  ${If} $MisoOldDir == ""
    ${GetParent} $MisoOldUninstaller $MisoOldDir
  ${EndIf}
  ClearErrors
  ${IfNot} ${FileExists} $MisoOldUninstaller
    SetErrors
  ${Else}
    InitPluginsDir
    SetOutPath "$PLUGINSDIR"
    CopyFiles /SILENT "$MisoOldUninstaller" "$PLUGINSDIR\old-uninstaller.exe"
    ${IfNot} ${Errors}
      ExecWait '"$PLUGINSDIR\old-uninstaller.exe" /S /KEEP_APP_DATA $MisoOldMode --updated _?=$MisoOldDir' $R0
    ${EndIf}
  ${EndIf}
  ${If} ${Errors}
    MessageBox MB_OK|MB_ICONSTOP "MISO could not run the previous installation's uninstaller. Repair or remove that installation in Windows Settings, then run this installer again. Your saved accounts and settings have been kept." /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
  ${If} $R0 != 0
    MessageBox MB_OK|MB_ICONSTOP "MISO could not finish removing the previous installation (code $R0). Close the old app and try again. Your saved accounts and settings have been kept." /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
  ; With _?= the old uninstaller cannot delete itself.
  Delete $MisoOldUninstaller
  RMDir $MisoOldDir
  Delete "$PLUGINSDIR\old-uninstaller.exe"
FunctionEnd

!macro NSIS_HOOK_PREINSTALL
  !ifdef MISO_FIXTURE_ADMIN
    StrCpy $R1 ${MISO_FIXTURE_ADMIN}
  !else
    System::Call 'shell32::IsUserAnAdmin() i .r0'
    StrCpy $R1 $0
  !endif

  ; A setup running with administrator rights must never launch an
  ; uninstaller registered only in the current user's registry hive.
  !insertmacro MisoReadElectron HKCU
  ${If} $MisoOldUninstaller != ""
  ${OrIf} $MisoOldDir != ""
    ${If} $R1 != 0
      MessageBox MB_OK|MB_ICONSTOP "An older per-user MISO is installed. Remove it from Windows Settings, keeping saved data, and then run this installer again." /SD IDOK
      SetErrorLevel 2
      Quit
    ${EndIf}
  ${EndIf}

  !insertmacro MisoReadElectron HKLM
  ${If} $MisoOldUninstaller != ""
  ${OrIf} $MisoOldDir != ""
    ${If} $R1 == 0
      MessageBox MB_OK|MB_ICONSTOP "MISO is installed for all users. Run this installer as an administrator to replace it. Your saved accounts and settings have been kept." /SD IDOK
      SetErrorLevel 2
      Quit
    ${EndIf}
    !ifdef INSTALLMODE
      !if "${INSTALLMODE}" == "both"
        ${If} $MultiUser.InstallMode != "AllUsers"
          MessageBox MB_OK|MB_ICONSTOP "The older MISO is installed for all users. Select the all-users installation option to upgrade it." /SD IDOK
          SetErrorLevel 2
          Quit
        ${EndIf}
      !endif
    !endif
    StrCpy $MisoOldMode "/allusers"
    Call MisoRemoveElectronAt
  ${EndIf}
  ${If} $R1 == 0
    !insertmacro MisoReadElectron HKCU
    StrCpy $MisoOldMode "/currentuser"
    Call MisoRemoveElectronAt
  ${EndIf}
  ; The old uninstaller may have removed $INSTDIR during an in-place upgrade.
  SetOutPath "$INSTDIR"
!macroend

; electron-updater launches the bridge installer with `--updated /S --force-run`;
; Tauri's template only relaunches on /R.
!macro NSIS_HOOK_POSTINSTALL
  ${If} ${Silent}
    ${GetParameters} $0
    ClearErrors
    ${GetOptions} $0 "--force-run" $1
    ${IfNot} ${Errors}
      nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" ""
    ${EndIf}
  ${EndIf}
!macroend

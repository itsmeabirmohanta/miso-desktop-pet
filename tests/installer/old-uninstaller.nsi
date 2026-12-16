Unicode true
Name "MISO isolated old-uninstaller fixture"
OutFile "${OLD_UNINSTALLER}"
RequestExecutionLevel user
SilentInstall silent
AutoCloseWindow true
!include LogicLib.nsh
!include FileFunc.nsh
!include StrFunc.nsh
${StrStr}
Section
  ${GetParameters} $0
  ${StrStr} $1 $0 "/KEEP_APP_DATA"
  ${StrStr} $2 $0 "--updated"
  ${If} $1 == ""
  ${OrIf} $2 == ""
    SetErrorLevel 21
    Quit
  ${EndIf}
  !ifdef TAURI_HANDOFF
    ; Model the Electron uninstaller's /S, scope and final _?= parsing.
    ${StrStr} $1 $0 "/S /KEEP_APP_DATA ${TAURI_HANDOFF} --updated"
    ${StrStr} $2 $0 "_?=${OLD_DIRECTORY}"
    ${If} $1 == ""
    ${OrIf} $2 != "_?=${OLD_DIRECTORY}"
      SetErrorLevel 24
      Quit
    ${EndIf}
    FileOpen $1 "${INVOCATION_MARKER}" w
    FileWrite $1 "$0"
    FileClose $1
    !if ${UNINSTALL_RESULT} != 0
      SetErrorLevel ${UNINSTALL_RESULT}
      Quit
    !endif
  !endif
  ; Every path is an explicit file inside the runner's fresh fixture directory.
  Delete "${OLD_DIRECTORY}\old-app.txt"
  !ifndef TAURI_HANDOFF
    Delete "${OLD_UNINSTALLER}"
    RMDir "${OLD_DIRECTORY}"
  !endif
  !ifndef TEST_REGISTRY_ROOT
    !define TEST_REGISTRY_ROOT HKCU
  !endif
  !ifdef TAURI_HANDOFF
    SetRegView 64
  !endif
  DeleteRegKey ${TEST_REGISTRY_ROOT} "${TEST_REGISTRY_KEY}\Install"
  DeleteRegKey ${TEST_REGISTRY_ROOT} "${TEST_REGISTRY_KEY}\Uninstall"
  SetErrorLevel 0
SectionEnd

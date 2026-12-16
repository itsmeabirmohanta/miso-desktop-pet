Unicode true
Name "MISO isolated Tauri handoff fixture"
OutFile "${TEST_EXE}"
RequestExecutionLevel user
SilentInstall silent
!include LogicLib.nsh
!include FileFunc.nsh
!include x64.nsh
!define MISO_INSTALL_KEY "${TEST_REGISTRY_KEY}\Install"
!define MISO_UNINSTALL_KEY "${TEST_REGISTRY_KEY}\Uninstall"
!include "${HOOKS_FILE}"

Section
  StrCpy $INSTDIR "${NEW_DIRECTORY}"
  SetOutPath $INSTDIR
  !insertmacro NSIS_HOOK_PREINSTALL
  ; Tauri extracts its binary directly after the hook.
  File "/oname=new-app.txt" "${NEW_APP_FILE}"
  SetErrorLevel 0
SectionEnd

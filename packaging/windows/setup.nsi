Unicode true
RequestExecutionLevel user
ManifestDPIAware true
SetCompressor /SOLID lzma
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Ovenling.Parchment"
!define APP_KEY "Software\Classes\AppUserModelId\ing.ovenl.parchment"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

Name "Parchment"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\Parchment"
BrandingText "Ovenling"
!define MUI_ICON "parchment.ico"
!define MUI_UNICON "parchment.ico"
!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "$(DesktopLabel)"
!define MUI_FINISHPAGE_RUN_FUNCTION AddDesktopShortcut
!insertmacro MUI_PAGE_FINISH
!define MUI_UNCONFIRMPAGE
UninstPage custom un.ConfirmRemoval un.ReadRemoval
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Russian"
LangString DesktopLabel ${LANG_ENGLISH} "Add a shortcut to the desktop"
LangString DesktopLabel ${LANG_RUSSIAN} "Добавить ярлык на рабочий стол"

LangString DeleteDataWarning ${LANG_ENGLISH} "This deletes all notebooks, attachments, settings and sync data in Parchment’s app folders. Workspaces saved elsewhere are kept."
LangString DeleteDataWarning ${LANG_RUSSIAN} "Будут удалены все блокноты, вложения, настройки и данные синхронизации из папок Parchment. Рабочие пространства в других папках сохранятся."
!macro AppDataFolders
  !insertmacro DeleteAppFolder "$APPDATA" "ing.ovenl.parchment"
  !insertmacro DeleteAppFolder "$LOCALAPPDATA" "ing.ovenl.parchment"
!macroend
!include "uninstall-data.nsh"

VIProductVersion "${VERSION}.0"
VIFileVersion "${VERSION}.0"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductName" "Parchment"
VIAddVersionKey /LANG=${LANG_ENGLISH} "CompanyName" "Ovenling"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileDescription" "Parchment Setup"
VIAddVersionKey /LANG=${LANG_ENGLISH} "LegalCopyright" "Copyright (c) 2026 Yan Li"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductVersion" "${VERSION}"

; Wake sleeping reminder watchers. An open editor always requires a normal
; close, so unsaved edits can never be lost during an update or uninstall.
!macro Prepare
  SetShellVarContext current
  SetRegView 64
  System::Call 'kernel32::OpenEventW(i 2, i 0, w "Local\ing.ovenl.parchment.stop-reminders") p.r0'
  ${If} $0 P<> 0
    System::Call 'kernel32::SetEvent(p r0)'
    System::Call 'kernel32::CloseHandle(p r0)'
    Sleep 900
  ${EndIf}
  IfFileExists "$INSTDIR\parchment.exe" 0 ready
  retry:
    ClearErrors
    FileOpen $0 "$INSTDIR\parchment.exe" a
    IfErrors busy
    FileClose $0
    Goto ready
  busy:
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Close Parchment before continuing." /SD IDCANCEL IDRETRY retry
    SetErrorLevel 2
    Abort
  ready:
  IfFileExists "$INSTDIR\parchmentd.exe" 0 stopped
    ClearErrors
    ExecWait '"$INSTDIR\parchmentd.exe" --stop' $0
    IfErrors failed
    StrCmp $0 0 stopped
    failed:
    MessageBox MB_ICONSTOP "Could not stop background sync. Close Parchment and try again." /SD IDOK
    SetErrorLevel 3
    Abort
  stopped:
!macroend

!macro RemoveDesktopShortcut
  ${If} ${FileExists} "$DESKTOP\Parchment.lnk"
    ReadRegStr $2 HKCU "${UNINSTALL_KEY}" "DesktopShortcutTime"
    GetFileTime "$DESKTOP\Parchment.lnk" $0 $1
    ${If} $2 == "$0.$1"
      Delete "$DESKTOP\Parchment.lnk"
    ${EndIf}
  ${EndIf}
!macroend

Section "Parchment" Editor
  !insertmacro Prepare
  SetOutPath "$INSTDIR"
  File "${BIN}/parchment.exe"
  File "${BIN}/parchmentd.exe"
  File "../../LICENSE"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateDirectory "$SMPROGRAMS\Parchment"
  CreateShortcut "$SMPROGRAMS\Parchment\Parchment.lnk" "$INSTDIR\parchment.exe"
  CreateShortcut "$SMPROGRAMS\Parchment\Quick capture.lnk" "$INSTDIR\parchment.exe" "--capture"
  WriteRegStr HKCU "${APP_KEY}" "DisplayName" "Parchment"
  File "/oname=icon.png" "../../assets/icons/256x256/ing.ovenl.parchment.png"
  WriteRegStr HKCU "${APP_KEY}" "IconUri" "$INSTDIR\icon.png"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Parchment"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Ovenling"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\parchment.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  ClearErrors
  WriteRegStr HKCU "${RUN_KEY}" "Ovenling.Parchment.Sync" '"$INSTDIR\parchmentd.exe"'
  ${If} ${Errors}
    MessageBox MB_ICONEXCLAMATION "Could not enable automatic startup." /SD IDOK
    SetErrorLevel 3
  ${EndIf}
  Exec '"$INSTDIR\parchmentd.exe"'
  !insertmacro RemoveDesktopShortcut
  ${If} ${Silent}
    Call AddDesktopShortcut
  ${EndIf}
SectionEnd

Function AddDesktopShortcut
  ${IfNot} ${FileExists} "$DESKTOP\Parchment.lnk"
    ClearErrors
    CreateShortcut "$DESKTOP\Parchment.lnk" "$INSTDIR\parchment.exe"
    ${IfNot} ${Errors}
      GetFileTime "$DESKTOP\Parchment.lnk" $0 $1
      WriteRegStr HKCU "${UNINSTALL_KEY}" "DesktopShortcutTime" "$0.$1"
    ${EndIf}
  ${EndIf}
FunctionEnd

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "Parchment requires 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
  SetRegView 64
FunctionEnd

Section "Uninstall"
  !insertmacro Prepare
  Call un.RemoveAppData
  !insertmacro RemoveDesktopShortcut
  ReadRegStr $1 HKCU "${RUN_KEY}" "Ovenling.Parchment.Sync"
  ${If} $1 == '"$INSTDIR\parchmentd.exe"'
    DeleteRegValue HKCU "${RUN_KEY}" "Ovenling.Parchment.Sync"
  ${EndIf}
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegKey HKCU "${APP_KEY}"
  Delete "$SMPROGRAMS\Parchment\Parchment.lnk"
  Delete "$SMPROGRAMS\Parchment\Quick capture.lnk"
  RMDir "$SMPROGRAMS\Parchment"
  Delete "$INSTDIR\icon.png"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\parchment.exe"
  Delete "$INSTDIR\parchmentd.exe"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd

Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!ifndef VERSION
!error "VERSION is required"
!endif
Name "Collective Loader"
OutFile "build\Collective-Windows-x64-Setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Collective Loader"
InstallDirRegKey HKCU "Software\CollectiveLoader" "InstallDir"
RequestExecutionLevel user
!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\collective-loader.exe"
!define MUI_FINISHPAGE_SHOWREADME ""
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Создать ярлык на рабочем столе"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION CreateDesktopShortcut
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Russian"
!insertmacro MUI_LANGUAGE "English"
Function CreateDesktopShortcut
  CreateShortcut "$DESKTOP\Collective Loader.lnk" "$INSTDIR\collective-loader.exe"
FunctionEnd
Section "Install"
  SetOutPath "$INSTDIR"
  File "target\release\collective-loader.exe"
  File "README.txt"
  ReadRegStr $0 HKCU "Software\CollectiveLoader" "InstallDir"
  ${If} $0 == $INSTDIR
    Delete "$INSTDIR\collective-launcher.exe"
  ${EndIf}
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateDirectory "$SMPROGRAMS\Collective Loader"
  CreateShortcut "$SMPROGRAMS\Collective Loader\Collective Loader.lnk" "$INSTDIR\collective-loader.exe"
  CreateShortcut "$SMPROGRAMS\Collective Loader\Удалить.lnk" "$INSTDIR\Uninstall.exe"
  WriteRegStr HKCU "Software\CollectiveLoader" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\CollectiveLoader" "DisplayName" "Collective Loader"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\CollectiveLoader" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\CollectiveLoader" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\CollectiveLoader" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\CollectiveLoader" "NoRepair" 1
SectionEnd
Section "Uninstall"
  Delete "$INSTDIR\collective-loader.exe"
  Delete "$INSTDIR\README.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$DESKTOP\Collective Loader.lnk"
  Delete "$SMPROGRAMS\Collective Loader\Collective Loader.lnk"
  Delete "$SMPROGRAMS\Collective Loader\Удалить.lnk"
  RMDir "$SMPROGRAMS\Collective Loader"
  DeleteRegKey HKCU "Software\CollectiveLoader"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\CollectiveLoader"
SectionEnd

Unicode true

!include "MUI2.nsh"

!ifndef VERSION
  !error "VERSION must be defined"
!endif
!ifndef VERSION4
  !error "VERSION4 must be defined"
!endif
!ifndef STAGING
  !error "STAGING must be defined"
!endif
!ifndef OUTFILE
  !error "OUTFILE must be defined"
!endif
!ifndef ICON
  !error "ICON must be defined"
!endif
!ifndef LICENSE
  !error "LICENSE must be defined"
!endif

Name "Meld-rs ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\Meld-rs"
InstallDirRegKey HKLM "Software\Meld-rs" "Install_Dir"
RequestExecutionLevel admin
SetCompressor /SOLID lzma

VIProductVersion "${VERSION4}"
VIAddVersionKey /LANG=1033 "ProductName" "Meld-rs"
VIAddVersionKey /LANG=1033 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=1033 "FileVersion" "${VERSION4}"
VIAddVersionKey /LANG=1033 "FileDescription" "Meld visual diff and merge tool"
VIAddVersionKey /LANG=1033 "CompanyName" "meld-rs contributors"
VIAddVersionKey /LANG=1033 "LegalCopyright" "GPL-2.0-or-later"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${LICENSE}"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "Meld-rs" SecInstall
  SetShellVarContext all
  SetRegView 64

  SetOutPath "$INSTDIR"
  File /r "${STAGING}\*"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  WriteRegStr HKLM "Software\Meld-rs" "Install_Dir" "$INSTDIR"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\Meld-rs" "DisplayName" "Meld-rs"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\Meld-rs" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\Meld-rs" "Publisher" "meld-rs contributors"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\Meld-rs" "DisplayIcon" "$INSTDIR\meld-rs.exe"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\Meld-rs" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\Meld-rs" "NoModify" 1
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\Meld-rs" "NoRepair" 1

  CreateDirectory "$SMPROGRAMS\Meld-rs"
  CreateShortcut "$SMPROGRAMS\Meld-rs\Meld-rs.lnk" "$INSTDIR\meld-rs.exe" "" "$INSTDIR\meld-rs.exe" 0
  CreateShortcut "$DESKTOP\Meld-rs.lnk" "$INSTDIR\meld-rs.exe" "" "$INSTDIR\meld-rs.exe" 0
SectionEnd

Section "Uninstall"
  SetShellVarContext all
  SetRegView 64

  Delete "$SMPROGRAMS\Meld-rs\Meld-rs.lnk"
  RMDir "$SMPROGRAMS\Meld-rs"
  Delete "$DESKTOP\Meld-rs.lnk"

  DeleteRegKey HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\Meld-rs"
  DeleteRegKey HKLM "Software\Meld-rs"

  RMDir /r "$INSTDIR"
SectionEnd

; FileSift NSIS installer (GPUI build).
; Usage: makensis tools\filesift.nsi   (silent: /S /D=<dir>)
Unicode true
Name "FileSift"
OutFile "..\dist\FileSift_0.3.11_x64-setup.exe"
InstallDir "$PROGRAMFILES64\FileSift"
InstallDirRegKey HKLM "Software\FileSift" "InstallDir"
SetCompressor /SOLID lzma
CRCCheck on

VIProductVersion "0.3.11.0"
VIAddVersionKey "ProductName" "FileSift"
VIAddVersionKey "FileDescription" "FileSift installer"
VIAddVersionKey "FileVersion" "0.3.11.0"

Icon "..\crates\app\assets\app.ico"

Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section "Install"
  SetOutPath "$INSTDIR"
  File "..\target\x86_64-pc-windows-gnu\release\filesift-gpui.exe"
  CreateDirectory "$SMPROGRAMS\FileSift"
  CreateShortcut "$SMPROGRAMS\FileSift\FileSift.lnk" "$INSTDIR\filesift-gpui.exe"
  CreateShortcut "$DESKTOP\FileSift.lnk" "$INSTDIR\filesift-gpui.exe"
  WriteRegStr HKLM "Software\FileSift" "InstallDir" "$INSTDIR"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\FileSift" "DisplayName" "FileSift"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\FileSift" "UninstallString" "$INSTDIR\uninstall.exe"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\FileSift" "DisplayVersion" "0.3.11"
  WriteUninstaller "$INSTDIR\uninstall.exe"
SectionEnd

Section "Uninstall"
  Delete "$DESKTOP\FileSift.lnk"
  Delete "$SMPROGRAMS\FileSift\FileSift.lnk"
  RMDir "$SMPROGRAMS\FileSift"
  Delete "$INSTDIR\filesift-gpui.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\FileSift"
  DeleteRegKey HKLM "Software\FileSift"
SectionEnd
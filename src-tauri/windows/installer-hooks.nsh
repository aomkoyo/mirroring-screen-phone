; NSIS hooks for the Tauri installer.
; AirPlay discovery needs Apple Bonjour, which cannot be redistributed: offer the download.
!macro NSIS_HOOK_POSTINSTALL
  IfSilent bonjour_done
  nsExec::ExecToStack 'sc.exe query "Bonjour Service"'
  Pop $0
  Pop $1
  StrCmp $0 0 bonjour_done
  MessageBox MB_YESNO|MB_ICONINFORMATION "iPhone and iPad find this PC through Apple Bonjour, which is not installed.$\r$\n$\r$\nOpen Apple's download page for Bonjour Print Services now?$\r$\n(You can also do this later from System check in the app.)" IDNO bonjour_done
  ExecShell "open" "https://support.apple.com/kb/DL999"
  bonjour_done:
!macroend

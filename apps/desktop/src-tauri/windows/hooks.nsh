!macro NSIS_HOOK_PREINSTALL
  DetailPrint "Stopping Keepveil background helpers..."
  nsExec::Exec 'taskkill /IM "keepveil-cli.exe" /F'
  Pop $0
  nsExec::Exec 'taskkill /IM "keepveil-host.exe" /F'
  Pop $0
  Sleep 300
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  DetailPrint "Stopping Keepveil background helpers..."
  nsExec::Exec 'taskkill /IM "keepveil-cli.exe" /F'
  Pop $0
  nsExec::Exec 'taskkill /IM "keepveil-host.exe" /F'
  Pop $0
  Sleep 300
!macroend

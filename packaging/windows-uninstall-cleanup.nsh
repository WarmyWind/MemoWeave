; MemoWeave complete uninstall cleanup hooks (attached to both full and slim NSIS installers).
; 1. Stops running MemoWeave desktop & native worker processes before uninstall so SQLite WAL,
;    AEAD encrypted files, and WebView2 handles are released cleanly.
; 2. On non-update uninstalls, removes MemoWeave's HKCU Run autostart entry and sweeps any
;    runtime-generated caches (e.g., __pycache__/*.pyc) under bundled runtime directories so
;    $INSTDIR is removed cleanly with zero orphaned folders.
; 3. When the user checks "Delete app data" / "删除应用程序数据" ($DeleteAppDataCheckboxState = 1),
;    removes all MemoWeave profiles, databases, DPAPI keys, models, preferences, WebView2 caches,
;    and registry keys, with a retry pass for delayed handle release.

!macro NSIS_HOOK_PREUNINSTALL
  Push $0
  Push $1
  nsExec::ExecToStack 'taskkill /F /T /IM memoweave-desktop.exe'
  Pop $0
  Pop $1
  nsExec::ExecToStack 'taskkill /F /T /IM screen-worker.exe'
  Pop $0
  Pop $1
  nsExec::ExecToStack 'taskkill /F /T /IM window-control-worker.exe'
  Pop $0
  Pop $1
  Sleep 350
  Pop $1
  Pop $0
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "MemoWeave"
    RMDir /r "$INSTDIR\local-runtime"
    RMDir /r "$INSTDIR\pi-runtime"
    RMDir /r "$INSTDIR\native-workers"
    RMDir "$INSTDIR"
  ${EndIf}

  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    SetShellVarContext current
    RMDir /r "$LOCALAPPDATA\MemoWeave"
    RMDir /r "$APPDATA\MemoWeave"
    RMDir /r "$LOCALAPPDATA\${BUNDLEID}"
    RMDir /r "$APPDATA\${BUNDLEID}"
    RMDir /r "$LOCALAPPDATA\织记.exe.WebView2"
    RMDir /r "$LOCALAPPDATA\memoweave-desktop.exe.WebView2"
    DeleteRegKey HKCU "Software\MemoWeave"

    ; Retry once after handle-release grace period in case AV/WebView2/SQLite lingered.
    IfFileExists "$LOCALAPPDATA\MemoWeave\*.*" 0 +3
      Sleep 450
      RMDir /r "$LOCALAPPDATA\MemoWeave"
    IfFileExists "$APPDATA\MemoWeave\*.*" 0 +3
      Sleep 200
      RMDir /r "$APPDATA\MemoWeave"
    IfFileExists "$LOCALAPPDATA\${BUNDLEID}\*.*" 0 +3
      Sleep 200
      RMDir /r "$LOCALAPPDATA\${BUNDLEID}"
    IfFileExists "$LOCALAPPDATA\memoweave-desktop.exe.WebView2\*.*" 0 +3
      Sleep 200
      RMDir /r "$LOCALAPPDATA\memoweave-desktop.exe.WebView2"
  ${EndIf}
!macroend
